//! Explicitly run against the loopback Stalwart test server. No application profile or vault.
use super::*;
use crate::{gsearch, jmap, phish, quick_rules};
use base64::Engine;

const URL: &str = "http://127.0.0.1:18090";

fn connect(user: &str, password_var: &str) -> Client {
    let password = std::env::var(password_var).expect("set the loopback test account's password");
    let mut c = Client::connect(URL, user, &password, "").expect("loopback sign-in");
    // The fixture advertises the loopback listener by its hostname. Connect only by IPv4.
    for key in ["apiUrl", "uploadUrl", "downloadUrl", "eventSourceUrl"] {
        if let Some(path) = c.session[key].as_str().and_then(|url| url.strip_prefix("http://localhost:18090/")) {
            c.session[key] = json!(format!("{URL}/{path}"));
        }
    }
    c.set_live_session(c.session.clone());
    c
}

fn matching(c: &Client, tag: &str) -> Vec<Value> {
    let ids = c.query_all("Email/query", &c.account, json!({"subject": tag})).expect("query tagged mail");
    c.get_all("Email/get", &c.account, &ids, Some(&json!(["id", "subject", "keywords", "mailboxIds", "blobId"])))
        .expect("read tagged mail").into_iter().filter(|m| m["subject"].as_str().is_some_and(|s| s.contains(tag))).collect()
}

struct Cleanup<'a> {
    alice: &'a Client,
    bob: &'a Client,
    tag: &'a str,
    extra: Vec<Box<dyn FnOnce() + 'a>>,
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_conversation_rows() {
    use std::sync::{Arc, mpsc};
    use std::time::Duration;
    use crate::{mail, thread_rows, ui::actions, undo};

    let alice = Arc::new(connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD"));
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let tag = format!("v32thread{}", chrono::Utc::now().timestamp_millis());
    struct ExactCleanup<'a> { client: &'a Client, ids: Vec<String> }
    impl Drop for ExactCleanup<'_> {
        fn drop(&mut self) {
            if !self.ids.is_empty() {
                assert_eq!(self.client.destroy(&self.ids).expect("clean up test messages"), self.ids.len());
                eprintln!("Cleaned all {} fixtures by id", self.ids.len());
            }
        }
    }
    let mut cleanup = ExactCleanup { client: &alice, ids: vec![] };
    let roles = alice.role_ids().unwrap();
    let (inbox, sent, trash) = (&roles["inbox"], &roles["sent"], &roles["trash"]);
    let (archive, junk) = (&roles["archive"], &roles["junk"]);
    let mut create = |i: u32, folder: &str, reply: bool, subject: &str, own: bool, seen: bool, starred: bool| {
        let (sender, receiver) = if own { (&alice.username, &bob.username) } else { (&bob.username, &alice.username) };
        let mut keywords = serde_json::Map::new();
        if seen { keywords.insert("$seen".into(), json!(true)); }
        if starred { keywords.insert("$flagged".into(), json!(true)); }
        let mut m = json!({
            "mailboxIds": {folder: true}, "keywords": keywords,
            "from": [{"email": sender}], "to": [{"email": receiver}], "messageId": [format!("{tag}.{i}@barbican.test")],
            "subject": subject, "receivedAt": format!("2026-12-03T10:00:{i:02}Z"),
            "bodyStructure": {"partId": "t", "type": "text/plain"}, "bodyValues": {"t": {"value": "Local conversation fixture."}}
        });
        if reply {
            m["inReplyTo"] = json!([format!("{tag}.01@barbican.test")]);
            m["references"] = m["inReplyTo"].clone();
        } else if i == 1 {
            m["messageId"] = json!([format!("{tag}.01@barbican.test")]);
        }
        let r = alice.call(json!([["Email/set", {"accountId": alice.account, "create": {"fixture": m}}, "c"]])).unwrap();
        let id = r[0][1]["created"]["fixture"]["id"].as_str().unwrap_or_else(|| panic!("fixture create: {}", r[0][1])).to_string();
        cleanup.ids.push(id.clone());
        id
    };
    let subject = format!("{tag} reply plan");
    let root = create(1, inbox, false, &subject, false, false, false);
    let sent_id = create(2, sent, true, &format!("Re: {subject}"), true, true, false);
    let second = create(3, inbox, true, &format!("Re: {subject}"), false, true, true);
    let different = create(4, inbox, false, &format!("{tag} independent fixture"), false, true, false);
    let read = |ids: &[String]| alice.get_all("Email/get", &alice.account, &ids.iter().cloned().map(Value::from).collect::<Vec<_>>(),
        Some(&json!(["id", "mailboxIds", "keywords", "threadId"]))).unwrap();
    let tid = read(std::slice::from_ref(&root))[0]["threadId"].clone();
    let filter = json!({"inMailbox": inbox});
    let page = alice.list_page(filter.clone(), 0, None, 50, true).unwrap();
    let row = |emails: &[Value]| -> Value {
        let found: Vec<_> = emails.iter().filter(|m| m["threadId"] == tid).collect();
        assert_eq!(found.len(), 1);
        found[0].clone()
    };
    let find = |m: &Value| thread_rows::members(m).map(|m| m["id"].as_str().unwrap().to_string()).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(row(&page.emails)["id"], second);
    assert_eq!(find(&row(&page.emails)), [root.clone(), second.clone()].into_iter().collect());
    assert!(thread_rows::unread(&row(&page.emails)));
    assert_eq!(page.threads[tid.as_str().unwrap()], 3);
    let sent_page = alice.list_page(json!({"inMailbox": sent}), 0, None, 50, true).unwrap();
    assert_eq!(find(&row(&sent_page.emails)), [sent_id.clone()].into_iter().collect());
    assert_eq!(alice.list_page(filter.clone(), 0, None, 50, false).unwrap().emails.iter().filter(|m| m["threadId"] == tid).count(), 2);
    eprintln!("PASS Inbox collapses two replies, Sent has its own row, and per-message mode shows two Inbox rows");

    let (send, events) = mpsc::channel();
    let listener = alice.clone();
    std::thread::spawn(move || {
        let _ = listener.watch(&["Email", "Thread"], &mut |event| {
            let stop = matches!(&event, jmap::PushEvent::State(v) if crate::livesync::pushed_types(v, &listener.account).contains("Email"));
            send.send(event).is_ok() && !stop
        });
    });
    assert_eq!(events.recv_timeout(Duration::from_secs(10)).unwrap(), jmap::PushEvent::Open);
    let reply = create(5, inbox, true, &format!("Re: {subject}"), false, false, false);
    loop {
        if let jmap::PushEvent::State(v) = events.recv_timeout(Duration::from_secs(20)).unwrap() {
            if crate::livesync::pushed_types(&v, &alice.account).contains("Email") { break; }
        }
    }
    let mut rows = page.emails;
    let mut total = page.total;
    let mut sizes = page.threads;
    let delta = alice.list_delta(&filter, page.query_state.as_deref().unwrap(), page.email_state.as_deref().unwrap(),
        page.thread_state.as_deref().unwrap(), true, &rows).unwrap().expect("collapsed queryChanges");
    jmap::apply_list_delta(&mut rows, &mut total, &mut sizes, &delta);
    assert_eq!(row(&rows)["id"], reply);
    assert_eq!(sizes[tid.as_str().unwrap()], 4);
    assert_eq!(total, page.total);
    eprintln!("PASS SSE Email push plus collapsed Email/queryChanges replaced the representative without adding a row");

    mail::install_mailboxes(&alice.account, &alice.state_key(), alice.mailboxes().unwrap());
    let load = mail::start_list(filter.clone());
    let before = read(&[root.clone(), second.clone(), reply.clone(), sent_id.clone(), different.clone()]);
    for action in ["star".to_string(), format!("move:{sent}"), "delete".into()] {
        mail::list_landed_local(load.generation, jmap::ListPage { total, emails: rows.clone(), threads: sizes.clone(), ..Default::default() });
        let ids = mail::action_ids(std::slice::from_ref(&reply));
        assert_eq!(ids.iter().cloned().collect::<std::collections::BTreeSet<_>>(), [root.clone(), second.clone(), reply.clone()].into_iter().collect());
        let mut planned = actions::run_resolved_rows(&ids, &action, inbox, "", &ids, true);
        mail::apply_remote_record(&alice, &mut planned.plan).unwrap();
        mail::settle(&planned.revert, true);
        let after = read(&before.iter().map(|m| m["id"].as_str().unwrap().to_string()).collect::<Vec<_>>());
        for m in &after {
            let prior = before.iter().find(|p| p["id"] == m["id"]).unwrap();
            if m["id"] == different || m["id"] == sent_id { assert_eq!(m, prior); }
            else if action == "star" { assert_eq!(m["keywords"]["$flagged"], true); }
            else {
                let target = if action == "delete" { trash } else { sent };
                assert_eq!(m["mailboxIds"], json!({target: true}));
            }
        }
        let u = planned.undo.expect("one Undo for the row");
        assert!(planned.plan.failures.is_empty(), "{:?}", planned.plan.failures);
        let patches: Vec<_> = u.rows.iter().map(|(_, m)| {
            let id = m["id"].as_str().unwrap();
            let patch = planned.plan.restore_patches.get(id).cloned().unwrap_or_else(|| undo::restore_patch(m, &u.action, u.read_after));
            (id.to_string(), patch)
        }).collect();
        assert_eq!(patches.len(), 3);
        assert_eq!(alice.update("Email/set", &alice.account, patches).unwrap().0, 3);
        let restored = read(&before.iter().map(|m| m["id"].as_str().unwrap().to_string()).collect::<Vec<_>>());
        assert_eq!(restored, before);
        eprintln!("PASS {action} touched only Inbox members of the conversation; Undo restored each original state");
    }

    let install = |filter: Value| {
        let page = alice.list_page(filter.clone(), 0, None, 50, true).unwrap();
        let generation = mail::start_list(filter).generation;
        mail::list_landed_local(generation, page);
    };
    for action in ["delete", "spam"] {
        install(filter.clone());
        let mut planned = actions::run_resolved(std::slice::from_ref(&reply), action, inbox, &reply, std::slice::from_ref(&reply));
        assert_eq!(planned.plan.ids, [reply.clone()]);
        mail::apply_remote_record(&alice, &mut planned.plan).unwrap();
        let dst = if action == "spam" { junk } else { trash };
        assert_eq!(read(std::slice::from_ref(&reply))[0]["mailboxIds"], json!({dst: true}));
        assert_eq!(read(&[root.clone(), second.clone()]).iter().map(|m| &m["mailboxIds"]).collect::<Vec<_>>(), [&json!({inbox: true}); 2]);
        let u = planned.undo.unwrap();
        let patch = undo::restore_patch(&u.rows[0].1, action, u.read_after);
        assert_eq!(alice.update("Email/set", &alice.account, vec![(reply.clone(), patch)]).unwrap().0, 1);
    }
    eprintln!("PASS non-expanding reader Delete and spam writes affected only the chosen reply");

    install(filter.clone());
    assert_eq!(alice.move_to(std::slice::from_ref(&second), archive).unwrap().0, 1);
    let ids = mail::action_ids(std::slice::from_ref(&reply));
    assert!(ids.contains(&second));
    let mut planned = actions::run_resolved_rows(&ids, "delete", inbox, "", &ids, true);
    mail::apply_remote_record(&alice, &mut planned.plan).unwrap();
    assert_eq!(planned.plan.failures.first().map(|f| &f.0), Some(&second));
    assert_eq!(planned.plan.failures.len(), 1);
    assert_eq!(read(std::slice::from_ref(&second))[0]["mailboxIds"], json!({archive: true}));
    let patches = planned.plan.restore_patches.into_iter().collect::<Vec<_>>();
    assert_eq!(patches.len(), 2);
    assert_eq!(alice.update("Email/set", &alice.account, patches).unwrap().0, 2);
    assert_eq!(read(std::slice::from_ref(&reply))[0]["mailboxIds"], json!({inbox: true}));
    assert_eq!(read(std::slice::from_ref(&second))[0]["mailboxIds"], json!({archive: true}));
    eprintln!("PASS a sibling moved by another client before sync stayed in Archive through Delete and Undo");

    assert_eq!(alice.set_keyword(std::slice::from_ref(&reply), "$flagged", true).unwrap().0, 1);
    install(json!({"hasKeyword": "$flagged"}));
    let ids = mail::action_ids(std::slice::from_ref(&reply));
    assert_eq!(ids.iter().cloned().collect::<std::collections::BTreeSet<_>>(), [reply.clone(), second.clone()].into_iter().collect());
    let mut planned = actions::run_resolved_rows(&ids, "delete", "", "", &ids, true);
    mail::apply_remote_record(&alice, &mut planned.plan).unwrap();
    assert!(planned.plan.failures.is_empty(), "{:?}", planned.plan.failures);
    assert!(read(&ids).iter().all(|m| m["mailboxIds"] == json!({trash: true})));
    assert_eq!(alice.update("Email/set", &alice.account, planned.plan.restore_patches.into_iter().collect()).unwrap().0, 2);
    assert_eq!(read(std::slice::from_ref(&reply))[0]["mailboxIds"], json!({inbox: true}));
    assert_eq!(read(std::slice::from_ref(&second))[0]["mailboxIds"], json!({archive: true}));
    eprintln!("PASS Starred Delete moves matched Inbox and Archive members and Undo restores each source");

    let trash_a = create(6, trash, true, &format!("Re: {subject}"), false, true, false);
    let trash_b = create(7, trash, true, &format!("Re: {subject}"), false, true, false);
    let stale_trash = create(8, trash, true, &format!("Re: {subject}"), false, true, false);
    install(json!({"inMailbox": trash}));
    let ids = mail::action_ids(std::slice::from_ref(&stale_trash));
    assert_eq!(ids.iter().cloned().collect::<std::collections::BTreeSet<_>>(), [trash_a.clone(), trash_b.clone(), stale_trash.clone()].into_iter().collect());
    assert_eq!(alice.move_to(std::slice::from_ref(&stale_trash), archive).unwrap().0, 1);
    let mut planned = actions::run_resolved_rows(&ids, "delete", trash, "", &ids, true);
    assert!(planned.plan.permanent);
    assert!(planned.undo.is_none());
    mail::apply_remote_record(&alice, &mut planned.plan).unwrap();
    assert_eq!(planned.plan.failures.len(), 1);
    assert_eq!(planned.plan.failures[0].0, stale_trash);
    let survivors = read(&ids);
    cleanup.ids.retain(|id| !ids.contains(id) || survivors.iter().any(|m| m["id"] == *id));
    assert_eq!(survivors.len(), 1);
    assert_eq!(survivors[0]["id"], stale_trash);
    assert_eq!(survivors[0]["mailboxIds"], json!({archive: true}));
    assert_eq!(read(&[root.clone(), second.clone(), reply.clone(), sent_id, different]).len(), 5);
    eprintln!("PASS permanent Trash Delete destroyed both Trash replies and preserved the conversation elsewhere");

    let roles = &alice.session["accounts"][&alice.account]["accountCapabilities"]["urn:ietf:params:jmap:mail"];
    eprintln!("Stalwart emailQuerySortOptions: {}", roles["emailQuerySortOptions"]);
    assert_eq!(alice.set_keyword(&[root.clone(), reply.clone()], "$seen", false).unwrap().0, 2);
    let page = alice.list_page(json!({"operator": "AND", "conditions": [filter.clone(), {"notKeyword": "$seen"}]}), 0, None, 50, true).unwrap();
    let mut unread = row(&page.emails);
    unread["__unreadSection"] = json!(true);
    let ids = [reply.clone()];
    let load = mail::start_list(filter);
    mail::list_landed_local(load.generation, jmap::ListPage { total: 1, emails: vec![unread], ..Default::default() });
    let planned = actions::run_resolved(&ids, "delete", mail::CONV, &reply, &ids);
    mail::apply_remote(&alice, &planned.plan).unwrap();
    assert_eq!(read(std::slice::from_ref(&reply))[0]["mailboxIds"], json!({trash: true}));
    assert_eq!(read(std::slice::from_ref(&root))[0]["mailboxIds"], json!({inbox: true}));
    assert!(mail::list_ids().contains(&root));
    eprintln!("PASS deleting an unread representative card promoted the other unread Inbox message");

    let mut message = alice.list_page(json!({"inMailbox": inbox}), 0, None, 50, true).unwrap().emails.into_iter().find(|m| m["id"] == root).unwrap();
    crate::unified::tag_row(&mut message, "alice@barbican.test", None, &alice.state_key());
    let qualified = message["id"].as_str().unwrap().to_string();
    let load = mail::start_list(json!({"unified": true}));
    mail::list_landed_local(load.generation, jmap::ListPage { total: 1, emails: vec![message], ..Default::default() });
    let mut rows = mail::list_rows();
    assert!(rows.iter().any(|row| row.id == qualified && row.unread));
    mail::mark_read_local(&mut rows, &qualified);
    assert_eq!(alice.set_keyword(std::slice::from_ref(&root), "$seen", true).unwrap().0, 1);
    assert!(rows.iter().any(|row| row.id == qualified && !row.unread));
    assert_eq!(read(std::slice::from_ref(&root))[0]["keywords"]["$seen"], true);
    eprintln!("PASS marking the unread card read cleared the unified row's bold and persisted $seen");
}

#[test]
#[ignore = "creates a temporary folder with 4,300 messages on loopback Stalwart"]
fn live_conversation_search_cap() {
    use std::time::Instant;

    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let tag = format!("v32search{}", chrono::Utc::now().timestamp_millis());
    let folder = alice.create_mailbox(&tag, None).unwrap();
    struct SearchCleanup<'a> { client: &'a Client, folder: String, ids: Vec<String> }
    impl Drop for SearchCleanup<'_> {
        fn drop(&mut self) {
            let mut removed = 0;
            for chunk in self.ids.chunks(64) { removed += self.client.destroy(chunk).unwrap_or_default(); }
            let result = self.client.delete_mailbox(&self.folder);
            eprintln!("Cleaned {removed}/{} search fixtures and temporary folder: {result:?}", self.ids.len());
            if !std::thread::panicking() {
                assert_eq!(removed, self.ids.len());
                result.unwrap();
            }
        }
    }
    let mut cleanup = SearchCleanup { client: &alice, folder: folder.clone(), ids: vec![] };
    for start in (0..4300).step_by(64) {
        let create: serde_json::Map<String, Value> = (start..(start + 64).min(4300)).map(|i| {
            let subject = if i < 64 { format!("{tag} big thread") } else { format!("{tag} search row {i}") };
            let mut email = json!({
                "mailboxIds": {folder.clone(): true}, "keywords": {"$seen": true},
                "from": [{"email": "bob@barbican.test"}], "to": [{"email": "alice@barbican.test"}],
                "messageId": [format!("{tag}.{i}@barbican.test")], "subject": subject,
                "receivedAt": if i < 64 { "2026-12-03T10:02:00Z" } else { "2026-12-03T10:00:00Z" },
                "bodyStructure": {"partId": "t", "type": "text/plain"}, "bodyValues": {"t": {"value": "Loopback search fixture."}}
            });
            if i > 0 && i < 64 {
                email["inReplyTo"] = json!([format!("{tag}.0@barbican.test")]);
                email["references"] = email["inReplyTo"].clone();
            }
            (format!("m{i}"), email)
        }).collect();
        let n = create.len();
        let response = alice.call(json!([["Email/set", {"accountId": alice.account, "create": create}, "create"]])).unwrap();
        let created = response[0][1]["created"].as_object().unwrap_or_else(|| panic!("fixture create: {}", response[0][1]));
        cleanup.ids.extend(created.values().map(|m| m["id"].as_str().unwrap().to_string()));
        assert_eq!(created.len(), n);
    }
    let filter = json!({"inMailbox": folder, "text": tag});
    let deadline = Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let result = alice.call(json!([["Email/query", {"accountId": alice.account, "filter": filter, "limit": 1, "calculateTotal": true}, "index"]])).unwrap();
        if result[0][1]["total"] == 4300 { break; }
        assert!(Instant::now() < deadline, "index did not reach 4,300 messages: {}", result[0][1]["total"]);
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let start = Instant::now();
    let ids = alice.query_all("Email/query", &alice.account, json!({"filter": filter})).unwrap();
    let full = start.elapsed();
    assert_eq!(ids.len(), 4300);
    let start = Instant::now();
    let first = alice.list_page(filter.clone(), 0, None, 50, true).unwrap();
    let cold = start.elapsed();
    let big = first.emails.iter().find(|m| m["subject"].as_str().is_some_and(|s| s.ends_with("big thread"))).unwrap();
    let thread = big["threadId"].as_str().unwrap();
    assert_eq!(first.threads[thread], 64);
    assert_eq!(crate::thread_rows::members(big).count(), 32);
    assert_eq!(big["__threadPartial"], true);
    let start = Instant::now();
    let warm = alice.list_page(filter.clone(), 0, None, 50, true).unwrap();
    let warm_time = start.elapsed();
    assert_eq!(warm.query_state, first.query_state);
    assert_eq!(alice.complete_conversation(&filter, thread).unwrap().len(), 64);
    eprintln!("PASS broad text search across 4,300 live messages: legacy uncapped hit scan alone {full:?}; capped collapsed page cold {cold:?}, same state warm {warm_time:?}; displayed 32/64 and resolved all 64 for action");
}

impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        for f in self.extra.drain(..).rev() { f(); }
        for client in [self.alice, self.bob] {
            let ids: Vec<_> = matching(client, self.tag).iter().filter_map(|m| m["id"].as_str().map(String::from)).collect();
            if !ids.is_empty() { eprintln!("Cleaned {} tagged messages", client.destroy(&ids).expect("delete only test mail")); }
        }
    }
}

struct ReviewFixture<'a> {
    client: &'a Client,
    ids: Vec<String>,
}

impl ReviewFixture<'_> {
    fn create(&mut self, messages: Vec<Value>) -> Vec<String> {
        let create: serde_json::Map<_, _> = messages.into_iter().enumerate()
            .map(|(i, m)| (format!("probe{i}"), m)).collect();
        let n = create.len();
        let reply = self.client.call(json!([["Email/set", {"accountId": self.client.account, "create": create}, "create"]])).unwrap();
        let created = reply[0][1]["created"].as_object().unwrap_or_else(|| panic!("fixture create: {}", reply[0][1]));
        let ids: Vec<_> = (0..n).filter_map(|i| created.get(&format!("probe{i}"))?["id"].as_str().map(String::from)).collect();
        self.ids.extend(ids.iter().cloned());
        assert_eq!(ids.len(), n);
        ids
    }
}

impl Drop for ReviewFixture<'_> {
    fn drop(&mut self) {
        let removed: usize = self.ids.chunks(64).map(|ids| self.client.destroy(ids).unwrap_or_default()).sum();
        eprintln!("Cleaned {removed}/{} round-three fixture messages by id", self.ids.len());
        if !std::thread::panicking() { assert_eq!(removed, self.ids.len()); }
    }
}

fn review_message(tag: &str, i: usize, thread: bool, box_ids: Value, seen: bool, time: &str) -> Value {
    let mut m = json!({
        "mailboxIds": box_ids, "keywords": if seen { json!({"$seen": true}) } else { json!({}) },
        "from": [{"email": "bob@barbican.test"}], "to": [{"email": "alice@barbican.test"}],
        "messageId": [format!("{tag}.{i}@barbican.test")],
        "subject": if thread { format!("{tag} conversation") } else { format!("{tag} other row {i}") },
        "receivedAt": time, "bodyStructure": {"partId": "t", "type": "text/plain"}, "bodyValues": {"t": {"value": "Loopback fixture."}}
    });
    if thread && i != 0 {
        m["inReplyTo"] = json!([format!("{tag}.0@barbican.test")]);
        m["references"] = m["inReplyTo"].clone();
    }
    m
}

#[test]
#[ignore = "requires the loopback Stalwart alice test account"]
fn live_conversation_round_three() {
    use crate::{mail, thread_rows, ui::actions, unified};
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let alice = Arc::new(connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD"));
    let roles = alice.role_ids().unwrap();
    let (inbox, archive, junk, trash) = (&roles["inbox"], &roles["archive"], &roles["junk"], &roles["trash"]);
    let tag = format!("v32roundthree{}", chrono::Utc::now().timestamp_millis());
    let mut fixture = ReviewFixture { client: &alice, ids: vec![] };
    let created = fixture.create((0..48).map(|i| {
        let boxes = match i {
            0 => json!({inbox: true, archive: true}),
            40 => json!({junk: true}),
            _ => json!({inbox: true}),
        };
        let hour = if i > 40 { 11 } else { 10 };
        let time = format!("2026-11-02T{hour}:00:{i:02}Z");
        review_message(&tag, i, i <= 40, boxes, i != 0 && i != 40, &time)
    }).collect());
    let root = &created[0];
    let latest = &created[39];
    let spam = &created[40];
    let read = |ids: &[String]| alice.get_all("Email/get", &alice.account, &ids.iter().cloned().map(Value::from).collect::<Vec<_>>(),
        Some(&json!(["id", "threadId", "mailboxIds", "keywords"]))).unwrap();
    let tid = read(std::slice::from_ref(root))[0]["threadId"].as_str().unwrap().to_string();
    mail::install_mailboxes(&alice.account, &alice.state_key(), alice.mailboxes().unwrap());
    let server_thread = alice.thread_emails(latest).unwrap();
    let (shown, _, hidden_spam) = mail::conversation_visibility(latest, &server_thread, false);
    assert_eq!(hidden_spam, 1);
    let marks = mail::unread_open_ids(latest, &shown);
    assert_eq!(marks, [root.clone()]);
    assert!(mail::unread_open_ids(latest, &mail::conversation_visibility(latest, &server_thread, true).0).contains(spam));
    assert_eq!(alice.set_keyword(&marks, "$seen", true).unwrap().0, 1);
    assert_ne!(read(std::slice::from_ref(spam))[0]["keywords"]["$seen"], true);
    assert_eq!(alice.set_keyword(&marks, "$seen", false).unwrap().0, 1);
    eprintln!("PASS opening selected visible unread messages and left the hidden Spam reply unread");

    let filter = json!({"operator": "AND", "conditions": [
        {"inMailbox": inbox}, {"after": "2026-11-02T09:59:59Z"}, {"before": "2026-11-02T12:00:00Z"}]});
    let (page, section) = mail::fetch_list(&alice, filter.clone(), 1, &[], Some(5), true).unwrap();
    let row = page.emails.iter().find(|m| m["threadId"] == tid).unwrap();
    assert_eq!(page.emails[0]["id"], *latest);
    assert_eq!(row["__unreadSection"], true);
    assert_eq!(row["__threadPartial"], true);
    assert_eq!(page.threads[&tid], 41);
    assert!(thread_rows::members(row).count() <= thread_rows::HYDRATION_LIMIT);
    assert!(thread_rows::unread(row));
    let total = page.total;
    let generation = mail::start_list(filter.clone()).generation;
    mail::list_loaded(&alice, generation, Ok((page, section))).unwrap().unwrap();
    let hydrate = |row_id: &str, filter: &Value, generation| {
        let mut members = alice.complete_conversation(filter, &tid).unwrap();
        members.retain(|m| m["id"] != unified::real_id(row_id));
        if let Some((login, shared, _)) = unified::parse_row(row_id) {
            let key = unified::source_key(login, shared);
            for m in &mut members { unified::tag_row(m, login, shared, &key); }
        }
        assert!(mail::complete_conversations(generation, vec![(row_id.into(), members)]));
        mail::action_ids(&[row_id.into()])
    };
    let ids = hydrate(latest, &filter, generation);
    assert_eq!(ids.len(), 40);
    let mut deleted = actions::run_resolved_rows(&ids, "delete", inbox, latest, &ids, true);
    assert_eq!(mail::list_counts().0, total - 1);
    mail::apply_remote_record(&alice, &mut deleted.plan).unwrap();
    assert!(deleted.plan.failures.is_empty(), "{:?}", deleted.plan.failures);
    assert_eq!(deleted.plan.restore_patches[root]["mailboxIds"], json!({inbox: true, archive: true}));
    assert!(read(&ids).iter().all(|m| m["mailboxIds"] == json!({trash: true})));
    assert_eq!(alice.update("Email/set", &alice.account, deleted.plan.restore_patches.into_iter().collect()).unwrap().0, 40);
    assert_eq!(read(std::slice::from_ref(root))[0]["mailboxIds"], json!({inbox: true, archive: true}));
    eprintln!("PASS old unread lead promoted in a 40-message Inbox row, Delete moved all 40 and Undo restored Inbox+Archive");

    let archive_filter = json!({"inMailbox": archive});
    let page = alice.list_page(archive_filter.clone(), 0, None, 200, true).unwrap();
    let generation = mail::start_list(archive_filter).generation;
    mail::list_landed_local(generation, page).unwrap();
    let mut archived = actions::run_resolved_rows(std::slice::from_ref(root), "archive", archive, root, std::slice::from_ref(root), true);
    mail::apply_remote_record(&alice, &mut archived.plan).unwrap();
    assert!(archived.plan.failures.is_empty(), "{:?}", archived.plan.failures);
    assert_eq!(read(std::slice::from_ref(root))[0]["mailboxIds"], json!({inbox: true, archive: true}));
    eprintln!("PASS Archive in Archive succeeds with both mailbox memberships intact");

    unified::set_active("alice@barbican.test", alice.clone());
    let deadline = Instant::now() + Duration::from_secs(20);
    let (emails, total, threads) = loop {
        let (rows, total, threads) = unified::fetch(Some(tag.clone()), &HashMap::new(), &HashMap::new(), 50, true).unwrap();
        if rows.iter().any(|m| unified::real_id(m["id"].as_str().unwrap_or("")) == latest) { break (rows, total, threads); }
        assert!(Instant::now() < deadline, "search index did not show the unified fixture");
        std::thread::sleep(Duration::from_millis(100));
    };
    let representative = emails.iter().find(|m| unified::real_id(m["id"].as_str().unwrap_or("")) == latest).unwrap()["id"].as_str().unwrap().to_string();
    let generation = mail::start_list(json!({"unified": true, "text": tag})).generation;
    mail::list_landed_local(generation, jmap::ListPage { emails, total, threads, ..Default::default() }).unwrap();
    let single = std::slice::from_ref(&representative);
    let removed = actions::run_resolved(single, "delete", mail::CONV, &representative, single);
    mail::apply_remote(&alice, &removed.plan).unwrap();
    let promoted = mail::list_ids().into_iter().find(|id| mail::email(id).is_some_and(|m| m["threadId"] == tid)).unwrap();
    let partial = mail::partial_conversations(std::slice::from_ref(&promoted)).pop().unwrap();
    assert_eq!(partial["__viewMailbox"], *inbox);
    let filter = partial.get("__conversationFilter").unwrap();
    let ids = hydrate(&promoted, filter, generation);
    assert_eq!(ids.len(), 39);
    let mut star = actions::run_resolved_rows(&ids, "star", unified::FOLDER_ID, &promoted, &ids, true);
    mail::apply_remote_record(&alice, &mut star.plan).unwrap();
    assert!(star.plan.failures.is_empty());
    assert!(read(&created[..39]).iter().all(|m| m["keywords"]["$flagged"] == true));
    assert_ne!(read(std::slice::from_ref(latest))[0]["keywords"]["$flagged"], true);
    assert_ne!(read(std::slice::from_ref(spam))[0]["keywords"]["$flagged"], true);
    unified::clear();
    eprintln!("PASS All inboxes retained its source filter after card Delete and Star reached all 39 remaining Inbox members");
}

#[test]
#[ignore = "creates a temporary 10,000-message thread on loopback Stalwart"]
fn live_conversation_action_ten_thousand() {
    use crate::{mail, ui::actions};
    use std::time::Instant;

    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let tag = format!("v32scale{}", chrono::Utc::now().timestamp_millis());
    let folder = alice.create_mailbox(&tag, None).unwrap();
    struct FolderCleanup<'a>(&'a Client, String);
    impl Drop for FolderCleanup<'_> {
        fn drop(&mut self) {
            let result = self.0.delete_mailbox(&self.1);
            eprintln!("Cleaned temporary scale-test folder: {result:?}");
            if !std::thread::panicking() { result.unwrap(); }
        }
    }
    let _folder_cleanup = FolderCleanup(&alice, folder.clone());
    let mut fixture = ReviewFixture { client: &alice, ids: vec![] };
    for start in (0..10_000).step_by(64) {
        fixture.create((start..(start + 64).min(10_000)).map(|i| {
            review_message(&tag, i, true, json!({folder.clone(): true}), true, "2026-11-02T10:00:00Z")
        }).collect());
    }
    mail::install_mailboxes(&alice.account, &alice.state_key(), alice.mailboxes().unwrap());
    let filter = json!({"inMailbox": folder});
    let page = alice.list_page(filter.clone(), 0, None, 10, true).unwrap();
    assert_eq!((page.total, page.emails.len()), (1, 1));
    let row = &page.emails[0];
    let lead = row["id"].as_str().unwrap().to_string();
    let tid = row["threadId"].as_str().unwrap().to_string();
    assert_eq!(page.threads[&tid], 10_000);
    let generation = mail::start_list(filter.clone()).generation;
    mail::list_landed_local(generation, page).unwrap();
    let worker = Instant::now();
    let mut members = alice.complete_conversation(&filter, &tid).unwrap();
    let lookup_time = worker.elapsed();
    members.retain(|m| m["id"] != lead);
    let ui = Instant::now();
    assert!(mail::complete_conversations(generation, vec![(lead.clone(), members)]));
    let ids = mail::action_ids(std::slice::from_ref(&lead));
    assert!(ids.iter().all(|id| mail::has_email(id)));
    let mut planned = actions::run_resolved_rows(&ids, "delete", &folder, "", &ids, true);
    let ui_time = ui.elapsed();
    assert_eq!(planned.plan.ids.len(), 10_000);
    assert_eq!(mail::list_counts(), (0, 0));
    let remote = Instant::now();
    mail::apply_remote_record(&alice, &mut planned.plan).unwrap();
    let write_time = remote.elapsed();
    assert!(planned.plan.failures.is_empty(), "{} failed: {:?}", planned.plan.failures.len(), planned.plan.failures.first());
    assert_eq!(planned.plan.restore_patches.len(), 10_000);
    eprintln!("PASS 10,000-message Delete: exact membership lookup {lookup_time:?}, list completion/validation/optimistic action {ui_time:?}, server write {write_time:?}");
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_reader_parity() {
    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let tag = format!("v31reader{}", chrono::Utc::now().timestamp_millis());
    let mut cleanup = Cleanup { alice: &alice, bob: &bob, tag: &tag, extra: vec![] };
    let roles = alice.role_ids().expect("Alice's mailbox roles");
    let inbox = roles.get("inbox").unwrap();
    let tnef = base64::engine::general_purpose::STANDARD.encode(crate::tnef::demo_bytes());
    let mime = format!("From: Bob <bob@barbican.test>\r\nTo: alice@barbican.test\r\n\
        Message-ID: <{tag}@barbican.test>\r\nSubject: {tag} calendar\r\nMIME-Version: 1.0\r\n\
        Content-Type: multipart/mixed; boundary=\"probe\"\r\n\r\n--probe\r\nContent-Type: application/ms-tnef; name=\"winmail.dat\"\r\n\
        Content-Disposition: attachment; filename=\"winmail.dat\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{tnef}\r\n--probe--\r\n");
    let blob = alice.upload(mime.as_bytes().to_vec(), "message/rfc822").expect("upload fixture").0;
    let r = alice.call(json!([["Email/import", {"accountId": alice.account, "emails": {
        "probe": {"blobId": blob, "mailboxIds": {inbox: true}, "keywords": {}}
    }}, "fixture"]])).expect("import fixture");
    let id = r[0][1]["created"]["probe"]["id"].as_str().expect("fixture id").to_string();

    let (body, _) = crate::msgload::fetch_for_open(&alice, &id, false).expect("open through message loader");
    let prepared = crate::msgload::prepared_body(&alice, &id, &body);
    assert!(prepared.html.as_deref().unwrap_or_default().contains("Recovered from winmail.dat"));
    let att = &crate::tnef::shown_attachments(&body)[0];
    assert_eq!(att["name"], "Notes.txt");
    assert_eq!(crate::tnef::fetch(&alice, att).unwrap(), b"Reader notes.\r\n");
    eprintln!("PASS open expands TNEF body; extracted attachment downloads byte-for-byte");

    // forwarding (and its draft) carries the winmail.dat itself, by its real blob
    let winmail = body["attachments"][0].clone();
    assert_eq!(winmail["name"], "winmail.dat");
    let winmail_blob = winmail["blobId"].as_str().expect("the server's own blob").to_string();
    crate::compose::reset();
    crate::compose::start(crate::compose::ComposeKind::Forward, Some(&body), "alice@barbican.test", &[]);
    let carried = crate::compose::outgoing(&Default::default()).attachments;
    crate::compose::reset();
    assert_eq!(carried.iter().map(|a| (a.name.as_str(), a.blob_id.as_str())).collect::<Vec<_>>(), [("winmail.dat", winmail_blob.as_str())]);
    let fwd = jmap::Outgoing { subject: format!("Fwd: {tag} calendar"), attachments: carried, ..Default::default() };
    let fwd_draft = alice.save_draft(&fwd, None).expect("save the forward as a draft");
    let fwd_saved = alice.email_body(&fwd_draft).unwrap();
    assert_eq!(fwd_saved["attachments"][0]["name"], "winmail.dat");
    assert_eq!(alice.download(fwd_saved["attachments"][0]["blobId"].as_str().unwrap(), "winmail.dat", "application/ms-tnef").unwrap(), crate::tnef::demo_bytes());
    eprintln!("PASS forwarding a winmail.dat message carries the original winmail.dat");

    // another login's attachment reaches this login's account (download, then upload)
    let moved = crate::reader::carry_blob(&alice, &bob, &bob.account, &winmail).expect("carry across logins");
    assert_eq!(bob.download(&moved, "winmail.dat", "application/ms-tnef").unwrap(), crate::tnef::demo_bytes());
    let inner = crate::reader::carry_blob(&alice, &bob, &bob.account, att).expect("carry a file inside the winmail.dat");
    assert_eq!(bob.download(&inner, "Notes.txt", "text/plain").unwrap(), b"Reader notes.\r\n");
    eprintln!("PASS attachments of another login carried into the active login byte-for-byte");

    let blob = body["blobId"].as_str().unwrap();
    let (_, raw) = fetch_source(&alice, blob).expect("source");
    assert_eq!(raw.as_slice(), mime.as_bytes());
    let outgoing = jmap::Outgoing { subject: format!("Fwd: {tag}"), attachments: vec![jmap::Attachment {
        name: crate::dlnames::forward_name(&body), blob_id: blob.to_string(), size: raw.len(), mime: "message/rfc822".into(),
    }], ..Default::default() };
    let draft = alice.save_draft(&outgoing, None).expect("save forwarded attachment without sending");
    let saved = alice.email_body(&draft).unwrap();
    assert_eq!(saved["attachments"][0]["type"], "message/rfc822");
    eprintln!("PASS source preserves MIME bytes; forwarding saves a real message/rfc822 attachment");

    let filter = json!({"subject": tag});
    let hits = gsearch::search_mail(&alice, &gsearch::parse(&tag), &roles, &[], |_| "Inbox".into()).unwrap();
    assert!(hits.iter().any(|h| h.id == id));
    let snippets = crate::search_ui::fetch_snippets(&alice, &filter, std::slice::from_ref(&id)).unwrap();
    assert!(snippets.iter().any(|(key, subject, _)| key == &id && gsearch::has_marked(subject)));
    assert_eq!(alice.set_keyword(std::slice::from_ref(&id), "$pinned", true).unwrap().0, 1);
    assert_eq!(matching(&alice, &tag).iter().find(|m| m["id"] == id).unwrap()["keywords"]["$pinned"], true);
    eprintln!("PASS global mail search, SearchSnippet/get and $pinned round-trip");

    if alice.has(FILES_CAP) {
        let (account, shape, _) = load_files(&alice).expect("Files folders");
        let named = format!("{tag}.txt");
        let mut file = att.clone();
        file["name"] = json!(named);
        let name = named.clone();
        let c = &alice;
        cleanup.extra.push(Box::new(move || {
            let ids: Vec<_> = gsearch::file_nodes(c).unwrap().into_iter().filter(|n| n["name"] == name)
                .map(|n| n["id"].clone()).collect();
            if !ids.is_empty() {
                let reply = c.call(json!([["FileNode/set", {"accountId": account, "destroy": ids}, "cleanup"]])).unwrap();
                assert_eq!(reply[0][1]["destroyed"].as_array().map(Vec::len), Some(ids.len()));
            }
        }));
        let account = alice.account_for(FILES_CAP);
        save_to_files(&alice, &alice, &file, (&account, shape), None).expect("save TNEF attachment to Files");
        assert!(gsearch::filter_files(&gsearch::file_nodes(&alice).unwrap(), &gsearch::parse(&tag)).iter().any(|f| f.title == named));
        eprintln!("PASS Save to Files and Files search");
    } else { eprintln!("SKIP Files: capability absent"); }

    let setup = phish::setup("bob@barbican.test", "forward").unwrap();
    phish::report(&alice, &body, &setup).expect("send report only to Bob and file in Junk");
    let moved = matching(&alice, &tag).into_iter().find(|m| m["id"] == id).unwrap();
    assert!(phish::marked(&moved));
    assert_eq!(moved["mailboxIds"][roles["junk"].as_str()], true);
    let patch = crate::undo::restore_patch(&body, "phish", false);
    assert_eq!(alice.update("Email/set", &alice.account, vec![(id.clone(), patch)]).unwrap().0, 1);
    let restored = matching(&alice, &tag).into_iter().find(|m| m["id"] == id).unwrap();
    assert_eq!(restored["mailboxIds"][inbox], true);
    assert!(!phish::marked(&restored));
    assert!((0..25).any(|_| {
        if matching(&bob, &tag).iter().any(|m| m["subject"].as_str().is_some_and(|s| s.starts_with("Phishing:"))) { return true; }
        std::thread::sleep(std::time::Duration::from_millis(200));
        false
    }), "Bob received the report");
    eprintln!("PASS phishing report delivered to Bob, moved to Junk and restored with Undo");

    let scripts = |c: &Client| {
        let reply = c.call(json!([["SieveScript/get", {"accountId": c.account_for(SIEVE_CAP), "ids": null}, "rules"]])).unwrap();
        reply[0][1]["list"].as_array().expect("read scripts before making a test rule").clone()
    };
    if alice.has(SIEVE_CAP) && scripts(&alice).is_empty() {
        let c = &alice;
        let account = c.account_for(SIEVE_CAP);
        let address = format!("bob+{tag}@barbican.test");
        let mut ids = Vec::new();
        // With no pre-existing scripts, this test may remove the one it creates by its exact id.
        let subject = quick_rules::Subject { senders: vec![address], ..Default::default() };
        let preset = quick_rules::Preset::Block(quick_rules::Folder { id: roles["junk"].clone(),
            path: alice.mailboxes().unwrap().iter().find(|m| m["id"] == roles["junk"]).unwrap()["name"].as_str().unwrap().into(), name: "Junk".into() });
        let rule = quick_rules::preset_rule(&preset, &subject, &tag);
        let done = quick_rules::save(c, &rule);
        for script in scripts(c) {
            if let Some(blob) = script["blobId"].as_str() {
                let rule_text = c.download_from(&account, blob, "rule.sieve", "application/sieve").unwrap_or_default();
                if String::from_utf8_lossy(&rule_text).contains(&tag) {
                    if let Some(id) = script["id"].as_str() { ids.push(id.to_string()); }
                }
            }
        }
        let present = !ids.is_empty();
        cleanup.extra.push(Box::new(move || {
            if ids.is_empty() { return; }
            let current = scripts(c);
            if current.iter().any(|s| s["isActive"] == true && s["id"].as_str().is_some_and(|id| ids.iter().any(|own| own == id))) {
                let reply = c.call(json!([["SieveScript/set", {"accountId": account, "onSuccessDeactivateScript": true}, "off"]])).unwrap();
                assert_eq!(reply[0][0], "SieveScript/set");
            }
            let reply = c.call(json!([["SieveScript/set", {"accountId": account, "destroy": ids}, "cleanup"]])).unwrap();
            assert_eq!(reply[0][1]["destroyed"].as_array().map(Vec::len), Some(ids.len()));
        }));
        assert!(present && done.is_ok(), "Block sender rule saved: {done:?}");
        eprintln!("PASS Block sender saved the test Sieve rule");
    } else { eprintln!("SKIP Sieve write: unavailable or account already has a script"); }
    drop(cleanup);
    assert!(matching(&alice, &tag).is_empty() && matching(&bob, &tag).is_empty());
    eprintln!("PASS tagged mail, Files object and Sieve rule cleaned up");
}
