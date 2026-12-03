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
    let load = mail::start_list(filter);
    let before = read(&[root.clone(), second.clone(), reply.clone(), sent_id.clone(), different.clone()]);
    for action in ["star".to_string(), format!("move:{sent}"), "delete".into()] {
        mail::list_landed_local(load.generation, jmap::ListPage { total, emails: rows.clone(), threads: sizes.clone(), ..Default::default() });
        let ids = mail::action_ids(std::slice::from_ref(&reply));
        assert_eq!(ids.iter().cloned().collect::<std::collections::BTreeSet<_>>(), [root.clone(), second.clone(), reply.clone()].into_iter().collect());
        let planned = actions::run_resolved(&ids, &action, inbox, "", &ids);
        mail::apply_remote(&alice, &planned.plan).unwrap();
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
        let patches: Vec<_> = u.rows.iter().map(|(_, m)| (m["id"].as_str().unwrap().to_string(), undo::restore_patch(m, &u.action, u.read_after))).collect();
        assert_eq!(patches.len(), 3);
        assert_eq!(alice.update("Email/set", &alice.account, patches).unwrap().0, 3);
        let restored = read(&before.iter().map(|m| m["id"].as_str().unwrap().to_string()).collect::<Vec<_>>());
        assert_eq!(restored, before);
        eprintln!("PASS {action} touched only Inbox members of the conversation; Undo restored each original state");
    }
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
