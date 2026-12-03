//! Explicitly run against the loopback Stalwart test server. No application profile or vault.
use super::*;
use crate::{gsearch, jmap, phish, quick_rules};
use base64::Engine;

const URL: &str = "http://127.0.0.1:18090";

fn connect(user: &str, password_var: &str) -> Client {
    let password = std::env::var(password_var).expect("set the loopback test account's password");
    let mut c = Client::connect(URL, user, &password, "").expect("loopback sign-in");
    // Redirect only the fixture's known localhost aliases to its test listener. After a
    // restart Stalwart may advertise the default HTTPS session URLs until setup settles.
    for key in ["apiUrl", "uploadUrl", "downloadUrl", "eventSourceUrl"] {
        let path = c.session[key].as_str().and_then(|url| {
            url.strip_prefix("http://localhost:18090/").or_else(|| url.strip_prefix("https://localhost/"))
        });
        if let Some(path) = path {
            c.session[key] = json!(format!("{URL}/{path}"));
        }
    }
    c.set_live_session(c.session.clone());
    c
}

fn matching(c: &Client, tag: &str) -> Vec<Value> {
    let ids = c.query_all("Email/query", &c.account, json!({"filter": {"subject": tag}})).expect("query tagged mail");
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
fn live_composer_merged_cid_and_missing() {
    use crate::{compose, ui::composer::Composer};

    // Teardown receives only IDs returned when creating a fixture, or a delivery
    // authenticated against the ID and payload of this test's own submission.
    #[derive(Default)]
    struct Created<'a> {
        mail: Vec<(&'a Client, String)>,
        submission: Option<(&'a Client, String)>,
    }
    impl Created<'_> {
        fn clean(&mut self) -> bool {
            let mut ok = true;
            if let Some((client, id)) = self.submission.take() {
                let account = client.account_for("urn:ietf:params:jmap:submission");
                let r = client.call(json!([["EmailSubmission/set", {"accountId": account, "destroy": [id]}, "cleanup"]]));
                ok &= r.is_ok_and(|r| r[0][1]["destroyed"].as_array().is_some_and(|l| l.contains(&json!(id))));
            }
            for (client, id) in self.mail.drain(..).rev() {
                ok &= client.destroy(&[id]).is_ok();
            }
            ok
        }
    }
    impl Drop for Created<'_> {
        fn drop(&mut self) { if !self.clean() { eprintln!("Could not clean every tracked fixture ID"); } }
    }

    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let account_mail = |client: &Client| client.query_all("Email/query", &client.account, json!({})).unwrap();
    let (alice_before, bob_before) = (account_mail(&alice), account_mail(&bob));
    let mut created = Created::default();
    let tag = format!("v34composer{}", chrono::Utc::now().timestamp_millis());
    let cid = format!("{tag}@barbican.test");
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(3, 2, image::Rgba([60, 100, 155, 255]))
        .write_to(&mut png, image::ImageFormat::Png).unwrap();
    let logo = base64::engine::general_purpose::STANDARD.encode(png.get_ref());
    let mime = format!("From: Bob <bob@barbican.test>\r\nTo: Alice <alice@barbican.test>\r\n\
        Subject: {tag} original\r\nMIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=logo\r\n\r\n\
        --logo\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Hello Alice <img src=\"cid:{cid}\"></p>\r\n\
        --logo\r\nContent-Type: image/png\r\nContent-ID: <{cid}>\r\nContent-Disposition: inline; filename=logo.png\r\n\
        Content-Transfer-Encoding: base64\r\n\r\n{logo}\r\n--logo--\r\n");
    let inbox = bob.role_ids().unwrap().remove("inbox").unwrap();
    let blob = bob.upload(mime.into_bytes(), "message/rfc822").unwrap().0;
    let response = bob.call(json!([["Email/import", {"accountId": bob.account, "emails": {
        "source": {"blobId": blob, "mailboxIds": {inbox: true}}
    }}, "source"]])).unwrap();
    let source = response[0][1]["created"]["source"]["id"].as_str().unwrap();
    created.mail.push((&bob, source.into()));
    let (original, _) = crate::msgload::fetch_for_open(&bob, source, false).unwrap();
    let opened = compose::start(compose::ComposeKind::Reply, Some(&original), "alice@barbican.test", &[]);
    compose::not_answering();
    let (attachments, inline) = compose::take_carried();
    assert!(attachments.is_empty() && inline.len() == 1);
    let inline = inline.into_iter().map(|(cid, mut part)| {
        let metadata = json!({"blobId": part.blob_id, "name": part.name, "type": part.mime});
        part.blob_id = crate::reader::carry_blob(&bob, &alice, &alice.account, &metadata).unwrap();
        (cid, part)
    }).collect();
    compose::put_carried(attachments, inline);
    let mut composer = Composer::new("Reply", source, &opened);
    composer.missing = Some("1".into());
    assert!(composer.insert_body_text(&format!("Reply payload {tag}")));
    composer.body_dirty = true;
    composer.track_quote();
    composer.sync_body();
    let mut outgoing = compose::outgoing(&composer.saved_form());
    outgoing.from = "alice@barbican.test".into();
    let saved = alice.save_draft(&outgoing, None, &[]).unwrap();
    created.mail.push((&alice, saved.clone()));

    let (saved_message, _) = crate::msgload::fetch_for_open(&alice, &saved, false).unwrap();
    assert!(compose::composer_draft(&saved_message));
    let opened = compose::start_draft(&saved_message).0;
    let mut composer = Composer::new("Draft", "", &opened);
    composer.missing = compose::missing_mark(&saved_message);
    assert_eq!(composer.missing.as_deref(), Some("1"));
    let mut outgoing = compose::outgoing(&composer.saved_form());
    let entry = crate::recovery::Entry::from_outgoing("local", "fixture", "Draft", "", 0, &outgoing);
    assert_eq!(entry.to_outgoing().missing_attachments.as_deref(), Some("1"));
    assert_eq!(outgoing.inline.len(), 1);
    assert_eq!(outgoing.inline[0].0, cid);
    assert_eq!(outgoing.replaces_draft.as_deref(), Some(saved.as_str()));
    eprintln!("PASS a cross-account CID reply reopened in Composer and retained the draft-only mark in recovery");

    // Explicitly confirm the missing-attachments warning for this fixture.
    outgoing.missing_attachments = None;
    outgoing.from = "alice@barbican.test".into();
    outgoing.hold_seconds = 3;
    let sub = alice.send_message(&outgoing).unwrap().expect("fixture needs delayed send capability");
    created.submission = Some((&alice, sub.clone()));
    let account = alice.account_for("urn:ietf:params:jmap:submission");
    let response = alice.call(json!([["EmailSubmission/get", {"accountId": account,
        "ids": [sub], "properties": ["emailId"]}, "submission"]])).unwrap();
    let sent_id = response[0][1]["list"][0]["emailId"].as_str().unwrap();
    created.mail.push((&alice, sent_id.into()));
    let sent = alice.email_full(sent_id, false).unwrap();
    let message_id = sent["messageId"].as_array().filter(|ids| !ids.is_empty()).expect("outgoing Message-ID");
    let mut delivered = None;
    for _ in 0..90 {
        let candidates = bob.query_all("Email/query", &bob.account, json!({"filter": {"subject": tag}})).unwrap();
        for id in candidates.iter().filter_map(Value::as_str) {
            let m = bob.email_full(id, false).unwrap();
            if m["messageId"].as_array() == Some(message_id) && m["subject"] == outgoing.subject
                && crate::body_text(&m).1.contains(&format!("Reply payload {tag}")) {
                assert!(!bob_before.contains(&json!(id)));
                created.mail.push((&bob, id.into()));
                delivered = Some(m);
                break;
            }
        }
        if delivered.is_some() { break; }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    let delivered = delivered.expect("Bob received the message from this exact submission");
    assert!(compose::missing_mark(&delivered).is_none());
    let part = delivered["attachments"].as_array().unwrap().iter().find(|p| p["cid"] == cid).unwrap();
    assert_eq!(part["type"], "image/png");
    let bytes = bob.download(part["blobId"].as_str().unwrap(), "logo.png", "image/png").unwrap();
    assert_eq!(&bytes, png.get_ref());
    eprintln!("PASS Bob received the original CID and PNG bytes without the private draft header");
    let tracked = created.mail.clone();
    assert!(created.clean());
    let (alice_after, bob_after) = (account_mail(&alice), account_mail(&bob));
    assert!(tracked.iter().all(|(client, id)| {
        let after = if client.username == alice.username { &alice_after } else { &bob_after };
        !after.contains(&json!(id))
    }));
    assert!(alice_before.iter().all(|id| alice_after.contains(id)));
    assert!(bob_before.iter().all(|id| bob_after.contains(id)));
    eprintln!("PASS teardown retained all {} Alice and {} Bob pre-existing messages", alice_before.len(), bob_before.len());
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_composer_recheck() {
    use crate::{compose, ui::composer::Composer};
    use crate::jmap::Outgoing;
    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let tag = format!("v33composer{}", chrono::Utc::now().timestamp_millis());
    let mut cleanup = Cleanup { alice: &alice, bob: &bob, tag: &tag, extra: vec![] };
    let mut outgoing = Outgoing {
        from: "alice@barbican.test".into(), to: "bob@barbican.test".into(),
        subject: format!("{tag} rejected"), text: tag.clone(), ..Default::default()
    };
    let draft = alice.save_draft(&outgoing, None, &[]).unwrap();
    let drafts = alice.role_ids().unwrap().remove("drafts").unwrap();
    let draft_ids = || alice.query_all("Email/query", &alice.account, json!({"filter": {"inMailbox": drafts}})).unwrap();
    let before = draft_ids();
    outgoing.replaces_draft = Some(draft.clone());
    outgoing.send_at = Some((chrono::Utc::now() + chrono::Duration::days(8)).timestamp_millis());
    assert!(alice.max_delayed_send() > 8 * 86400, "fixture must let the attempt reach SMTP");
    let error = alice.send_message(&outgoing).unwrap_err();
    assert!(error.contains("later than the server allows"), "{error}");
    assert_eq!(alice.max_delayed_send(), 7 * 86400, "the rejection came from SMTP");
    let after = draft_ids();
    assert_eq!(before.len(), after.len(), "failed sends must not add a draft");
    assert_eq!(matching(&alice, &tag).iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(), [&draft]);
    eprintln!("PASS eight-day rejection left {} drafts and kept the original", after.len());

    // Send the exact subject, using the unique test tag in the body for cleanup.
    let body_tag = format!("{tag}subject");
    for account in [&alice, &bob] {
        let tagged = body_tag.clone();
        cleanup.extra.push(Box::new(move || {
            let ids = account.query_all("Email/query", &account.account, json!({"filter": {"body": tagged}})).unwrap()
                .into_iter().filter_map(|id| {
                    let id = id.as_str()?;
                    let mail = account.email_full(id, false).ok()?;
                    (mail["subject"] == "[Internal] x" && crate::body_text(&mail).1.trim() == tagged)
                        .then(|| id.to_string())
                }).collect::<Vec<_>>();
            if !ids.is_empty() { assert_eq!(account.destroy(&ids).unwrap(), ids.len()); }
        }));
    }
    alice.send_message(&Outgoing {
        subject: "[Internal] x".into(), text: body_tag.clone(), send_at: None, replaces_draft: None,
        ..outgoing.clone()
    }).unwrap();
    let receive = |client: &Client, filter: Value| {
        for _ in 0..80 {
            let ids = client.query_all("Email/query", &client.account, json!({"filter": filter})).unwrap();
            if let Some(id) = ids.first().and_then(Value::as_str) { return client.email_full(id, false).unwrap(); }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        panic!("loopback delivery did not arrive");
    };
    let received = receive(&bob, json!({"body": body_tag}));
    assert_eq!(received["subject"], "[Internal] x");
    assert!(crate::classification::Label::from_draft(&received).is_none());
    eprintln!("PASS unlabeled delivery kept [Internal] x exactly");

    // Outlook-style raw MIME with a generic content type and an unhelpful extension.
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(3, 2, image::Rgba([51, 110, 166, 255]))
        .write_to(&mut png, image::ImageFormat::Png).unwrap();
    let png = png.into_inner();
    let logo = base64::engine::general_purpose::STANDARD.encode(&png);
    let cid = format!("{tag}@barbican.test");
    let bg = format!("background-{cid}");
    let raw = format!("From: Bob <bob@barbican.test>\r\nTo: Alice <alice@barbican.test>\r\n\
        Subject: {tag} Outlook\r\nMIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=fixture\r\n\r\n\
        --fixture\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
        <table background=\"cid:{bg}\"><tr><td style=\"background-image:url(cid:{bg})\">See [Inline image 2] in my last mail.\r\n\
        <img src=\"cid:{cid}\"></td></tr></table>\r\n\
        --fixture\r\nContent-Type: application/octet-stream\r\nContent-ID: <{cid}>\r\n\
        Content-Disposition: inline; filename=logo.bin\r\nContent-Transfer-Encoding: base64\r\n\r\n{logo}\r\n\
        --fixture\r\nContent-Type: application/octet-stream\r\nContent-ID: <{bg}>\r\n\
        Content-Disposition: inline; filename=background.bin\r\nContent-Transfer-Encoding: base64\r\n\r\n{logo}\r\n--fixture--\r\n");
    let inbox = alice.role_ids().unwrap().remove("inbox").unwrap();
    let blob = alice.upload(raw.into_bytes(), "message/rfc822").unwrap().0;
    let response = alice.call(json!([["Email/import", {"accountId": alice.account, "emails": {
        "outlook": {"blobId": blob, "mailboxIds": {inbox: true}, "keywords": {}}
    }}, "fixture"]])).unwrap();
    let msg_id = response[0][1]["created"]["outlook"]["id"].as_str().unwrap();
    let (original, _) = crate::msgload::fetch_for_open(&alice, msg_id, false).unwrap();
    assert_eq!(original["__cidImageMime"][&cid], "image/png");
    let opened = compose::start(compose::ComposeKind::Reply, Some(&original), "alice@barbican.test", &[]);
    let mut compose_box = Composer::new("Reply", msg_id, &opened);
    assert!(compose_box.insert_body_text("I can still read [Inline image 2]."));
    compose_box.body_dirty = true;
    compose_box.track_quote();
    compose_box.sync_body();
    let mut reply = compose::outgoing(&compose_box.form());
    reply.from = "alice@barbican.test".into();
    reply.subject = format!("{tag} reply");
    assert_eq!(reply.inline.len(), 2, "the background and img are both CID parts");
    let saved = alice.save_draft(&reply, None, &[]).unwrap();
    let (message, _) = crate::msgload::fetch_for_open(&alice, &saved, false).unwrap();
    assert_eq!(message["__cidImageMime"][&cid], "image/png");
    assert!(compose::composer_draft(&message), "own quoted draft should reopen in composer");
    let (opened, _) = compose::start_draft(&message);
    let mut compose_box = Composer::new("Draft", "", &opened);
    assert!(compose_box.insert_body_text("Reopened. "));
    compose_box.body_dirty = true;
    compose_box.track_quote();
    compose_box.sync_body();
    let mut edited = compose::outgoing(&compose_box.form());
    edited.from = "alice@barbican.test".into();
    alice.send_message(&edited).unwrap();
    let received = receive(&bob, json!({"subject": format!("{tag} reply")}));
    let (html, text) = crate::body_text(&received);
    assert!(html.contains("I can still read [Inline image 2].") && html.contains("See [Inline image 2] in my last mail."));
    assert!(text.contains("[Inline image 2]"));
    assert!(html.contains(&format!("background=\"cid:{bg}\"")) && html.contains(&format!("url(cid:{bg})")));
    for id in [cid, bg] {
        let att = received["attachments"].as_array().unwrap().iter().find(|a| a["cid"] == id).unwrap();
        assert_eq!(att["type"], "application/octet-stream");
        assert_eq!(bob.download(att["blobId"].as_str().unwrap(), "logo.bin", "application/octet-stream").unwrap(), png);
    }
    eprintln!("PASS reopened own reply with octet-stream img and background and delivered both Content-IDs byte-for-byte");
    drop(cleanup);
    assert!(matching(&alice, &tag).is_empty() && matching(&bob, &tag).is_empty());
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_composer_parity() {
    use crate::{classification::Label, compose, tplflow, ui::composer::Composer};
    use crate::jmap::{Attachment, Outgoing};
    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let tag = format!("v32composer{}", chrono::Utc::now().timestamp_millis());
    let mut cleanup = Cleanup { alice: &alice, bob: &bob, tag: &tag, extra: vec![] };
    let raster = image::RgbaImage::from_pixel(3, 2, image::Rgba([51, 110, 166, 255]));
    let mut png = std::io::Cursor::new(Vec::new());
    raster.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let png = png.into_inner();
    let (blob, size) = alice.upload(png.clone(), "image/png").unwrap();
    let cid = format!("{tag}@barbican.test");
    let outgoing = Outgoing {
        from: "alice@barbican.test".into(), to: "bob@barbican.test".into(), subject: format!("{tag} inline"),
        text: "First\nLast".into(),
        html: Some(format!("<p>First</p><img src=\"cid:{cid}\"><p>Last</p>")),
        inline: vec![(cid.clone(), Attachment { blob_id: blob, name: "probe.png".into(), mime: "image/png".into(), size })],
        priority: 1, classification: Some(Label::Confidential), ..Default::default()
    };
    // Import a Bulwark-compatible draft as MIME so its HTML and SIO-Label do not come from mdmail.
    let rich_cid = format!("rich-{cid}");
    let rich_html = format!("<div><strong>Formatted</strong> <a href=\"https://example.test\">link</a><ul><li>List item</li></ul><img src=\"cid:{rich_cid}\" alt=\"Signature logo\"></div>");
    let logo = base64::engine::general_purpose::STANDARD.encode(&png);
    let mime = format!("From: Alice <alice@barbican.test>\r\nTo: Bob <bob@barbican.test>\r\n\
        Subject: [Confidential] {tag} rich draft\r\nSIO-Label: marking=\"CONFIDENTIAL\"; fgcolor=#000000; bgcolor=#d97706\r\n\
        MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=fixture\r\n\r\n\
        --fixture\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{rich_html}\r\n\
        --fixture\r\nContent-Type: image/png\r\nContent-ID: <{rich_cid}>\r\nContent-Disposition: inline; filename=logo.png\r\n\
        Content-Transfer-Encoding: base64\r\n\r\n{logo}\r\n--fixture--\r\n");
    let roles = alice.role_ids().unwrap();
    let mailbox = &roles["drafts"];
    let blob = alice.upload(mime.into_bytes(), "message/rfc822").unwrap().0;
    let response = alice.call(json!([["Email/import", {"accountId": alice.account, "emails": {
        "rich": {"blobId": blob, "mailboxIds": {mailbox: true}, "keywords": {"$draft": true}}
    }}, "fixture"]])).unwrap();
    let rich = response[0][1]["created"]["rich"]["id"].as_str().unwrap();
    let (message, _) = crate::msgload::fetch_for_open(&alice, rich, false).unwrap();
    assert!(!compose::composer_draft(&message), "rich drafts stay in the reader");
    assert_eq!(Label::from_draft(&message), Some(Label::Confidential));
    let after = alice.email_full(rich, false).unwrap();
    let html_body = after["htmlBody"][0]["partId"].as_str().unwrap();
    assert!(after["bodyValues"][html_body]["value"].as_str().unwrap().contains(&rich_html));
    eprintln!("PASS imported Bulwark-format CID draft stays on the reader path and keeps the server HTML and label.");

    let draft = alice.save_draft(&outgoing, None, &[]).expect("store test draft");
    let message = alice.email_full(&draft, false).unwrap();
    assert!(compose::composer_draft(&message));
    assert_eq!(compose::draft_priority(&message), 1);
    assert_eq!(Label::from_draft(&message), Some(Label::Confidential));
    let (opening, previews) = compose::start_draft(&message);
    assert_eq!(previews[0].0, cid);
    let mut composer = Composer::new("Draft", "", &opening);
    composer.priority = compose::draft_priority(&message);
    composer.classification = Label::from_draft(&message);
    composer.body.set_caret(0);
    assert!(composer.body.insert("Edited\n"));
    composer.body_dirty = true;
    composer.sync_body();
    let mut edited = compose::outgoing(&composer.form());
    edited.from = "alice@barbican.test".into();
    assert!(edited.html.as_deref().unwrap().contains(&cid));
    assert_eq!(alice.download(&edited.inline[0].1.blob_id, "probe.png", "image/png").unwrap(), png);
    // Recover after hard termination of a child using the editor and the production recovery store.
    let temp = std::env::temp_dir().join(format!("mdmail-{tag}"));
    std::fs::create_dir(&temp).unwrap();
    cleanup.extra.push(Box::new(move || {
        let _ = std::fs::remove_file(temp.join("message.json"));
        let _ = std::fs::remove_file(temp.join("drafts.json"));
        let _ = std::fs::remove_dir(temp);
    }));
    let temp = std::env::temp_dir().join(format!("mdmail-{tag}"));
    std::fs::write(temp.join("message.json"), message.to_string()).unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "reader::live_tests::recovery_crash_child"])
        .env("MDMAIL_INLINE_RECOVERY_CHILD", &temp)
        .stdout(std::process::Stdio::null()).spawn().unwrap();
    let journal = temp.join("drafts.json");
    for _ in 0..100 {
        if journal.exists() || child.try_wait().unwrap().is_some() { break; }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let _ = child.kill();
    assert!(!child.wait().unwrap().success());
    let restored = crate::recovery::read_at(&journal).pop().unwrap().to_outgoing();
    assert_eq!(restored.replaces_draft.as_deref(), Some(draft.as_str()));
    assert!(restored.text.contains("Restored edit"));
    let restored_id = alice.save_draft(&restored, restored.replaces_draft.as_deref(), &[]).unwrap();
    let recovered = alice.email_full(&restored_id, false).unwrap();
    let part = recovered["attachments"].as_array().unwrap().iter()
        .find(|a| a["cid"].as_str().is_some_and(|c| c.trim_matches(['<', '>']) == cid)).unwrap();
    assert_eq!(alice.download(part["blobId"].as_str().unwrap(), "probe.png", "image/png").unwrap(), png);
    let mut invalid = restored.clone();
    invalid.inline[0].0 = "new-missing-image@barbican.test".into();
    invalid.inline[0].1.blob_id = "invalid-blob-id".into();
    invalid.html = invalid.html.map(|html| html.replace(&cid, &invalid.inline[0].0));
    invalid.replaces_draft = Some(restored_id.clone());
    assert!(alice.save_draft(&invalid, Some(&restored_id), &[]).is_err());
    assert!(matching(&alice, &tag).iter().any(|m| m["id"] == restored_id));
    edited.replaces_draft = Some(restored_id);
    edited.hold_seconds = 5;
    eprintln!("PASS terminated editor child, restored CID draft with identical image bytes; failed replacement left it intact.");
    alice.send_message(&edited).expect("send the tagged test message");
    let mut received = None;
    for _ in 0..40 {
        if let Some(id) = matching(&bob, &tag).first().and_then(|m| m["id"].as_str()).map(String::from) {
            received = Some(bob.email_full(&id, false).unwrap());
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let received = received.expect("bob's test mail");
    assert_eq!(received["subject"], format!("[Confidential] {tag} inline"));
    assert_eq!(compose::draft_priority(&received), 1);
    assert_eq!(Label::from_draft(&received), Some(Label::Confidential));
    let headers = received["headers"].as_array().unwrap();
    assert_eq!(crate::reader::header(headers, "SIO-Label").as_deref(), Some("marking=\"CONFIDENTIAL\"; fgcolor=#000000; bgcolor=#d97706"));
    assert_eq!(crate::reader::header(headers, "Sensitivity").as_deref(), Some("Company-Confidential"));
    let part = received["attachments"].as_array().unwrap().iter()
        .find(|a| a["cid"].as_str().is_some_and(|c| c.trim_matches(['<', '>']) == cid)).expect("received CID");
    assert_eq!(bob.download(part["blobId"].as_str().unwrap(), "probe.png", "image/png").unwrap(), png);
    assert!(crate::body_text(&received).0.contains("Edited"));

    let send_at = chrono::Local::now() + chrono::Duration::minutes(32);
    let (date, time) = (send_at.format("%Y-%m-%d").to_string(), send_at.format("%H:%M").to_string());
    let chosen = crate::schedule::chosen(None, &date, &time, alice.max_delayed_send(), chrono::Local::now())
        .expect("validate a custom schedule time");
    let held = Outgoing {
        from: "alice@barbican.test".into(), to: "bob@barbican.test".into(),
        subject: format!("{tag} held"), text: "Scheduled".into(), send_at: Some(chosen.timestamp_millis()),
        ..Default::default()
    };
    let submission = alice.send_message(&held).expect("hold the tagged test message").expect("submission id");
    let cancelled = alice.cancel_submission(&submission).expect("cancel the tagged submission");
    assert!(cancelled.is_some());

    let roles = alice.role_ids().unwrap();
    let inbox = roles["inbox"].clone();
    let mut fields = crate::templates::Fields { name: tag.clone(), subject: "Hello {{name}}".into(), body: "Hi {{name}}".into(), ..Default::default() };
    tplflow::save_fields(&alice, &fields, false).expect("save template");
    let template = crate::templates::list(&alice).unwrap().into_iter().find(|t| t["name"] == tag).expect("read template");
    let key = format!("metadata/org.bulwarkmail.template.{}", template["id"].as_str().unwrap());
    let account = &alice;
    cleanup.extra.push(Box::new(move || {
        let (_, failed) = account.update("Mailbox/set", &account.account, vec![(inbox.clone(), json!({key.clone(): null}))]).unwrap();
        assert!(failed.is_empty(), "cleanup test template");
    }));
    let (names, mut values) = tplflow::fill_values(&template, "Alice");
    assert_eq!(names, ["name"]);
    values.insert("name".into(), "Bob".into());
    fields.body = tplflow::render(&template, &values, true).body;
    assert_eq!(fields.body, "Hi Bob");
    let _ = crate::contacts_x::load_directory(&alice).expect("directory lookup");
    drop(cleanup);
    assert!(matching(&alice, &tag).is_empty() && matching(&bob, &tag).is_empty());
    assert!(crate::templates::list(&alice).unwrap().iter().all(|t| t["name"] != tag));
}

#[test]
#[ignore = "launched and terminated by live_composer_parity"]
fn recovery_crash_child() {
    let Some(dir) = std::env::var_os("MDMAIL_INLINE_RECOVERY_CHILD").map(std::path::PathBuf::from) else { return };
    let message: Value = serde_json::from_slice(&std::fs::read(dir.join("message.json")).unwrap()).unwrap();
    assert!(crate::compose::composer_draft(&message));
    let (opening, _) = crate::compose::start_draft(&message);
    let mut editor = crate::ui::composer::Composer::new("Draft", "", &opening);
    editor.body.set_caret(0);
    assert!(editor.insert_body_text("Restored edit\n"));
    editor.body_dirty = true;
    editor.sync_body();
    let mut outgoing = crate::compose::outgoing(&editor.form());
    outgoing.from = "alice@barbican.test".into();
    let entry = crate::recovery::Entry::from_outgoing("crash", "alice@barbican.test", "Draft", "", 0, &outgoing);
    crate::recovery::put_at(&dir.join("drafts.json"), entry);
    std::thread::sleep(std::time::Duration::from_secs(15));
}

#[test]
#[ignore = "waits past the delivery time on the loopback fixture"]
fn live_composer_cancelled_schedule() {
    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let tag = format!("v32cancel{}", chrono::Utc::now().timestamp_millis());
    let cleanup = Cleanup { alice: &alice, bob: &bob, tag: &tag, extra: vec![] };
    let send_at = chrono::Utc::now() + chrono::Duration::minutes(3);
    let mut message = jmap::Outgoing {
        from: "alice@barbican.test".into(), to: "bob@barbican.test".into(),
        subject: format!("{tag} cancel"), text: "Loopback cancelled schedule test".into(),
        send_at: Some(send_at.timestamp_millis()), ..Default::default()
    };
    let id = alice.send_message(&message).unwrap().unwrap();
    assert!(alice.cancel_submission(&id).unwrap().is_some());
    eprintln!("Cancelled the tagged submission. Waiting past its release.");
    let limit = i64::try_from(alice.max_delayed_send()).unwrap();
    assert!(limit > 60);
    let now = chrono::Utc::now();
    message.send_at = Some((now + chrono::Duration::seconds(limit + 60)).timestamp_millis());
    assert!(alice.send_message(&message).unwrap_err().contains("later than the server allows"));
    message.send_at = Some((now + chrono::Duration::seconds(limit - 60)).timestamp_millis());
    let limit_id = match alice.send_message(&message) {
        Ok(id) => id.unwrap(),
        Err(error) => {
            assert!(error.contains("later than the server allows"), "{error}");
            let effective = i64::try_from(alice.max_delayed_send()).unwrap();
            assert!(effective < limit, "the SMTP limit must come from the server's response");
            eprintln!("Advertised limit: {limit}s, enforced by Stalwart: {effective}s.");
            let now = chrono::Utc::now();
            message.send_at = Some((now + chrono::Duration::seconds(effective + 60)).timestamp_millis());
            assert!(alice.send_message(&message).unwrap_err().contains("later than the server allows"));
            message.send_at = Some((now + chrono::Duration::seconds(effective - 60)).timestamp_millis());
            alice.send_message(&message).unwrap().unwrap()
        }
    };
    assert!(alice.cancel_submission(&limit_id).unwrap().is_some());
    eprintln!("Schedule boundary passed. No tagged messages will be left pending.");
    while chrono::Utc::now() < send_at + chrono::Duration::seconds(12) {
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    assert!(matching(&bob, &tag).is_empty(), "the cancelled mail was delivered");
    drop(cleanup);
    assert!(matching(&alice, &tag).is_empty());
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
    let fwd_draft = alice.save_draft(&fwd, None, &[]).expect("save the forward as a draft");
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
    let draft = alice.save_draft(&outgoing, None, &[]).expect("save forwarded attachment without sending");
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
