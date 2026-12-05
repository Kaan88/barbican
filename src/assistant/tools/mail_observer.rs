use super::{mail::{message_links_off, MessageId, Target}, Ctx, MailSources};
use crate::jmap::Client;
use serde_json::Value;
use std::{cell::RefCell, collections::{HashMap, HashSet}};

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

pub(crate) fn active(client: &Client) -> bool {
    OBSERVER.with(|slot| slot.borrow().as_ref().is_some_and(|scope| scope.key == client.login_key()))
}

pub(crate) fn received(client: &Client, calls: &Value, responses: &Value) {
    OBSERVER.with(|slot| {
        let scope = slot.borrow();
        let Some(Observation { login, sink, .. }) = scope.as_ref().filter(|scope| scope.key == client.login_key()) else { return; };
        let ctx = match sink {
            Sink::Reader(report) => {
                let sources = scan(login, &client.account, calls, responses, &mut Blobs::default());
                crate::assistant::draft_origins::prune(&sources.absent);
                report(sources);
                return;
            }
            Sink::Assistant(ctx) => ctx,
        };
        let sources = {
            let mut blobs = ctx.mail_blobs.lock().unwrap_or_else(|error| error.into_inner());
            scan(login, &client.account, calls, responses, &mut blobs)
        };
        let absent = sources.absent.clone();
        ctx.record_mail_read(sources);
        crate::assistant::draft_origins::prune(&absent);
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

/// Evaluate a JMAP result-reference path against the matching response. Wildcards
/// traverse arrays, with the same projection used by result references to lists.
fn reference<'a>(reference: &Value, responses: &'a Value) -> Option<&'a Value> {
    let call = reference["resultOf"].as_str()?;
    let name = reference["name"].as_str()?;
    let response = values(responses).find(|r| r[2] == call && r[0] == name)?;
    let path = reference["path"].as_str()?;
    let mut result = vec![&response[1]];
    if !path.is_empty() {
        for part in path.strip_prefix('/')?.split('/') {
            let key = part.replace("~1", "/").replace("~0", "~");
            result = result.into_iter().flat_map(|v| {
                if key == "*" { return values(v).collect::<Vec<_>>(); }
                v.as_array().and_then(|a| key.parse::<usize>().ok().and_then(|i| a.get(i)))
                    .or_else(|| v.get(&key)).into_iter().collect()
            }).collect();
        }
    }
    (result.len() == 1).then(|| result[0])
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum IdKind { Email, Thread, Other }

fn visit_ids(value: &Value, kind: IdKind, field: &str, positive: bool,
    visit: &mut impl FnMut(IdKind, &str, Option<bool>, bool, &Value)) {
    let id_kind = match field {
        "emailId" | "emailIds" => IdKind::Email,
        "threadId" | "threadIds" | "threads" => IdKind::Thread,
        _ => kind,
    };
    let absent = matches!(field, "notFound" | "destroyed");
    let inferred = (positive && matches!(field, "ids" | "added" | "removed")).then_some(true);
    match value {
        Value::String(id) if matches!(field, "id" | "ids" | "emailId" | "emailIds" | "threadId" | "threadIds"
            | "threads" | "added" | "removed" | "created" | "updated" | "destroyed" | "notFound" | "upToId") => {
            visit(id_kind, id, inferred, absent, &Value::Null);
        }
        Value::Array(items) => for item in items {
            visit_ids(item, id_kind, field, positive, visit);
        },
        Value::Object(fields) => {
            let kind = if fields.get("@type").is_some_and(|v| v == "Email") { IdKind::Email } else { id_kind };
            if matches!(field, "updated" | "notUpdated" | "notDestroyed" | "threads") {
                for (id, item) in fields {
                    visit(kind, id, message_links_off(item), false, item);
                }
            }
            if let Some(id) = fields.get("id").and_then(Value::as_str) {
                visit(kind, id, message_links_off(value).filter(|flag| *flag).or(inferred).or_else(|| message_links_off(value)), absent, value);
            }
            for (key, item) in fields {
                if key != "id" { visit_ids(item, kind, key, positive, visit); }
            }
        }
        _ => {}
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
        let kind = match method.split_once('/').map(|(kind, _)| kind) {
            Some("Email") => IdKind::Email,
            Some("Thread") => IdKind::Thread,
            _ => IdKind::Other,
        };
        let flagged = matches!(method, "Email/query" | "Email/queryChanges") && call.is_some_and(|call| {
            requires_phishing(&call[1]["filter"])
                || reference(&call[1]["#filter"], responses).is_some_and(requires_phishing)
        });
        visit_ids(body, kind, "", flagged, &mut |kind, id, verdict, absent, item| {
            if id.is_empty() || id.starts_with('#') { return; }
            let identity = MessageId { login: login.into(), account: account.into(), id: id.into() };
            match kind {
                IdKind::Email => {
                    if absent { sources.absent.insert(identity.clone()); }
                    if verdict.is_some() { sources.messages.push((identity.clone(), verdict)); }
                    else { sources.ids.push(identity.clone()); }
                    if item.is_object() { blobs.note(identity, item); }
                }
                // A Thread/get already exposes these messages in emailIds.
                IdKind::Thread if !matches!(method, "Thread/get" | "Email/get") && !absent => {
                    sources.threads.insert(identity);
                }
                _ => {}
            }
        });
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

pub(crate) use crate::assistant::markdown::{source_links as urls, url_key};

/// HTTP problem details can be published even without a method response.
pub(crate) fn problem(client: &Client, value: &Value) {
    OBSERVER.with(|slot| {
        let scope = slot.borrow();
        if let Some(Observation { sink: Sink::Assistant(ctx), .. }) = scope.as_ref()
            .filter(|scope| scope.key == client.login_key()) {
            let mut urls = HashSet::new();
            collect_urls(value, &mut urls, false, false);
            ctx.record_mail_read(MailSources { urls, ..Default::default() });
        }
    });
}

fn collect_urls(value: &Value, out: &mut HashSet<String>, addresses: bool, skip_linked: bool) {
    match value {
        Value::String(text) => {
            out.extend(urls(text));
            if addresses {
                if let Some(mailto) = crate::assistant::markdown::source_address(text) {
                    out.insert(url_key(&mailto));
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| collect_urls(item, out, addresses, skip_linked)),
        Value::Object(fields) if skip_linked && fields.get("emailId").and_then(Value::as_str).is_some_and(|id| !id.is_empty()) => {}
        Value::Object(fields) => for (name, value) in fields {
            out.extend(urls(name));
            collect_urls(value, out, addresses, skip_linked);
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
            ("Email/queryChanges", json!({"removed":["removed"]}), "removed", None),
            ("Email/changes", json!({"destroyed":["destroyed"]}), "destroyed", None),
            ("Email/get", json!({"list":[],"notFound":["missing"]}), "missing", None),
            ("Email/set", json!({"notUpdated":{"stale":{"type":"stateMismatch"}}}), "stale", None),
            ("Email/query", json!({"upToId":"anchor"}), "anchor", None),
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