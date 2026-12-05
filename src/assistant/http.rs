//! The HTTP pieces every provider shares: the client, the redirect rules, sending with Stop, and
//! the error built from a non-OK answer (spec 3.1 "HTTP errors").
use super::error::{error_from, ProviderError};
use super::redact::Redactor;
use super::sse::{until_cancelled, Cancel};
use std::net::{SocketAddr, ToSocketAddrs};

const PLAIN_HTTP: &str = "Use HTTPS in the AI provider’s API address setting. Plain HTTP is allowed only on loopback.";

/// How much of an error answer's body is read. The message is cut to 500 characters, but the
/// JSON has to parse first, and validation errors of vLLM, LiteLLM or FastAPI can be large.
pub(crate) const MAX_ERROR_BODY: usize = 1024 * 1024;

/// Redirects are followed only by mdmail's rules for requests that carry credentials
/// (`crate::redirect`): same origin, no https to http, at most 5 hops, and for a request with a
/// body (`idempotent` false: a POST) only 307 and 308, which keep the method and the body.
fn redirect_policy(idempotent: bool) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        let hops = attempt.previous().len().saturating_sub(1);
        let Some(from) = attempt.previous().last().cloned() else { return attempt.stop() };
        let status = attempt.status().as_u16();
        let to = attempt.url().to_string();
        match crate::redirect::next_url(&from, status, Some(&to), hops, idempotent) {
            Ok(_) => attempt.follow(),
            Err(r) => attempt.error(r.message()),
        }
    })
}

/// A client for one request (no total timeout: the stream has its own idle limit). `idempotent`:
/// the requests it sends have no body (a GET), so any same-origin redirect may be followed.
pub(crate) fn client(idempotent: bool, url: &str) -> Result<reqwest::Client, ProviderError> {
    let url = check_url(url)?;
    let builder = reqwest::Client::builder().redirect(redirect_policy(idempotent));
    let localhost = url.host_str() == Some("localhost");
    let builder = if url.scheme() == "http" || localhost { builder.no_proxy() } else { builder };
    let builder = if localhost {
        let addresses = loopback_resolution(url.port_or_known_default().unwrap_or(80), |port| ("localhost", port).to_socket_addrs().map(Iterator::collect))?;
        builder.resolve_to_addrs("localhost", &addresses)
    } else { builder };
    #[cfg(test)]
    let builder = builder.no_proxy();
    builder
        .build()
        .map_err(|e| ProviderError::new(format!("Could not start the request: {e}")))
}

/// The address must parse before anything is sent (`fetch` throws `… is not a valid URL.`).
pub(crate) fn check_url(url: &str) -> Result<reqwest::Url, ProviderError> {
    match reqwest::Url::parse(url) {
        Ok(u) if u.scheme() == "https" => Ok(u),
        Ok(u) if u.scheme() == "http" => {
            let loopback = u.host_str().is_some_and(|host| {
                host.eq_ignore_ascii_case("localhost")
                    || host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
            });
            if loopback { Ok(u) } else { Err(ProviderError::new(PLAIN_HTTP)) }
        }
        _ => Err(ProviderError::new(format!("{url} is not a valid URL."))),
    }
}

fn loopback_resolution(port: u16, resolve: impl FnOnce(u16) -> std::io::Result<Vec<SocketAddr>>) -> Result<Vec<SocketAddr>, ProviderError> {
    let result = resolve(port).ok().filter(|addresses| !addresses.is_empty() && addresses.iter().all(|address| address.ip().is_loopback()));
    result.ok_or_else(|| ProviderError::new("The AI provider’s API address uses localhost, but it did not resolve exclusively to loopback addresses."))
}

#[test]
fn localhost_resolution_fails_closed_for_mixed_non_loopback_or_empty_answers() {
    let v4 = "127.0.0.1:8787".parse().unwrap();
    let v6 = "[::1]:8787".parse().unwrap();
    let lan = "192.168.0.12:8787".parse().unwrap();
    assert_eq!(loopback_resolution(8787, |port| { assert_eq!(port, 8787); Ok(vec![v4,v6]) }).unwrap(), [v4,v6]);
    for addresses in [vec![], vec![v4,lan], vec![lan]] {
        assert!(loopback_resolution(8787, |_| Ok(addresses)).unwrap_err().message.contains("API address"));
    }
}

#[test]
fn plaintext_provider_urls_are_limited_to_loopback() {
    for url in ["http://localhost:8181/v1", "http://127.0.0.2/v1", "http://[::1]/v1", "https://provider.example.test/v1"] {
        assert!(check_url(url).is_ok(), "{url}");
    }
    for url in ["http://provider.example.test/v1", "http://localhost.example.test", "http://192.168.1.2", "http://[::]"] {
        assert!(check_url(url).unwrap_err().message.contains("API address setting"), "{url}");
    }
}

/// A key with something other than printable ASCII in it (a space, a line break, a control
/// character, a non-ASCII letter): keys never have these, and a header could not carry all of them.
pub(crate) const KEY_CHARS: &str = "The API key has characters that can't be sent. Check the API key in the settings.";

/// The (trimmed) key must be printable ASCII without spaces, 0x21 to 0x7e.
pub(crate) fn check_key(key: &str) -> Result<(), ProviderError> {
    if key.bytes().all(|b| (0x21..=0x7e).contains(&b)) { Ok(()) } else { Err(ProviderError::new(KEY_CHARS)) }
}

/// A header value marked sensitive (left out of debug output), for a key checked by [`check_key`].
pub(crate) fn secret_header(value: &str) -> Result<reqwest::header::HeaderValue, ProviderError> {
    let mut v = reqwest::header::HeaderValue::from_str(value).map_err(|_| ProviderError::new(KEY_CHARS))?;
    v.set_sensitive(true);
    Ok(v)
}

/// Sends the request, giving up as soon as Stop is pressed.
pub(crate) async fn send(req: reqwest::RequestBuilder, cancel: &Cancel) -> Result<reqwest::Response, ProviderError> {
    #[cfg(test)]
    let request = {
        let (client, request) = req.build_split();
        let request = request.map_err(|e| ProviderError::from_reqwest(&e))?;
        let local = request.url().host_str().and_then(|h| h.trim_matches(['[', ']']).parse::<std::net::IpAddr>().ok())
            .is_some_and(|ip| ip.is_loopback());
        if !local { return Err(ProviderError::new("Provider tests require a loopback address.")); }
        client.execute(request)
    };
    #[cfg(not(test))]
    let request = req.send();
    until_cancelled(request, cancel).await?.map_err(|e| ProviderError::from_reqwest(&e))
}

/// `response.statusText`: the server's own reason phrase when it sent one (hyper keeps only a
/// non-standard one), else the standard phrase for the status.
pub(crate) fn status_text(resp: &reqwest::Response) -> String {
    if let Some(r) = resp.extensions().get::<hyper::ext::ReasonPhrase>() {
        return String::from_utf8_lossy(r.as_bytes()).to_string();
    }
    resp.status().canonical_reason().unwrap_or("").to_string()
}

/// Reads at most `max` bytes of the body, with Stop. `Ok(None)` when the body broke off.
pub(crate) async fn read_body(resp: &mut reqwest::Response, cancel: &Cancel, max: usize) -> Result<Option<Vec<u8>>, ProviderError> {
    let mut body = Vec::new();
    while body.len() < max {
        match until_cancelled(resp.chunk(), cancel).await? {
            Ok(Some(c)) => body.extend_from_slice(&c),
            Ok(None) => break,
            Err(_) => return Ok(None),
        }
    }
    body.truncate(max);
    Ok(Some(body))
}

/// `errorFrom(response)`: reads up to [`MAX_ERROR_BODY`] of the body (Stop still works; a body
/// that breaks off counts as empty, as in the extension) and builds the error.
pub(crate) async fn error_of(mut resp: reqwest::Response, cancel: &Cancel) -> Result<ProviderError, ProviderError> {
    let status = resp.status().as_u16();
    let text = status_text(&resp);
    // `response.text()` failed: the extension goes on with an empty text
    let body = read_body(&mut resp, cancel, MAX_ERROR_BODY).await?.unwrap_or_default();
    Ok(error_from(status, &text, &String::from_utf8_lossy(&body)))
}

/// Clean the original message, including strings escaped in a JSON error, before clipping it.
pub(super) fn display_error(mut error: ProviderError, redactor: &Redactor) -> ProviderError {
    if let Some((status, message)) = error.message.split_once(": ").filter(|_| error.status.is_some()) {
        let safe = redactor.json_text(message);
        error.message = redactor.text(&format!("{status}: {safe}")).chars().take(505).collect();
    } else {
        error.message = redactor.json_text(&error.message);
    }
    error
}
