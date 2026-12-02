//! Reader actions that operate on a message or one of its attachments.
use super::*;
use super::folder_menu::Ask;
use super::reading::Cmd;
use crate::{phish, phishflow, quick_rules, reader};
use mdshared_ui::menu::{self, Item};

/// Which login reads list row `id`: `None` the active one, else the other login it came from
/// (a unified-inbox row), and the shared account it came from, if any.
pub(super) fn row_source(id: &str, active: &str) -> (Option<String>, Option<String>) {
    (mail::owner(id).filter(|o| o != active), mail::shared_account(id))
}

/// The client that reaches list row `id` (`Shell::row_client`): the session's own (`session`,
/// signed in as `active`) or the row's other login (`login`: a connected one by name), scoped to
/// the shared account the row came from. Every read and write of the row goes through it, so a
/// mark-read on opening and a later action share one write lane (`writeq::key`).
pub(super) fn route(session: &Arc<jmap::Client>, active: &str, id: &str, login: impl Fn(&str) -> Option<Arc<jmap::Client>>) -> Option<Arc<jmap::Client>> {
    let (other, shared) = row_source(id, active);
    let c = match other {
        Some(o) => login(&o)?,
        None => session.clone(),
    };
    Some(match shared { Some(a) if a != c.account => Arc::new(c.scoped(&a)), _ => c })
}

/// Whether any of `ids` is a unified-inbox row of a login other than `active`.
#[cfg(test)]
pub(super) fn other_login_rows(ids: &[String], active: &str) -> bool {
    ids.iter().any(|id| row_source(id, active).0.is_some())
}

/// The account a list row's message is in, as far as writes go: "" for the account on screen
/// (a plain id, or a unified row of the active login's own account), else the unified source
/// (`unified::source_key`: another login, or a shared account).
pub(super) fn write_source(id: &str) -> String {
    if mail::foreign(id) { crate::unified::row_source_key(id).unwrap_or_default() } else { String::new() }
}

/// `ids` split by the account they are in ([`write_source`]), each group in list order, the
/// groups in the order their first row came. A selection over several logins is written login
/// by login, each through its own client and write lane.
pub(super) fn by_source(ids: &[String]) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for id in ids {
        let k = write_source(id);
        match out.iter_mut().find(|(s, _)| *s == k) { Some((_, v)) => v.push(id.clone()), None => out.push((k, vec![id.clone()])) }
    }
    out
}

/// Why rows of `login` can't be changed now: that login is not connected here.
pub(super) fn not_connected(login: &str) -> String {
    format!("{login} is not connected right now, so its messages can't be changed. Nothing was changed.")
}

/// Why a move to a folder of another account is refused (the sidebar and the picker of the
/// account on screen hold its own folders only).
pub(super) const OTHER_ACCOUNT_FOLDER: &str = "Messages can only be moved to folders of their own account. Use Copy to account to put a copy in another account.";

/// A move to folder `folder` of source `source` ([`write_source`]; "" the account on screen),
/// as an action: what the picker built for that account's folders gives `act_in`.
pub(super) fn move_in(source: &str, folder: &str) -> String {
    if source.is_empty() { format!("move:{folder}") } else { format!("movein:{source}\u{1f}{folder}") }
}

/// The account and folder of a move action: `move:<id>` is a folder of the account on screen,
/// `movein:<source>\u{1f}<id>` one of `source`'s. None for any other action.
pub(super) fn move_target(action: &str) -> Option<(String, String)> {
    if let Some(f) = action.strip_prefix("move:") { return Some((String::new(), f.to_string())); }
    let (src, f) = action.strip_prefix("movein:")?.split_once('\u{1f}')?;
    Some((src.to_string(), f.to_string()))
}

#[cfg(test)]
mod row_source_tests {
    use super::*;

    /// A unified row names its login and shared account; the active login's own rows (plain or
    /// prefixed) need no other client, another login's rows do.
    #[test]
    fn a_row_names_the_login_and_account_it_came_from() {
        let mine = crate::unified::row_id("alice@barbican.test", None, "m1");
        let group = crate::unified::row_id("alice@barbican.test", Some("g7"), "m2");
        let other = crate::unified::row_id("bob@barbican.test", None, "m3");
        let active = "alice@barbican.test";
        assert_eq!(row_source("m1", active), (None, None));
        assert_eq!(row_source(&mine, active), (None, None));
        assert_eq!(row_source(&group, active), (None, Some("g7".into())));
        assert_eq!(row_source(&other, active), (Some("bob@barbican.test".into()), None));
        assert!(!other_login_rows(&["m1".into(), mine.clone(), group], active));
        assert!(other_login_rows(&[mine, other], active));
    }

    type Calls = Arc<std::sync::Mutex<Vec<Value>>>;

    /// A client of `account` whose requests are recorded in `log` (method, accountId, args);
    /// Mailbox/get answers an Inbox and a Trash of that account.
    fn recording(account: &str, log: &Calls) -> Arc<jmap::Client> {
        let (log, acct) = (log.clone(), account.to_string());
        Arc::new(jmap::Client::fake("https://mail.example.test", account, &[], move |calls| {
            let mut out = Vec::new();
            for c in calls.as_array().cloned().unwrap_or_default() {
                log.lock().unwrap().push(c.clone());
                let name = c[0].as_str().unwrap_or("").to_string();
                out.push(match name.as_str() {
                    "Mailbox/get" => json!([name, {"list": [{"id": "in", "role": "inbox", "name": "Inbox"}, {"id": format!("trash-{acct}"), "role": "trash", "name": "Trash"}], "state": "s"}, c[2]]),
                    _ => json!([name, {"updated": {}}, c[2]]),
                });
            }
            Ok(out)
        }))
    }

    fn plan(action: &str, shared: Option<&str>) -> mail::ApplyPlan {
        mail::ApplyPlan { action: action.into(), ids: vec!["m1".into()], shared: shared.map(String::from), permanent: false, received: vec![],
            archive_mode: "single".into(), removed: false, close_reader: false, open_next: None }
    }

    /// v31-xacct: a shared account's row is marked read on opening and then marked unread: both
    /// go through the row's own client, in the shared account's one write lane, in that order,
    /// and never to the account on screen (before, the action went through the active
    /// account's lane and could overtake the mark-read, or change its own message "m1").
    #[test]
    fn a_shared_rows_mark_read_and_next_action_share_one_lane_in_order() {
        let log: Calls = Default::default();
        let session = recording("A", &log);
        let row = crate::unified::row_id("alice@example.test", Some("G"), "m1");
        let no_other = |_: &str| -> Option<Arc<jmap::Client>> { None };
        let seen_c = route(&session, "alice@example.test", &row, no_other).expect("the shared account");
        let act_c = route(&session, "alice@example.test", &row, no_other).expect("the shared account");
        assert_eq!(crate::writeq::key(&seen_c), crate::writeq::key(&act_c));
        assert_eq!(crate::writeq::key(&act_c), "https://mail.example.test|G");
        let q = crate::writeq::Queues::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let t1 = tx.clone();
        crate::writeq::seen(&q, &seen_c, &row, move |r| { let _ = t1.send(("seen", r)); });
        crate::writeq::mail(&q, &act_c, plan("unread", Some("G")), false, move |_, r| { let _ = tx.send(("unread", r)); });
        let done: Vec<_> = (0..2).map(|_| rx.recv_timeout(std::time::Duration::from_secs(10)).expect("a write finished")).collect();
        assert_eq!(done.iter().map(|d| d.0).collect::<Vec<_>>(), ["seen", "unread"]);
        assert!(done.iter().all(|d| d.1.is_ok()), "{done:?}");
        let calls = log.lock().unwrap().clone();
        let sets: Vec<_> = calls.iter().filter(|c| c[0] == "Email/set").collect();
        assert_eq!(sets.len(), 2, "{calls:?}");
        assert!(calls.iter().all(|c| c[1]["accountId"] == "G"), "only the shared account: {calls:?}");
        assert_eq!(sets[0][1]["update"]["m1"], json!({"keywords/$seen": true}));
        assert_eq!(sets[1][1]["update"]["m1"], json!({"keywords/$seen": null}));
    }

    /// v31-xacct: Delete on another login's unified row goes through that login, to its own
    /// account's Trash; the account on screen (whose "m1" is some other message) gets nothing.
    #[test]
    fn another_logins_delete_goes_to_its_own_account_only() {
        let (alice_log, bob_log): (Calls, Calls) = Default::default();
        let alice = recording("A", &alice_log);
        let bob = recording("B", &bob_log);
        let row = crate::unified::row_id("bob@example.test", None, "m1");
        let b2 = bob.clone();
        let c = route(&alice, "alice@example.test", &row, move |o| (o == "bob@example.test").then(|| b2.clone())).expect("bob is connected");
        assert!(Arc::ptr_eq(&c, &bob));
        // bob not connected: no client, so nothing can be written (`write_client` refuses)
        assert!(route(&alice, "alice@example.test", &row, |_| None).is_none());
        mail::apply_remote(&c, &plan("delete", None)).expect("moved to bob's Trash");
        assert!(alice_log.lock().unwrap().is_empty(), "nothing reached the account on screen");
        let calls = bob_log.lock().unwrap().clone();
        assert!(calls.iter().all(|c| c[1]["accountId"] == "B"), "{calls:?}");
        let set = calls.iter().find(|c| c[0] == "Email/set").expect("one write");
        assert_eq!(set[1]["update"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()), Some(vec!["m1".to_string()]));
        assert_eq!(set[1]["update"]["m1"]["mailboxIds"], json!({"trash-B": true}));
    }

    /// A shared account's message deleted from its Trash is destroyed there (it was moved to Trash
    /// again before, a no-op), through the login scoped to that account.
    #[test]
    fn a_shared_rows_delete_for_good_destroys_in_that_account() {
        let log: Calls = Default::default();
        let session = recording("A", &log);
        let row = crate::unified::row_id("alice@example.test", Some("G"), "m1");
        let c = route(&session, "alice@example.test", &row, |_| None).expect("the shared account");
        let mut p = plan("delete", Some("G"));
        p.permanent = true;
        mail::apply_remote(&c, &p).expect("destroyed");
        let calls = log.lock().unwrap().clone();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!((calls[0][0].clone(), calls[0][1]["accountId"].clone(), calls[0][1]["destroy"].clone()), (json!("Email/set"), json!("G"), json!(["m1"])));
    }

    /// v31-xacct live: alice on screen, bob signed in beside her (the unified pool's two logins).
    /// Bob's tagged message, deleted from alice's unified view, goes to bob's Trash through bob's
    /// lane and nothing of alice's changes; Undo brings it back through the same login; its read
    /// receipt goes out from bob and flags bob's message; a forward of it from alice's composer
    /// carries its attachment into alice's account and sends. Run with the loopback passwords in
    /// MDMAIL_TEST_ALICE_PASSWORD / MDMAIL_TEST_BOB_PASSWORD.
    #[test]
    #[ignore = "requires the loopback Stalwart alice/bob test accounts"]
    fn live_cross_account_writes() {
        const URL: &str = "http://127.0.0.1:18090";
        let connect = |user: &str, var: &str| -> Arc<jmap::Client> {
            let pw = std::env::var(var).expect("the loopback test password");
            let mut c = jmap::Client::connect(URL, user, &pw, "").expect("loopback sign-in");
            for key in ["apiUrl", "uploadUrl", "downloadUrl", "eventSourceUrl"] {
                if let Some(path) = c.session[key].as_str().and_then(|u| u.strip_prefix("http://localhost:18090/")) { c.session[key] = json!(format!("{URL}/{path}")); }
            }
            c.set_live_session(c.session.clone());
            Arc::new(c)
        };
        let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
        let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
        let tag = format!("v31xacct{}", chrono::Utc::now().timestamp_millis());
        let tagged = |c: &jmap::Client| -> Vec<Value> {
            let ids = c.query_all("Email/query", &c.account, json!({})).unwrap_or_default();
            c.get_all("Email/get", &c.account, &ids, Some(&json!(["id", "subject", "keywords", "mailboxIds", "from"]))).unwrap_or_default()
                .into_iter().filter(|m| m["subject"].as_str().is_some_and(|s| s.contains(&tag))).collect()
        };
        let total = |c: &jmap::Client| -> u64 { c.call(json!([["Email/query", {"accountId": c.account, "limit": 0, "calculateTotal": true}, "t"]])).unwrap()[0][1]["total"].as_u64().unwrap() };
        struct Clean<'a>(Vec<(&'a jmap::Client, Box<dyn Fn(&jmap::Client) -> Vec<Value> + 'a>)>);
        impl Drop for Clean<'_> {
            fn drop(&mut self) {
                for (c, find) in &self.0 {
                    let ids: Vec<String> = find(c).iter().filter_map(|m| m["id"].as_str().map(String::from)).collect();
                    if !ids.is_empty() { eprintln!("cleaned {} tagged messages of {}", c.destroy(&ids).unwrap_or(0), c.username); }
                }
            }
        }
        let (alice_before, bob_before) = (total(&alice), total(&bob));
        let _clean = Clean(vec![(alice.as_ref(), Box::new(tagged)), (bob.as_ref(), Box::new(tagged))]);

        // bob's message: asks for a receipt to alice, has an attachment
        let mime = format!("From: Alice <alice@barbican.test>\r\nTo: bob@barbican.test\r\nSubject: {tag} plan\r\nMessage-ID: <{tag}@barbican.test>\r\n\
            Disposition-Notification-To: alice@barbican.test\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
            --b\r\nContent-Type: text/plain\r\n\r\nThe plan.\r\n--b\r\nContent-Type: text/plain; name=\"plan.txt\"\r\nContent-Disposition: attachment; filename=\"plan.txt\"\r\n\r\nstep one {tag}\r\n--b--\r\n");
        let inbox = bob.role_ids().unwrap()["inbox"].clone();
        let trash = bob.role_ids().unwrap()["trash"].clone();
        let blob = bob.upload(mime.into_bytes(), "message/rfc822").unwrap().0;
        let r = bob.call(json!([["Email/import", {"accountId": bob.account, "emails": {"m": {"blobId": blob, "mailboxIds": {&inbox: true}, "keywords": {}}}}, "i"]])).unwrap();
        let bid = r[0][1]["created"]["m"]["id"].as_str().expect("bob's message").to_string();
        // the message of alice's that has the same short id (Stalwart reuses them): it must not change
        let alice_same = || alice.get_all("Email/get", &alice.account, &[json!(bid)], Some(&json!(["id", "mailboxIds", "keywords"]))).unwrap();
        let alice_same_before = alice_same();
        eprintln!("bob's message {bid}; alice has a message with the same id: {}", !alice_same_before.is_empty());

        // Delete from alice's unified view: the row is bob's, so bob's client and lane
        let row = crate::unified::row_id("bob@barbican.test", None, &bid);
        let b2 = bob.clone();
        let c = route(&alice, "alice@barbican.test", &row, move |o| (o == "bob@barbican.test").then(|| b2.clone())).expect("bob connected");
        let ids = vec![row.clone()];
        let p = crate::ui::actions::run_confirmed(&ids, "delete", crate::unified::FOLDER_ID, "", &ids);
        // the plan holds only the tagged message, and goes through bob's account
        assert_eq!(p.plan.ids, vec![bid.clone()]);
        assert!(!p.plan.permanent);
        assert_eq!(c.account, bob.account);
        let listed = bob.get_all("Email/get", &bob.account, &[json!(bid)], Some(&json!(["id", "subject", "mailboxIds", "keywords"]))).unwrap();
        assert!(listed.len() == 1 && listed[0]["subject"].as_str().unwrap().contains(&tag), "only the tagged message");
        let q = crate::writeq::Queues::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let t1 = tx.clone();
        crate::writeq::mail(&q, &c, p.plan, false, move |_, r| { let _ = t1.send(r); });
        rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap().expect("deleted");
        let now = bob.get_all("Email/get", &bob.account, &[json!(bid)], Some(&json!(["mailboxIds"]))).unwrap();
        assert_eq!(now[0]["mailboxIds"], json!({&trash: true}), "in bob's Trash");
        assert_eq!(alice_same(), alice_same_before, "alice's message with the same id is untouched");
        assert_eq!(total(&alice), alice_before, "nothing of alice's changed");
        assert!(tagged(&alice).is_empty());
        eprintln!("PASS delete of bob's row went to bob's Trash only");

        // Undo, through the same login and lane (`undo_move`: the row as listed before)
        let patch = crate::undo::restore_patch(&listed[0], "delete", false);
        let t2 = tx.clone();
        crate::writeq::other(&q, &c, move |w: &jmap::Client| { let (_, bad) = w.update("Email/set", &w.account, vec![(bid_of(&listed[0]), patch)])?; if bad.is_empty() { Ok(()) } else { Err(bad.join("; ")) } },
            move |r: Result<(), String>| { let _ = t2.send(r); });
        rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap().expect("undone");
        let back = bob.get_all("Email/get", &bob.account, &[json!(bid)], Some(&json!(["mailboxIds"]))).unwrap();
        assert_eq!(back[0]["mailboxIds"], json!({&inbox: true}), "back in bob's Inbox");
        assert_eq!(alice_same(), alice_same_before);
        eprintln!("PASS undo restored it through bob");

        // the read receipt: from bob, flagging bob's message (the banner's `on_server` clients)
        let mut m = bob.email_body(&bid).unwrap();
        m["id"] = json!(row);
        crate::mdn::send(&bob, &c, &m, false).expect("receipt sent");
        let flagged = bob.get_all("Email/get", &bob.account, &[json!(bid)], Some(&json!(["keywords"]))).unwrap();
        assert_eq!(flagged[0]["keywords"]["$mdnsent"], true, "bob's message flagged");
        assert_eq!(alice_same(), alice_same_before, "no $mdnsent on alice's message with the same id");
        let t0 = std::time::Instant::now();
        let receipt = loop {
            let got: Vec<Value> = tagged(&alice).into_iter().filter(|x| x["from"][0]["email"] == "bob@barbican.test").collect();
            if !got.is_empty() || t0.elapsed() > std::time::Duration::from_secs(30) { break got; }
            std::thread::sleep(std::time::Duration::from_millis(500));
        };
        assert_eq!(receipt.len(), 1, "alice got bob's receipt");
        let sent = bob.role_ids().unwrap()["sent"].clone();
        assert!(tagged(&bob).iter().any(|x| x["mailboxIds"][&sent] == true), "the receipt is in bob's Sent");
        eprintln!("PASS read receipt went out from bob and flagged bob's message");

        // Forward from alice's composer: bob's attachment carried into alice's account, then sent
        let body = bob.email_body(&bid).unwrap();
        crate::compose::reset();
        crate::compose::start(crate::compose::ComposeKind::Forward, Some(&body), "alice@barbican.test", &[]);
        crate::compose::not_answering();
        let (atts, inline) = crate::compose::take_carried();
        assert_eq!(atts.len(), 1);
        let carried: Vec<jmap::Attachment> = atts.into_iter().map(|mut a| {
            a.blob_id = crate::reader::carry_blob(&c, &alice, &alice.account, &json!({"blobId": a.blob_id, "name": a.name, "type": a.mime})).expect("carried");
            a
        }).collect();
        crate::compose::put_carried(carried, inline);
        let mut o = crate::compose::outgoing(&Default::default());
        crate::compose::reset();
        o.from = "alice@barbican.test".into();
        o.to = "bob@barbican.test".into();
        o.subject = format!("Fwd: {tag} plan");
        assert_eq!(o.answering, None);
        alice.send_message(&o).expect("the forward sends with the carried attachment");
        let t0 = std::time::Instant::now();
        let fwd = loop {
            let got: Vec<Value> = tagged(&bob).into_iter().filter(|x| x["subject"].as_str().is_some_and(|s| s.starts_with("Fwd:")) && x["mailboxIds"][&inbox] == true).collect();
            if !got.is_empty() || t0.elapsed() > std::time::Duration::from_secs(30) { break got; }
            std::thread::sleep(std::time::Duration::from_millis(500));
        };
        let fwd = bob.email_body(fwd[0]["id"].as_str().expect("bob got the forward")).unwrap();
        let att = fwd["attachments"].as_array().and_then(|a| a.iter().find(|x| x["name"] == "plan.txt")).expect("the attachment arrived").clone();
        let bytes = bob.download(att["blobId"].as_str().unwrap(), "plan.txt", "text/plain").unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains(&format!("step one {tag}")));
        eprintln!("PASS forward of bob's message from alice carried its attachment");

        drop(_clean);
        assert!(tagged(&alice).is_empty() && tagged(&bob).is_empty(), "every tagged message is gone");
        assert_eq!((total(&alice), total(&bob)), (alice_before, bob_before), "both accounts back as they were");
        assert_eq!(alice_same(), alice_same_before);
        eprintln!("PASS both accounts restored");
    }

    #[cfg(test)]
    fn bid_of(m: &Value) -> String { m["id"].as_str().unwrap_or("").to_string() }

    /// A selection is written account by account; a move names the account its folder is in.
    #[test]
    fn a_selection_splits_by_account_and_a_move_names_its_account() {
        let bob1 = crate::unified::row_id("bob@example.test", None, "b1");
        let bob2 = crate::unified::row_id("bob@example.test", None, "b2");
        let group = crate::unified::row_id("bob@example.test", Some("G"), "g1");
        let ids = vec!["p1".to_string(), bob1.clone(), group.clone(), "p2".into(), bob2.clone()];
        let groups = by_source(&ids);
        assert_eq!(groups.len(), 3, "{groups:?}");
        assert_eq!(groups[0], (String::new(), vec!["p1".to_string(), "p2".into()]));
        assert_eq!(groups[1], ("bob@example.test".to_string(), vec![bob1, bob2]));
        assert_eq!(groups[2], ("bob@example.test#G".to_string(), vec![group]));
        assert_eq!(move_target("move:f1"), Some((String::new(), "f1".into())));
        let a = move_in("bob@example.test", "f9");
        assert_eq!(move_target(&a), Some(("bob@example.test".into(), "f9".into())));
        assert_eq!(move_in("", "f1"), "move:f1");
        assert_eq!(move_target("archive"), None);
    }
}

impl Shell {
    /// The client that reaches list row `id`'s message: its own login (a unified-inbox row of
    /// another login: that login's), addressed to the shared account the row came from. None: no
    /// live session, or that login is not connected here (what needs it is not offered).
    pub(super) fn row_client(&self, id: &str) -> Option<Arc<jmap::Client>> {
        let Session::Live { client, user } = &self.session else { return None };
        route(client, user, id, |o| crate::unified::cached(o).filter(|c| !c.is_rejected()))
    }

    /// The open message's own client ([`Self::row_client`] of the row it was opened from).
    pub(super) fn reader_client(&self) -> Option<Arc<jmap::Client>> {
        self.row_client(self.reader.guard.current()?)
    }

    /// The client the writes on rows `ids` go through (all of one account: [`by_source`]): the
    /// rows' own login, addressed to their account ([`Self::row_client`]), so its write lane is
    /// that account's (`writeq::key`). Err: why nothing can be written (that login is not
    /// connected here, or the rows are of several accounts).
    pub(super) fn write_client(&self, ids: &[String]) -> Result<Arc<jmap::Client>, String> {
        let Some(first) = ids.first() else { return Err("Nothing selected.".into()) };
        let src = write_source(first);
        if ids.iter().any(|i| write_source(i) != src) { return Err("These messages are in different accounts.".into()); }
        self.row_client(first).ok_or_else(|| not_connected(&mail::owner(first).unwrap_or_default()))
    }

    /// The open message's own login, not scoped to a shared account: what sends for it (a read
    /// receipt, an unsubscribe mail) from that login's identities and Sent folder. None: no live
    /// session, or that login is not connected here.
    pub(super) fn reader_login_client(&self) -> Option<Arc<jmap::Client>> {
        let Session::Live { client, user } = &self.session else { return None };
        let id = self.reader.guard.current()?;
        match row_source(id, user).0 {
            Some(o) => crate::unified::cached(&o).filter(|c| !c.is_rejected()),
            None => Some(client.clone()),
        }
    }

    /// Before an action on `ids` is made locally: every account it writes to can be reached, and a
    /// move goes to a folder of the rows' own account. Ok: the action as each group is to run it
    /// (`movein:` becomes `move:`); Err: why nothing is done.
    pub(super) fn write_plan(&self, ids: &[String], action: &str) -> Result<String, String> {
        if matches!(self.session, Session::Live { .. }) {
            for (_, g) in by_source(ids) { self.write_client(&g)?; }
        }
        match move_target(action) {
            Some((src, folder)) => {
                // the picker and the sidebar of one account: its folder ids mean nothing elsewhere
                if ids.iter().any(|i| write_source(i) != src) { return Err(OTHER_ACCOUNT_FOLDER.into()); }
                Ok(format!("move:{folder}"))
            }
            None => Ok(action.to_string()),
        }
    }

    pub(super) fn row_action(&mut self, cx: &mut Cx<'_, Msg>, index: usize, action: mlist::RowAction) {
        use mlist::RowAction::*;
        let Some(row) = self.mlist.rows.get(index) else { return };
        let id = row.id.clone();
        let row = row.clone();
        let f = self.frame(cx);
        let rect = self.mlist.row_rect(self.list_body(&f), index).unwrap_or_default();
        let anchor = mlist::RowControls::load().more_rect(rect, &self.m).unwrap_or(rect);
        let at = ((anchor.right() - 240.0).max(rect.x), anchor.bottom());
        if action == More {
            // The button is specific to its row even if that row is part of a check selection.
            let Some(items) = self.message_menu_items(std::slice::from_ref(&id), true) else { return };
            let mut menu = menu::Menu::new_marked(items, at.0, at.1, false).access_keys(true).min_width(240.0);
            menu.set_high_contrast(cx.high_contrast());
            self.mlist.set_ctx(Some(id.clone()));
            self.rx.menu_for = vec![id];
            self.menu = Some(menu);
        } else if action == Tag {
            self.tag_menu_ids(cx, vec![id], true, at);
        } else if action == CopyCode {
            self.copy_code(cx, &row.code);
        } else {
            let junk = mail::acting_role(self.open.as_deref().unwrap_or_default(), std::slice::from_ref(&id)) == "junk";
            let name = match action {
                Delete => "delete", Star if row.flagged => "unstar", Star => "star",
                Read if row.unread => "read!", Read => "unread!", Archive => "archive",
                Spam if junk => "notspam", Spam => "spam", _ => return,
            };
            self.act(cx, vec![id], name);
        }
        cx.request_redraw_all();
    }

    pub(super) fn copy_code(&mut self, cx: &mut Cx<'_, Msg>, text: &str) {
        self.status = if crate::platform::copy_text(text) { "Code copied.".into() } else { "Could not copy the code.".into() };
        cx.request_redraw_all();
    }

    /// A message's Copy code button: the text that showed in the block goes to the clipboard,
    /// and the toast shows its start, its end and its line count (`reader::code_copy`). `off`:
    /// how much of it was scrolled off screen; `why`: the page refused it (text cut off by its box).
    pub(super) fn copy_code_block(&mut self, cx: &mut Cx<'_, Msg>, text: &str, off: usize, why: &str) {
        let res = if why.is_empty() { reader::code_copy(text, off) } else { Err(reader::code_refused(why)) };
        self.status = match res {
            Ok(toast) => if crate::platform::copy_text(text) { toast } else { "Could not copy the code.".into() },
            Err(why) => why,
        };
        self.rx.last = format!("copy code {} off {off} {why}", text.len());
        cx.request_redraw_all();
    }

    fn phish_rows(&self, ids: &[String]) -> Vec<(String, Option<Value>, Vec<String>)> {
        ids.iter().map(|id| {
            let mut message = self.card_message(id);
            if !self.draft_is_ours(id) { message = None; }
            let roles = message.as_ref().and_then(|m| m["mailboxIds"].as_object())
                .map(|boxes| boxes.iter().filter(|(_, on)| **on == true).map(|(key, _)| mail::mailbox_role(key)).collect())
                .unwrap_or_default();
            // Fake blob reference for eligibility only; the demo never sends a report.
            if let Some(m) = message.as_mut().filter(|m| self.demo && m["blobId"].is_null()) {
                m["blobId"] = json!("demo-message");
            }
            (id.clone(), message, roles)
        }).collect()
    }

    pub(super) fn ask_phishing(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>) {
        let address = if self.demo { "security@example.test".into() } else {
            let Some(setup) = phish::setup_from_settings() else { self.status = phishflow::NO_ADDRESS.into(); return; };
            setup.address
        };
        let plan = phishflow::plan(&self.phish_rows(&ids), &self.compose_login().0);
        if plan.ok.is_empty() {
            self.status = phishflow::nothing_text(&plan);
        } else {
            let omitted = phishflow::left_out_text(&plan);
            self.ask_open(Ask::Phish { ids: plan.ok, address, omitted });
        }
        cx.request_redraw_all();
    }

    pub(super) fn report_phishing(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, address: &str) {
        let rows = self.phish_rows(&ids);
        let active = self.compose_login().0;
        let plan = phishflow::plan(&rows, &active);
        // only the active login's own mail is reported here: a row's bare id is looked up in
        // that account alone, so it can never stand for another account's message
        if plan.ok != ids || ids.iter().any(|id| row_source(id, &active) != (None, None)) {
            self.status = "The messages changed. Review the selection and report again.".into();
            return;
        }
        let generation = mail::list_generation();
        let mut before = mail::listed_rows(&ids);
        for (id, m, _) in &rows {
            if !before.iter().any(|(_, listed)| listed["id"] == *id) {
                if let Some(m) = m { let mut m = m.clone(); m["id"] = json!(id); before.push((usize::MAX, m)); }
            }
        }
        if self.demo {
            self.phishing_landed(cx, &ids, &[], before, generation);
            return;
        }
        let Session::Live { client, .. } = &self.session else { return };
        let Some(setup) = phish::setup_from_settings().filter(|s| s.address == address) else {
            self.status = "The report address changed. Review it and report again.".into();
            return;
        };
        let c = client.clone();
        let writer = c.clone();
        // the message each row was confirmed for: the fresh copy must be that very message
        let confirmed: Vec<(String, Value)> = rows.iter().map(|(id, m, _)| (id.clone(), m.as_ref().map(|m| m["blobId"].clone()).unwrap_or_default())).collect();
        self.status = phishflow::reporting_text(ids.len());
        crate::writeq::other(crate::writeq::global(), client, move |c| {
            // Re-read inside the write queue. A second queued report or a message moved to Sent
            // since the confirmation must never send another copy.
            let real: Vec<_> = ids.iter().map(|id| json!(crate::unified::real_id(id))).collect();
            let fresh = c.get_all("Email/get", &c.account, &real, Some(&json!([
                "id", "blobId", "size", "subject", "receivedAt", "from", "to", "headers", "keywords", "mailboxIds"
            ])))?;
            let roles = c.role_ids()?;
            let mut jobs = Vec::new();
            let mut skipped = Vec::new();
            for id in ids {
                let real_id = crate::unified::real_id(&id);
                let blob = confirmed.iter().find(|(row, _)| *row == id).map(|(_, b)| b).filter(|b| b.is_string());
                let message = fresh.iter().find(|m| m["id"] == real_id && blob.is_some_and(|b| m["blobId"] == *b))
                    .filter(|m| phish::is_reportable(m, &[]) && !phish::in_own_mail(m, &roles));
                if let Some(m) = message {
                    if let Some((_, previous)) = before.iter_mut().find(|(_, previous)| previous["id"] == id) {
                        previous["mailboxIds"] = m["mailboxIds"].clone();
                        previous["keywords"] = m["keywords"].clone();
                    }
                    jobs.push(phishflow::Job::for_row(id, writer.clone(), m.clone()));
                } else {
                    skipped.push("A message no longer qualifies for reporting.".into());
                }
            }
            let result = phishflow::outcome(&setup, phishflow::report_jobs(&setup, jobs), skipped);
            Ok((result, before))
        }, move |result| { post::hop(move |sh, cx| {
            if !sh.is_live(&c) { return; }
            match result {
                Ok((out, before)) => {
                    let filed: Vec<_> = out.filed.into_iter().map(|(_, id)| id).collect();
                    crate::bodycache::with(|b| for id in filed.iter().chain(&out.not_moved) { b.remove(&c.state_key(), id); });
                    sh.phishing_landed(cx, &filed, &out.not_moved, before, generation);
                    sh.status = out.text;
                    sh.reload_folders();
                    sh.sync_list();
                }
                Err(e) => sh.status = format!("Could not report phishing: {e}"),
            }
            cx.request_redraw_all();
        }); });
    }

    fn phishing_landed(&mut self, cx: &mut Cx<'_, Msg>, filed: &[String], marked_only: &[String], mut before: Vec<(usize, Value)>, generation: u64) {
        let folder = self.open.clone().unwrap_or_default();
        let junk = mail::role_folder("junk");
        let mut deltas = Vec::new();
        before.retain(|(_, m)| m["id"].as_str().is_some_and(|id| filed.iter().any(|key| key == id)));
        for id in filed.iter().chain(marked_only) {
            mail::mark_phishing_local(id);
            self.card_links_off(id);
            if reader::phishing_reported(id) {
                crate::links_off_now();
                if self.reader.html { self.show_page(); }
            }
        }
        for id in filed {
            if let Some((_, m)) = before.iter().find(|(_, m)| m["id"] == *id) {
                let mut d = mail::count_deltas(std::slice::from_ref(m), "spam", junk.as_deref(), false, true);
                // Filing in the only mailbox it was already in still marks it read.
                if d.is_empty() { d = mail::count_deltas(std::slice::from_ref(m), "read", None, false, false); }
                mail::adjust_counts(&d);
                deltas.extend(d);
            }
            if mail::mailbox_role(&folder) != "junk" {
                mail::remove_local(std::slice::from_ref(id));
                if self.demo { self.demo_out.gone.insert(id.clone()); }
                if self.reader.guard.is_open(id) { self.close_reader(cx); } else { self.conv_drop(cx, id); }
            }
        }
        self.mlist.rebuild(mail::list_rows());
        self.folders_changed(cx);
        self.refresh_banners();
        self.record_undo(crate::undo::capture("phish", before, generation, deltas, None, false, false));
        cx.request_redraw_all();
    }

    pub(super) fn reader_source(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let Some(m) = self.rx.msg.clone().filter(|_| self.reader.is_ready() && self.reader.guard.is_open(id)) else { return };
        let guard = self.reader.guard.clone();
        // the message's own login and account (a unified-inbox row of another login or a shared
        // account), never the active login's account
        let row = self.row_client(id);
        let id = id.to_string();
        let done = move |sh: &mut Shell, cx: &mut Cx<'_, Msg>, res: Result<(String, Arc<Vec<u8>>), String>| {
            if sh.reader.guard != guard || sh.view != RailItem::Mail || !sh.reader.is_ready() { return; }
            match res {
                Ok((text, raw)) => {
                    let (shown, cut) = reader::source_shown(&text);
                    sh.reader.replace_body_text(shown, true);
                    sh.reader.html = false;
                    reader::source_opened(&id, raw, text, cut, None);
                    sh.status.clear();
                    sh.refresh_banners();
                }
                Err(e) => sh.status = format!("Could not read message source: {e}"),
            }
            cx.request_redraw_all();
        };
        match &self.session {
            Session::Live { client, .. } => {
                let Some(blob) = m["blobId"].as_str().map(String::from) else { return };
                let Some(c) = row else { return };
                let session = client.clone();
                self.status = "Loading message source…".into();
                std::thread::spawn(move || {
                    let res = c.download(&blob, "message.eml", "message/rfc822")
                        .map(|raw| (String::from_utf8_lossy(&raw).into_owned(), Arc::new(raw)));
                    post::hop(move |sh, cx| if sh.is_live(&session) { done(sh, cx, res); });
                });
            }
            Session::Demo { .. } => {
                let text = super::reading::demo_eml(&m);
                let raw = Arc::new(text.as_bytes().to_vec());
                done(self, cx, Ok((text, raw)));
            }
            _ => {}
        }
    }

    pub(super) fn close_reader_source(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        if reader::close_source(false).is_none() { return false; }
        if let Some(m) = self.rx.msg.as_ref() {
            let (text, _) = rp::body_of(m);
            self.reader.replace_body_text(&text, false);
        }
        self.reader.html = crate::current_state().is_some_and(|state| state.0) && self.web.is_some();
        if self.reader.html { self.show_page(); }
        self.refresh_banners();
        cx.request_redraw_all();
        true
    }

    pub(super) fn forward_attachment(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let Some(m) = self.rx.msg.clone().filter(|_| self.reader.is_ready() && self.reader.guard.is_open(id)) else { return };
        let Some(blob) = m["blobId"].as_str().or(self.demo.then_some("demo-message")) else { return };
        let subject = crate::compose::forward_subject(m["subject"].as_str().unwrap_or_default());
        let attachment = jmap::Attachment {
            blob_id: blob.into(), name: crate::dlnames::forward_name(&m), mime: "message/rfc822".into(),
            size: m["size"].as_u64().unwrap_or(0) as usize,
        };
        // from the message's own login and account; the demo attaches it as it is
        let source = match &self.session { Session::Live { .. } => match self.row_client(id) { Some(c) => Some(c), None => return }, _ => None };
        self.compose_forward_attachment(cx, &subject, attachment, source);
    }

    pub(super) fn reader_files(&mut self, cx: &mut Cx<'_, Msg>, id: &str, index: Option<usize>) {
        let Some(m) = self.rx.msg.as_ref().filter(|_| self.reader.is_ready() && self.reader.guard.is_open(id)) else { return };
        let file = match index {
            Some(i) => self.att_value(i),
            None => Some(json!({"name": reader::eml_export_name(m), "type": "message/rfc822", "blobId": m["blobId"]})),
        };
        let Some(file) = file else { return };
        let at = self.pointer;
        let id = id.to_string();
        let guard = self.reader.guard.clone();
        let done = move |sh: &mut Shell, cx: &mut Cx<'_, Msg>, folders: Result<(String, bool, Vec<(String, String, i32)>), String>| {
            if sh.view != RailItem::Mail || sh.reader.guard != guard || sh.menu.is_some() || sh.modal_open() { return; }
            match folders {
                Ok((account, draft, folders)) => {
                    let mut items = vec![Item::new(Pick::Do(Cmd::SaveFile(file.clone(), account.clone(), draft, None)), "My files").icon(icons::FOLDER)];
                    items.extend(folders.into_iter().take(250).map(|(folder, name, depth)| Item::new(
                        Pick::Do(Cmd::SaveFile(file.clone(), account.clone(), draft, Some(folder))),
                        format!("{}{}", "  ".repeat(depth.max(0) as usize), menu::escape_access(&name))).icon(icons::FOLDER)));
                    sh.status.clear();
                    sh.mail_menu_w(cx, at, vec![id], items, 230.0);
                }
                Err(e) => sh.status = format!("Could not read Files folders: {e}"),
            }
            cx.request_redraw_all();
        };
        if self.demo {
            done(self, cx, Ok(("demo".into(), false, vec![("projects".into(), "Projects".into(), 0)])));
        } else if let Session::Live { client, .. } = &self.session {
            let c = client.clone();
            self.status = "Loading Files folders…".into();
            std::thread::spawn(move || {
                let result = reader::load_files(&c);
                post::hop(move |sh, cx| if sh.is_live(&c) { done(sh, cx, result); });
            });
        }
    }

    pub(super) fn reader_save_file(&mut self, id: &str, file: Value, account: String, draft: bool, parent: Option<String>) {
        if !self.reader.guard.is_open(id) { return; }
        if self.demo { self.status = "Saved to Files (demo).".into(); return; }
        let Session::Live { client, .. } = &self.session else { return };
        // read through the message's own login and account, filed in the active login's Files
        let Some(from) = self.row_client(id) else { self.status = "Could not save to Files: that account is not connected.".into(); return };
        let c = client.clone();
        self.status = "Saving to Files…".into();
        std::thread::spawn(move || {
            let res = reader::save_to_files(&c, &from, &file, (&account, draft), parent.as_deref());
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                if res.is_ok() { sh.files_load(true); }
                sh.status = match res { Ok(()) => "Saved to Files.".into(), Err(e) => format!("Could not save to Files: {e}") };
                cx.request_redraw_all();
            });
        });
    }

    pub(super) fn can_reader_files(&self) -> bool {
        self.demo || matches!(&self.session, Session::Live { client, .. } if client.has("urn:ietf:params:jmap:filenode"))
    }

    fn rules_subject(&self, id: &str) -> Option<quick_rules::Subject> {
        if !self.reader.is_ready() || !self.reader.guard.is_open(id) || !self.draft_is_ours(id) { return None; }
        let subject = if self.demo {
            quick_rules::subject_of(self.rx.msg.as_ref()?, &self.me())
        } else {
            reader::rule_subject()?
        };
        (!subject.senders.is_empty()).then_some(subject)
    }

    pub(super) fn reader_rules(&mut self, cx: &mut Cx<'_, Msg>, id: &str, folders_for: Option<&str>) {
        use quick_rules::Preset;
        let Some(subject) = self.rules_subject(id) else { self.status = "No rules are available for this sender.".into(); return; };
        let apply = |p| Pick::Do(Cmd::SaveRule(quick_rules::preset_rule(&p, &subject, &quick_rules::new_id())));
        let items = if let Some(kind) = folders_for {
            let folders = reader::folder_rows();
            folders.iter().filter(|(key, _, _, role)| !key.is_empty() && !matches!(role.as_str(), "trash" | "junk" | "drafts" | "sent"))
                .map(|(key, name, _, _)| {
                    let path = quick_rules::sieve_path(&folders, key);
                    let folder = quick_rules::Folder { id: key.clone(), path: path.clone(), name: name.clone() };
                    let preset = match kind { "domain" => Preset::MoveDomain(folder), "list" => Preset::MoveList(folder), _ => Preset::MoveSender(folder) };
                    Item::new(apply(preset), menu::escape_access(&path)).icon(icons::FOLDER)
                }).collect()
        } else {
            let mut items = vec![
                Item::new(Pick::Do(Cmd::RuleFolders("sender")), "Always move from sender…").icon(icons::MOVE_TO),
                Item::new(apply(Preset::MarkRead), "Always mark as read").icon(icons::UNREAD),
            ];
            if subject.domain.is_some() { items.push(Item::new(Pick::Do(Cmd::RuleFolders("domain")), "Always move from sender’s domain…").icon(icons::MOVE_TO)); }
            if subject.list_id.is_some() { items.push(Item::new(Pick::Do(Cmd::RuleFolders("list")), "Always move this mailing list…").icon(icons::MOVE_TO)); }
            items.extend(crate::tags::defs().into_iter().map(|t| {
                let label = menu::escape_access(&format!("Always tag with {}", t.label));
                Item::new(apply(Preset::Tag { id: t.id, name: t.label }), label).icon(icons::TAG)
            }));
            items
        };
        self.mail_menu_w(cx, self.pointer, vec![id.into()], items, 265.0);
    }

    pub(super) fn ask_block_sender(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let Some(subject) = self.rules_subject(id) else { self.status = "No rules are available for this sender.".into(); return; };
        let Some(junk) = reader::junk_folder() else { self.status = "No Junk folder is available.".into(); return; };
        let rule = quick_rules::preset_rule(&quick_rules::Preset::Block(junk), &subject, &quick_rules::new_id());
        self.ask_open(Ask::BlockSender { id: id.into(), sender: quick_rules::sender_name(&subject), rule });
        cx.request_redraw_all();
    }

    pub(super) fn save_reader_rule(&mut self, cx: &mut Cx<'_, Msg>, id: &str, rule: Value) {
        if self.rules_subject(id).is_none() { return; }
        if self.demo { self.status = format!("Rule saved (demo): {}", rule["name"].as_str().unwrap_or_default()); return; }
        let Session::Live { client, .. } = &self.session else { return };
        let c = client.clone();
        self.status = "Saving rule…".into();
        super::settings_view::server_queue(Box::new(move || {
            let res = quick_rules::save(&c, &rule);
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                sh.status = res.unwrap_or_else(|e| format!("Could not save the rule: {e}"));
                sh.settings_server_load();
                cx.request_redraw_all();
            });
        }));
        cx.request_redraw_all();
    }

    pub(super) fn add_message_sender(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let Some(m) = self.rx.msg.as_ref().filter(|_| self.reader.is_ready() && self.reader.guard.is_open(id)) else { return };
        let sender = &m["from"][0];
        let Some(address) = sender["email"].as_str().filter(|e| reader::valid_email(e)) else { return };
        let name = sender["name"].as_str().unwrap_or_default().to_string();
        self.add_sender_contact(cx, name, address.into());
    }

    pub(super) fn add_sender_contact(&mut self, cx: &mut Cx<'_, Msg>, name: String, address: String) {
        if self.contacts.page.as_ref().is_some_and(|p| p.editing()) {
            self.ask_open(Ask::ReplaceContact { name, address });
        } else {
            self.open_sender_contact(&name, &address);
        }
        cx.request_redraw_all();
    }

    pub(super) fn open_sender_contact(&mut self, name: &str, address: &str) {
        self.open_contacts();
        if let Some(page) = self.contacts.page.as_mut() { page.start_new_for(name, address); }
    }
}
