use super::{mail::{message_links_off, MessageId, Target}, Ctx, MailSources};
use crate::jmap::Client;
use serde_json::Value;
use std::{cell::RefCell, collections::{HashMap, HashSet}, sync::LazyLock};

#[derive(Default)]
pub(super) struct Blobs(HashMap<(String, String, String), HashSet<MessageId>>);

impl Blobs {
    fn note(&mut self, identity: MessageId, value: &Value) {
        match value {
            Value::Array(items) => for item in items { self.note(identity.clone(), item); },
            Value::Object(fields) => {
                if let Some(blob) = fields.get("blobId").and_then(Value::as_str) {
                    self.0.entry((identity.login.clone(), identity.account.clone(), blob.into()))
                        .or_default().insert(identity.clone());
                }
                for value in fields.values() { self.note(identity.clone(), value); }
            }
            _ => {}
        }
    }

    pub(super) fn origins(&self, login: &str, account: &str, blob: &str) -> Option<&HashSet<MessageId>> {
        self.0.get(&(login.into(), account.into(), blob.into()))
    }
}

enum Sink {
    Assistant(Ctx),
    Reader(Box<dyn Fn(MailSources)>),
}

struct Observation {
    key: String,
    login: String,
    sink: Sink,
}

thread_local! {
    static OBSERVER: RefCell<Option<Observation>> = const { RefCell::new(None) };
}

fn observing<T>(observation: Observation, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<Observation>);
    impl Drop for Restore {
        fn drop(&mut self) { OBSERVER.with(|slot| slot.replace(self.0.take())); }
    }
    let _scope = Restore(OBSERVER.with(|slot| slot.replace(Some(observation))));
    f()
}

/// Bind the chat to this login for all requests in a shared helper, including refetches.
pub(super) fn scoped<T>(ctx: &Ctx, target: &Target, f: impl FnOnce() -> T) -> T {
    observing(Observation { key: target.client.login_key().into(), login: target.login.clone(),
        sink: Sink::Assistant(ctx.clone()) }, f)
}

/// Reader requests report observations only. Reading the app's pane does not make
/// an otherwise unrelated message a member of the chat.
pub(crate) fn reader<T>(client: &Client, report: impl Fn(MailSources) + 'static, f: impl FnOnce() -> T) -> T {
    observing(Observation { key: client.login_key().into(), login: super::mail::Login::id_for(client),
        sink: Sink::Reader(Box::new(report)) }, f)
}

pub(crate) fn received(client: &Client, calls: &Value, responses: &Value) {
    OBSERVER.with(|slot| {
        let scope = slot.borrow();
        let Some(Observation { login, sink, .. }) = scope.as_ref().filter(|scope| scope.key == client.login_key()) else { return; };
        let ctx = match sink {
            Sink::Reader(report) => {
                report(scan(login, &client.account, calls, responses, &mut Blobs::default()));
                return;
            }
            Sink::Assistant(ctx) => ctx,
        };
        let sources = {
            let mut blobs = ctx.mail_blobs.lock().unwrap_or_else(|error| error.into_inner());
            scan(login, &client.account, calls, responses, &mut blobs)
        };
        ctx.record_mail_read(sources);
        // Usually no draft was read. Load the local map only for confirmed drafts here.
        let mut drafts: Vec<_> = values(responses).filter(|r| r[0] == "Email/get").flat_map(|r| {
            let account = r[1]["accountId"].as_str().unwrap_or(&client.account);
            values(&r[1]["list"]).filter(|email| email["keywords"]["$draft"] == true)
                .filter_map(move |email| Some(MessageId { login: login.clone(), account: account.into(), id: email["id"].as_str()?.into() }))
        }).collect();
        let first_origin = drafts.len();
        if crate::assistant::draft_origins::expand(&mut drafts).is_ok() {
            ctx.record_mail_read(MailSources { ids: drafts.into_iter().skip(first_origin).collect(), ..Default::default() });
        }
    });
}

fn values(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn requires_phishing(filter: &Value) -> bool {
    if filter["hasKeyword"] == "$phishing" { return true; }
    let Some(conditions) = filter["conditions"].as_array().filter(|items| !items.is_empty()) else { return false; };
    match filter["operator"].as_str() {
        Some("AND") => conditions.iter().any(requires_phishing),
        Some("OR") => conditions.iter().all(requires_phishing),
        Some("NOT") if conditions.len() == 1 => conditions[0]["notKeyword"] == "$phishing",
        _ => false,
    }
}

fn scan(login: &str, default_account: &str, calls: &Value, responses: &Value, blobs: &mut Blobs) -> MailSources {
    let mut sources = MailSources::default();
    for response in values(responses) {
        let Some(method) = response[0].as_str() else { continue; };

        let body = &response[1];
        let call = values(calls).find(|call| call[2] == response[2]);
        let account = body["accountId"].as_str()
            .or_else(|| call.and_then(|call| call[1]["accountId"].as_str())).unwrap_or(default_account);
        let mut record = |id: Option<&str>, verdict: Option<bool>| {
            let Some(id) = id.filter(|id| !id.is_empty()) else { return; };
            let identity = MessageId { login: login.into(), account: account.into(), id: id.into() };
            if verdict.is_some() { sources.messages.push((identity, verdict)); }
            else { sources.ids.push(identity); }
        };
        match method {
            "Email/get" => {
                for item in values(&body["list"]) {
                    record(item["id"].as_str(), message_links_off(item));
                    if let Some(id) = item["id"].as_str() {
                        blobs.note(MessageId { login: login.into(), account: account.into(), id: id.into() }, item);
                    }
                }
                for id in values(&body["notFound"]) { record(id.as_str(), None); }
            }
            "Email/query" | "Email/queryChanges" => {
                let flagged = call.is_some_and(|call| requires_phishing(&call[1]["filter"])).then_some(true);
                for id in values(&body["ids"]) { record(id.as_str(), flagged); }
                for item in values(&body["added"]) { record(item["id"].as_str(), flagged); }
            }
            "Email/changes" => {
                for id in values(&body["created"]).chain(values(&body["updated"])) {
                    record(id.as_str(), None);
                }
            }
            "Email/set" | "Email/import" | "Email/copy" => {
                for item in body["created"].as_object().into_iter().flat_map(|items| items.values()) {
                    record(item["id"].as_str(), message_links_off(item));
                    if let Some(id) = item["id"].as_str() {
                        blobs.note(MessageId { login: login.into(), account: account.into(), id: id.into() }, item);
                    }
                }
                for (id, item) in body["updated"].as_object().into_iter().flatten() {
                    record(Some(id), message_links_off(item));
                }
            }
            _ => {}
        }
        fn references(value: &Value, record: &mut impl FnMut(Option<&str>, Option<bool>)) {
            match value {
                Value::Array(items) => items.iter().for_each(|item| references(item, record)),
                Value::Object(fields) => {
                    record(fields.get("emailId").and_then(Value::as_str), None);
                    if let Some(ids) = fields.get("emailIds") {
                        for id in values(ids) { record(id.as_str(), None); }
                    }
                    fields.values().for_each(|value| references(value, record));
                }
                _ => {}
            }
        }
        references(body, &mut record);
        if method == "Email/get" {
            for item in values(&body["list"]).filter(|item| item["id"].as_str().is_none()) {
                collect_urls(item, &mut sources.urls, false, false);
            }
        } else if method.ends_with("/parse") {
            if let Some(parsed) = body["parsed"].as_object() {
                for (blob, content) in parsed {
                    if let Some(ids) = blobs.origins(login, account, blob) {
                        sources.ids.extend(ids.iter().cloned());
                    } else {
                        collect_urls(content, &mut sources.urls, true, true);
                    }
                }
            } else {
                collect_urls(body, &mut sources.urls, true, true);
            }
        } else if !matches!(method, "Email/query" | "Email/queryChanges" | "Email/changes" | "Email/set" | "Email/import"
            | "Email/copy" | "Thread/get" | "Thread/query" | "Thread/changes" | "Thread/queryChanges") {
            let addresses = method.starts_with("CalendarEvent") || method.starts_with("ContactCard");
            collect_urls(body, &mut sources.urls, addresses, true);
        }
    }
    sources
}

pub(crate) fn url_key(text: &str) -> String {
    reqwest::Url::parse(text).map_or_else(|_| text.to_owned(), |url| url.to_string())
}

pub(crate) fn urls(text: &str) -> HashSet<String> {
    static URL: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r#"(?i)(?:https?://|mailto:)[^\s<>"'`]+"#).unwrap());
    let decoded = (text.contains("&amp;") || text.contains("&quot;") || text.contains("&apos;"))
        .then(|| text.replace("&amp;", "&").replace("&quot;", "\"").replace("&apos;", "'"));
    URL.find_iter(text).chain(decoded.as_deref().into_iter().flat_map(|text| URL.find_iter(text))).flat_map(|m| {
        let mut url = m.as_str().trim_end_matches(['.', ',', ';', '!', ']']);
        while url.ends_with(')') && url.matches(')').count() > url.matches('(').count() {
            url = &url[..url.len() - 1];
        }
        [url_key(m.as_str()), url_key(url)]
    }).collect()
}

fn collect_urls(value: &Value, out: &mut HashSet<String>, addresses: bool, skip_linked: bool) {
    match value {
        Value::String(text) => out.extend(urls(text)),
        Value::Array(items) => items.iter().for_each(|item| collect_urls(item, out, addresses, skip_linked)),
        Value::Object(fields) if skip_linked && fields.get("emailId").and_then(Value::as_str).is_some_and(|id| !id.is_empty()) => {}
        Value::Object(fields) => for (name, value) in fields {
            out.extend(urls(name));
            collect_urls(value, out, addresses, skip_linked);
            if addresses && matches!(name.as_str(), "email" | "emailAddress") {
                if let Some(address) = value.as_str().filter(|s| s.contains('@') && !s.chars().any(char::is_whitespace)) {
                    out.insert(url_key(&format!("mailto:{address}")));
                }
            }
        },
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::{config::Settings, Cancel};
    use crate::assistant::tools::{fake, mail::Login, Approve, Host};
    use serde_json::json;
    use std::sync::{mpsc, Arc};

    #[test]
    fn every_email_response_shape_reaches_the_host_through_the_transport() {
        struct Capture(mpsc::Sender<MailSources>);
        impl Host for Capture {
            fn approve(&self, _: &str, _: Approve<'_>, _: &Cancel) -> bool { false }
            fn mail_prepared(&self, sources: MailSources) { self.0.send(sources).unwrap(); }
        }
        let fixtures = [
            ("Email/get", json!({"list":[{"id":"one","keywords":{"$phishing":true}}]}), "one", Some(true)),
            ("Email/get", json!({"list":[{"id":"one","keywords":{}}]}), "one", Some(false)),
            ("Email/get", json!({"list":[{"id":"one","mailboxIds":{"inbox":true}}]}), "one", None),
            ("Email/query", json!({"ids":["two"]}), "two", None),
            ("Email/queryChanges", json!({"added":[{"id":"three","index":0}]}), "three", None),
            ("Email/changes", json!({"created":["four"],"updated":["four-other"]}), "four-other", None),
            ("Email/set", json!({"created":{"local":{"id":"five"}},"updated":{"five-other":null}}), "five", None),
            ("Email/copy", json!({"created":{"source":{"id":"six"}}}), "six", None),
            ("Email/import", json!({"created":{"blob":{"id":"seven"}}}), "seven", None),
            ("Thread/get", json!({"list":[{"id":"thread","emailIds":["eight"]}]}), "eight", None),
            ("VendorFoo/get", json!({"list":[{"nested":{"emailId":"nine"}}]}), "nine", None),
        ];
        for (method, mut response, id, verdict) in fixtures {
            response["accountId"] = json!("a");
            let client = Client::fake("https://observer-fixture.test", "a", &[], move |calls| {
                Ok(vec![json!([calls[0][0], response, calls[0][2]])])
            });
            let login = Login::with_id("observer-login", client);
            let mail = Arc::new(fake::TestMail::new(vec![login], vec![]));
            let (tx, rx) = mpsc::channel();
            let ctx = Ctx::new(&Settings::default(), Arc::new(Capture(tx)), mail, Cancel::new());
            let target = super::super::mail::target_of(ctx.mail.as_ref(), "observer-login", "a").unwrap();
            target.request(&ctx, method, json!({})).unwrap();
            let observed = rx.try_recv().unwrap();
            let message = MessageId { login: "observer-login".into(), account: "a".into(), id: id.into() };
            if verdict.is_some() {
                assert!(observed.messages.contains(&(message, verdict)), "{method}: {observed:?}");
            } else {
                assert!(observed.ids.contains(&message), "{method}: {observed:?}");
            }
        }
    }
}