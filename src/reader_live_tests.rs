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

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_shared_mailbox() {
    // This fixture advertises localhost in its Session. Keep the same origin through refresh.
    let connect_local = |user, env| Client::connect("http://localhost:18090", user,
        &std::env::var(env).expect("set the loopback test account's password"), "").expect("loopback sign-in");
    let alice = connect_local("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect_local("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let tag = format!("v32push{}", chrono::Utc::now().timestamp_millis());
    let folder = bob.create_mailbox(&tag, None).expect("create temporary mailbox as Bob");
    let mut cleanup = Cleanup { alice: &alice, bob: &bob, tag: &tag, extra: vec![] };
    let find_notices = || crate::notices::list_shares(&alice).unwrap_or_default().into_iter()
        .filter(|n| n["objectId"] == folder.as_str() && n["objectAccountId"] == bob.account.as_str())
        .filter_map(|n| n["id"].as_str().map(str::to_owned)).collect::<Vec<_>>();
    cleanup.extra.push(Box::new(|| {
        let ids: Vec<_> = matching(&bob, &tag).iter()
            .filter_map(|m| m["id"].as_str().map(str::to_owned)).collect();
        if !ids.is_empty() { let _ = bob.destroy(&ids); }
        let _ = bob.delete_mailbox(&folder);
        for calls in crate::notices::destroy_calls("ShareNotification", &alice.account, &find_notices(), alice.max_set()) {
            let _ = alice.request(calls);
        }
    }));

    let mime = format!("From: bob@barbican.test\r\nTo: alice@barbican.test\r\nSubject: {tag}\r\n\r\nShared mailbox test.\r\n");
    let blob = bob.upload(mime.into_bytes(), "message/rfc822").expect("upload fixture without sending").0;
    let import = bob.call(json!([["Email/import", {"accountId": bob.account, "emails": {
        "probe": {"blobId": blob, "mailboxIds": {&folder: true}, "keywords": {}}
    }}, "fixture"]])).expect("import fixture");
    let id = import[0][1]["created"]["probe"]["id"].as_str().expect("fixture id");
    let share_path = format!("shareWith/{}", alice.account);
    let grant = |rights| {
        let result = bob.request(json!([["Mailbox/set", {"accountId": bob.account, "update": {
            &folder: {&share_path: rights}
        }}, "share"]])).expect("set sharing on the temporary mailbox");
        assert!(result[0][1]["updated"].get(&folder).is_some(), "ACL update: {:?}", result[0][1]["notUpdated"]);
    };
    grant(json!({"mayReadItems": true, "maySetSeen": true, "maySetKeywords": true}));
    let shared = crate::shared_mail::fetch(&alice, true).expect("rediscover shares through Alice");
    assert!(shared.iter().any(|a| a.id == bob.account && a.boxes.iter().any(|b| b["id"] == folder.as_str())));
    let user = "alice@barbican.test";
    let row_folder = crate::unified::row_id(user, Some(&bob.account), &folder);
    let (page, _) = crate::mail::fetch_list(&alice, crate::mail::folder_filter(&row_folder, None), 25, &[], None).unwrap();
    let row = crate::unified::row_id(user, Some(&bob.account), id);
    assert_eq!(page.emails[0]["id"], row);
    let scoped = alice.scoped(&bob.account);
    let (message, _) = crate::msgload::fetch_for_open(&scoped, &row, false).unwrap();
    assert_eq!(message["subject"], tag);
    let plan = crate::mail::ApplyPlan {
        action: "star".into(), ids: vec![id.into()], shared: Some(bob.account.clone()), permanent: false,
        removed: false, archive_mode: String::new(), received: vec![], close_reader: false, open_next: None,
    };
    crate::mail::apply_remote(&alice, &plan).expect("star using Alice's shared permissions");
    assert_eq!(bob.email_body(id).unwrap()["keywords"]["$flagged"], true);
    assert!(matching(&alice, &tag).is_empty());
    eprintln!("PASS shared folder discovery, list, reader and star route through the grantor's account");
    let shares: Vec<_> = crate::notices::list_shares(&alice).unwrap().into_iter()
        .filter(|n| n["objectId"] == folder.as_str() && n["objectAccountId"] == bob.account.as_str()).collect();
    assert_eq!(shares.len(), 1);
    crate::notices::retain_server_notices(&alice, user, &shares, &[], |_| Some(tag.clone()));
    let entry = crate::notices::center(|c| c.entries.iter().find(|e| e.title.contains(&tag)).cloned(), false)
        .expect("new share is in the centre");
    crate::notices::center(|c| c.mark_read(&entry.id), true);
    crate::notices::retain_server_notices(&alice, user, &shares, &[], |_| Some(tag.clone()));
    assert!(crate::notices::center(|c| c.entries.iter().find(|e| e.id == entry.id).is_some_and(|e| e.read), false));
    let active = std::sync::Arc::new(connect_local(user, "MDMAIL_TEST_ALICE_PASSWORD"));
    crate::livesync::set_current(Some(active));
    crate::notices::dismiss_server_notice(&entry.id).expect("dismiss the test share on the server");
    crate::livesync::set_current(None);
    crate::notices::center(|c| c.remove(&entry.id), true);
    assert!(find_notices().is_empty());
    eprintln!("PASS live share notice is retained, marked read and acknowledged on dismissal");
    grant(Value::Null);
    let after = crate::shared_mail::fetch(&alice, true).expect("rediscover after revoke");
    assert!(!after.iter().any(|a| a.id == bob.account && a.boxes.iter().any(|b| b["id"] == folder.as_str())));
    drop(cleanup);
    assert!(matching(&bob, &tag).is_empty());
    assert!(!bob.mailboxes().unwrap().iter().any(|b| b["id"] == folder.as_str()));
    assert!(find_notices().is_empty());
    eprintln!("PASS removed the grant, fixture message, folder and its notices");
}

#[test]
#[ignore = "requires the loopback Stalwart alice/bob test accounts"]
fn live_event_notice() {
    fn client(login: &str, env: &str) -> Client {
        Client::connect("http://localhost:18090", login, &std::env::var(env).expect("set test password"), "").unwrap()
    }
    let user = "alice@barbican.test";
    let alice = client(user, "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = client("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let acc = alice.account_for(crate::calendar::CAL);
    let tag = format!("v32push{}", chrono::Utc::now().timestamp_millis());
    let create = alice.call(json!([["Calendar/set", {"accountId": acc, "create": {"x": {"name": tag}}}, "0"]])).unwrap();
    let calendar = create[0][1]["created"]["x"]["id"].as_str().expect("created test calendar").to_owned();
    let mut cleanup = Cleanup { alice: &alice, bob: &bob, tag: &tag, extra: vec![] };
    cleanup.extra.push(Box::new(|| {
        let _ = alice.call(json!([["Calendar/set", {"accountId": acc, "destroy": [&calendar]}, "0"]]));
        let shares: Vec<_> = crate::notices::list_shares(&bob).unwrap_or_default().into_iter()
            .filter(|n| n["objectType"] == "Calendar" && n["objectId"] == calendar && n["objectAccountId"] == acc)
            .filter_map(|n| n["id"].as_str().map(str::to_owned)).collect();
        for calls in crate::notices::destroy_calls("ShareNotification", &bob.account, &shares, bob.max_set()) { let _ = bob.request(calls); }
    }));
    let grant = alice.call(json!([["Calendar/set", {"accountId": acc, "update": {
        &calendar: {"shareWith": {&bob.account: {"mayReadItems": true, "mayWriteAll": true}}}
    }}, "0"]])).unwrap();
    assert!(grant[0][1]["updated"].get(&calendar).is_some(), "share temporary calendar: {:?}", grant[0][1]["notUpdated"]);
    let create = bob.call(json!([["CalendarEvent/set", {"accountId": acc, "sendSchedulingMessages": false,
        "create": {"x": {"@type": "Event", "title": tag, "start": "2027-01-10T10:00:00",
        "timeZone": "Etc/UTC", "duration": "PT1H", "calendarIds": {&calendar: true}}}}, "0"]])).unwrap();
    let event = create[0][1]["created"]["x"]["id"].as_str()
        .unwrap_or_else(|| panic!("create shared event: {:?}", create[0][1]["notCreated"])).to_owned();
    let (a, b, account, cleanup_event) = (&alice, &bob, &acc, event.clone());
    cleanup.extra.push(Box::new(move || {
        let _ = b.call(json!([["CalendarEvent/set", {"accountId": account, "sendSchedulingMessages": false, "destroy": [&cleanup_event]}, "0"]]));
        let ids: Vec<_> = crate::notices::list_events(a).unwrap_or_default().into_iter()
            .filter(|n| n["calendarEventId"] == cleanup_event).filter_map(|n| n["id"].as_str().map(str::to_owned)).collect();
        for calls in crate::notices::destroy_calls("CalendarEventNotification", account, &ids, a.max_set()) { let _ = a.request(calls); }
    }));
    let notes: Vec<_> = crate::notices::list_events(&alice).unwrap().into_iter()
        .filter(|n| n["calendarEventId"] == event && n["isDraft"] != true).collect();
    assert!(!notes.is_empty(), "Bob's write on the shared calendar produces a notice for Alice");
    crate::notices::retain_server_notices(&alice, user, &[], &notes, |_| None);
    let entry = crate::notices::center(|c| c.entries.iter().find(|e| e.title.contains(&tag)).cloned(), false).unwrap();
    assert_eq!(entry.kind, crate::notices::Kind::Calendar);
    assert!(!entry.read);
    crate::notices::center(|c| c.mark_read(&entry.id), true);
    crate::livesync::set_current(Some(std::sync::Arc::new(client(user, "MDMAIL_TEST_ALICE_PASSWORD"))));
    crate::notices::dismiss_server_notice(&entry.id).expect("acknowledge only the created test notice");
    crate::livesync::set_current(None);
    crate::notices::center(|c| c.remove(&entry.id), true);
    assert!(!crate::notices::list_events(&alice).unwrap().iter().any(|n| n["calendarEventId"] == event));
    drop(cleanup);
    assert!(!crate::calendar::fetch_all(&alice).unwrap().cals.iter().any(|x| x["name"] == tag));
    assert!(!crate::notices::list_shares(&bob).unwrap().iter().any(|n| n["objectType"] == "Calendar" && n["objectId"] == calendar && n["objectAccountId"] == acc));
    eprintln!("PASS retained, read and dismissed a live event notice generated without sending mail, then restored both accounts");
}

#[test]
#[ignore = "requires the loopback Stalwart Alice test account"]
fn live_pim_push() {
    fn alice() -> Client {
        Client::connect("http://localhost:18090", "alice@barbican.test",
            &std::env::var("MDMAIL_TEST_ALICE_PASSWORD").expect("set Alice's test password"), "").expect("loopback sign-in")
    }
    let c = alice();
    let tag = format!("v32push{}", chrono::Utc::now().timestamp_millis());
    let (tx, rx) = std::sync::mpsc::channel();
    let watcher = alice();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop = cancel.clone();
    std::thread::spawn(move || {
        let result = watcher.watch(&["AddressBook", "FileNode", "Identity", "Calendar", "CalendarEvent"], &mut |event| {
            if stop.load(std::sync::atomic::Ordering::Relaxed) { return false; }
            tx.send(Ok(event)).is_ok()
        });
        if let Err(error) = result { let _ = tx.send(Err(error)); }
    });
    let mut cleanup = Cleanup { alice: &c, bob: &c, tag: &tag, extra: vec![] };
    cleanup.extra.push(Box::new(move || cancel.store(true, std::sync::atomic::Ordering::Relaxed)));
    assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(10)).expect("open push").expect("push response"), jmap::PushEvent::Open);
    let book_acc = c.account_for("urn:ietf:params:jmap:contacts");
    let file_acc = c.account_for("urn:ietf:params:jmap:filenode");
    let cal_acc = c.account_for(crate::calendar::CAL);
    let id_acc = crate::identities::account(&c);
    let create = |ty: &str, acc: &str, v: Value| {
        let res = c.call(json!([[format!("{ty}/set"), {"accountId": acc, "create": {"probe": v}}, "0"]])).unwrap();
        res[0][1]["created"]["probe"]["id"].as_str()
            .unwrap_or_else(|| panic!("{ty} fixture refused: {:?}", res[0][1]["notCreated"])).to_owned()
    };
    let destroy = |ty: &'static str, acc: String, id: String| {
        let client = &c;
        Box::new(move || {
            let _ = client.call(json!([[format!("{ty}/set"), {"accountId": acc, "destroy": [id]}, "0"]]));
        })
    };
    let book = create("AddressBook", &book_acc, json!({"name": tag}));
    cleanup.extra.push(destroy("AddressBook", book_acc, book.clone()));
    let file = crate::files::create_in(&c, true, &file_acc, None, &tag, None).expect("create test Files folder");
    cleanup.extra.push(destroy("FileNode", file_acc, file.clone()));
    let identity = create("Identity", &id_acc, json!({"name": tag, "email": "alice@barbican.test"}));
    cleanup.extra.push(destroy("Identity", id_acc, identity.clone()));
    let calendar = create("Calendar", &cal_acc, json!({"name": tag, "isVisible": true, "isSubscribed": true}));
    cleanup.extra.push(destroy("Calendar", cal_acc.clone(), calendar.clone()));
    let event = create("CalendarEvent", &cal_acc, json!({"@type": "Event", "title": tag,
        "start": "2027-01-10T10:00:00", "timeZone": "Etc/UTC", "duration": "PT1H", "calendarIds": {&calendar: true}}));
    cleanup.extra.push(destroy("CalendarEvent", cal_acc, event.clone()));

    let mut types = std::collections::HashSet::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !["AddressBook", "FileNode", "Identity", "Calendar", "CalendarEvent"].iter().all(|t| types.contains(*t)) {
        let ev = rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .unwrap_or_else(|e| panic!("Waited for PIM push types, got {types:?}: {e}")).expect("read push");
        if let jmap::PushEvent::State(state) = ev { types.extend(crate::livesync::pushed_types(&state, &c.account)); }
    }
    let refresh = crate::ui::timers::refresh_for(types.iter().map(String::as_str));
    assert!(refresh.contacts && refresh.files && refresh.identities && refresh.calendar);
    // The UI loads these same collections after receiving the coalesced signal.
    let has_book = || crate::contacts::fetch(&c).unwrap().unwrap().books.iter().any(|b| b["id"] == book);
    let has_file = || crate::files::fetch_nodes(&c).unwrap().nodes.iter().any(|n| n["name"] == tag);
    let has_identity = || crate::livesync::load_identities(&c).unwrap().0.iter().any(|i| i["id"] == identity);
    let has_calendar = || crate::calendar::fetch_all(&c).unwrap().cals.iter().any(|b| b["id"] == calendar);
    assert!(has_book() && has_file() && has_identity() && has_calendar());
    eprintln!("PASS loopback EventSource reported calendar, event, address book, file and identity changes");
    drop(cleanup);
    assert!(!has_book() && !has_file() && !has_identity() && !has_calendar());
    eprintln!("PASS removed the temporary PIM fixtures");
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
