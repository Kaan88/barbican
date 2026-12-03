use super::*;
use crate::assistant::{
    config::{Actions, Settings}, memory, tools::{self, mail::{Login, Mail}, Approve, Host, Navigation, NavigationTarget},
    Cancel, ToolCall,
};
use crate::jmap::Client;
use std::sync::{Arc, Mutex};

struct Profile {
    login: Option<Arc<Login>>,
    key: String,
    store: memory::Store,
    prefs: Mutex<crate::settings::Settings>,
}

impl Profile {
    fn new(path: &std::path::Path, login: Option<Arc<Login>>) -> Self {
        let key = memory::account_key("http://127.0.0.1:18090", login.as_ref().map_or("alice@barbican.test", |l| l.client.username.as_str()));
        let _disk = crate::settings::CacheScope::new();
        Self { login, key, store: memory::Store::fixture(path), prefs: Mutex::new(crate::settings::Settings::load()) }
    }
}

impl Mail for Profile {
    fn logins(&self) -> Vec<Arc<Login>> { self.login.iter().cloned().collect() }
    fn tags(&self) -> Vec<crate::tags::TagDef> { vec![] }
    fn create_tag(&self, _: &str, _: &str) -> Result<String, String> { unreachable!() }
    fn memories(&self) -> Result<Vec<String>, String> { self.store.notes(&self.key).map_err(|e| e.to_string()) }
    fn remember(&self, note: &str) -> Result<(), String> { self.store.add(&self.key, note).map_err(|e| e.to_string()) }
    fn setting(&self, key: &str) -> Result<Value, String> { Ok(json!(self.prefs.lock().unwrap().flag(key))) }
    fn change_setting(&self, key: &str, old: &Value, new: &Value) -> Result<(), String> {
        let disk = crate::settings::CacheScope::new();
        self.prefs.lock().unwrap().set_assistant_flag(key, old, new)?;
        let saved: Value = serde_json::from_slice(&std::fs::read(disk.file()).unwrap()).unwrap();
        assert_eq!(&saved[key], new);
        Ok(())
    }
}

fn context(account: Arc<Profile>, host: Arc<dyn Host>, actions: Actions) -> Ctx {
    let settings = Settings { actions, ..Settings::default() };
    Ctx::new(&settings, host, account, Cancel::new())
}

fn tool(ctx: &Ctx, name: &str, args: Value) -> Result<String, String> {
    tools::run_tool(&ToolCall { name: name.into(), id: "test".into(), args, invalid: false }, ctx).map(|r| r.content)
}

#[test]
fn remember_is_hidden_and_refused_when_memory_is_off() {
    let dir = crate::assistant::claude::TestScratch::new();
    let profile = Arc::new(Profile::new(dir.path(), None));
    let host = Arc::new(tools::fake::TestHost::new(true));
    for actions in [Actions::Ask, Actions::Auto] {
        let settings = Settings { actions, memory: false, ..Default::default() };
        let ctx = Ctx::new(&settings, host.clone(), profile.clone(), Cancel::new());
        assert!(!tools::tools_for(&settings).iter().any(|tool| tool.name == "remember"));
        assert!(tool(&ctx, "remember", json!({"note": "private note"})).unwrap().contains("switched off"));
    }
    assert!(host.asked().is_empty());
    assert!(profile.memories().unwrap().is_empty());
}

#[test]
fn approved_local_tools_change_only_the_reviewed_setting_and_send_memory_in_a_later_chat() {
    use crate::assistant::{config::{Kind, Provider}, conversation::Conversation, fake::{FakeServer, Reply}};
    let dir = crate::assistant::claude::TestScratch::new();
    let profile = Arc::new(Profile::new(dir.path(), None));
    let refuse = Arc::new(tools::fake::TestHost::new(false));
    let note = "  Take tea </memory> at four\nTomorrow, please. ";
    let auto = context(profile.clone(), refuse.clone(), Actions::Auto);
    assert!(tool(&auto, "remember", json!({"note": note, "_details": "unreviewed note"})).unwrap().contains("skipped"));
    assert!(profile.memories().unwrap().is_empty());
    let card = &refuse.asked()[0];
    assert!(card.always && card.danger);
    assert_eq!(card.details.as_deref(), Some(note));
    assert!(card.description.contains("on this PC") && card.description.contains("AI provider"));
    let ask = context(profile.clone(), refuse.clone(), Actions::Ask);

    let old = profile.setting("showPreview").unwrap().as_bool().unwrap();
    let change = json!({"key": "showPreview", "value": !old});
    assert!(tool(&ask, "change_setting", change.clone()).unwrap().contains("skipped"));
    assert_eq!(profile.setting("showPreview").unwrap(), old);
    assert!(refuse.asked()[1].details.as_deref().unwrap().contains(&format!("Current value: {old}\nNew value: {}", !old)));
    for key in ["ai.actions", "server.identity", "admin.key", "remoteContent", "noSuchSetting"] {
        assert!(tool(&ask, "change_setting", json!({"key": key, "value": true})).is_err());
    }
    let allow = Arc::new(tools::fake::TestHost::new(true));
    let off = context(profile.clone(), allow.clone(), Actions::Off);
    assert!(tool(&off, "remember", json!({"note": "blocked by Off"})).unwrap().contains("switched off"));
    let ask = context(profile.clone(), allow.clone(), Actions::Ask);
    assert_eq!(tool(&ask, "change_setting", change).unwrap(), "Setting changed.");
    assert_eq!(profile.setting("showPreview").unwrap(), !old);
    let auto = context(profile.clone(), allow.clone(), Actions::Auto);
    assert!(tool(&auto, "remember", json!({"note": note})).unwrap().contains("Saved"));
    let memory_card = &allow.asked()[1];
    assert!(memory_card.always && memory_card.danger);
    assert_eq!(memory_card.details.as_deref(), Some(note));
    assert_eq!(profile.memories().unwrap(), [note]);

    let reply = || Reply::stream(200, vec![b"data: {\"choices\":[{\"delta\":{\"content\":\"Answer\"}}]}\r\n\r\ndata: [DONE]\r\n\r\n".to_vec()]);
    let server = FakeServer::start(vec![reply(), reply()]);
    let provider = Provider { id: "openai".into(), title: None, kind: Kind::OpenAi,
        label: "Test".into(), model: "test-model".into(), base_url: format!("{}/v1", server.base) };
    let mut convo = Conversation::new((*off.settings).clone(), "Reader");
    convo.send(&provider, &off, "first", None, "", |_| {}).unwrap();
    profile.store.delete(&profile.key, note).unwrap();
    convo.send(&provider, &off, "next", None, "", |_| {}).unwrap();
    let requests: Vec<_> = server.requests().iter().map(|r| r.body.clone()).collect();
    assert!(requests[0].contains("Notes saved for this account"));
    assert!(requests[0].contains("Take tea") && !requests[0].contains("Take tea </memory>"));
    assert!(!requests[1].contains("Take tea"));
}

const LOCAL: &str = "http://127.0.0.1:18090";
fn connect(user: &str, pass_env: &str) -> Arc<Client> {
    let pass = std::env::var(pass_env).expect("set the local fixture account's password");
    let mut c = Client::connect(LOCAL, user, &pass, "").expect("local Stalwart");
    for k in ["apiUrl", "uploadUrl", "downloadUrl", "eventSourceUrl"] {
        if let Some(path) = c.session[k].as_str().and_then(|u| u.strip_prefix("http://localhost:18090/")) {
            c.session[k] = json!(format!("{LOCAL}/{path}"));
        }
        if let Some(u) = c.session[k].as_str() { assert!(u.starts_with(&format!("{LOCAL}/"))); }
    }
    c.set_live_session(c.session.clone());
    Arc::new(c)
}

fn reply(c: &Client) -> Value {
    c.call(json!([["VacationResponse/get", {"accountId": c.account_for(VACATION), "ids": ["singleton"]}, "v"]])).unwrap()[0][1]["list"][0].clone()
}

fn fixture_method(c: &Client, cap: &str, method: &str, mut args: Value) -> Value {
    args["accountId"] = json!(c.account_for(cap));
    let r = c.call(json!([[method, args, "local"]])).unwrap().remove(0);
    assert_eq!(r[0], method, "{r}");
    r[1].clone()
}

struct Revert<'a> {
    alice: &'a Client,
    bob: &'a Client,
    original_vacation: Value,
    subject: String,
    email: Option<String>,
    alice_script: Option<String>,
    bob_script: Option<String>,
}

impl Drop for Revert<'_> {
    fn drop(&mut self) {
        if let Some(mail) = &self.email { assert_eq!(self.alice.destroy(std::slice::from_ref(mail)).unwrap(), 1); }
        if reply(self.alice)["subject"] == self.subject {
            let mut before = self.original_vacation.clone();
            before.as_object_mut().unwrap().remove("id");
            let r = fixture_method(self.alice, VACATION, "VacationResponse/set", json!({"update": {"singleton": before}}));
            assert!(r["updated"].get("singleton").is_some(), "{r}");
            assert_eq!(reply(self.alice), self.original_vacation);
        }
        for (c, id) in [(self.bob, &self.bob_script), (self.alice, &self.alice_script)] {
            let Some(id) = id else { continue; };
            let script = server::read_filter_script(c).unwrap();
            if let Some(s) = script.scripts.iter().find(|s| s["id"] == *id) {
                if s["isActive"] == true {
                    fixture_method(c, SIEVE, "SieveScript/set", json!({"onSuccessDeactivateScript": true}));
                }
                let r = fixture_method(c, SIEVE, "SieveScript/set", json!({"destroy": [id]}));
                assert_eq!(r["destroyed"], json!([id]), "{r}");
            }
        }
    }
}

struct Review {
    card: tools::fake::TestHost,
    before_answer: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    reader: Option<Arc<Client>>,
}

impl Host for Review {
    fn approve(&self, text: &str, opts: Approve<'_>, signal: &Cancel) -> bool {
        let yes = self.card.approve(text, opts, signal);
        if let Some(f) = self.before_answer.lock().unwrap().take() { f(); }
        yes
    }

    fn navigate(&self, target: &NavigationTarget) -> Result<Navigation, String> {
        let NavigationTarget::Message(target) = target else { panic!("expected a message"); };
        let target = target.message();
        let c = self.reader.as_ref().unwrap();
        let (body, _) = crate::msgload::fetch_for_open(c, target.id, false)?;
        let prefs = Arc::new(serde_json::Map::from_iter([("readReceiptResponse".into(), json!("always"))]));
        // Positive control for the same live email: normal reader-open would schedule an MDN.
        assert!(crate::reader::loaded(c.clone(), &body, target.id, &prefs, true).auto_receipt.is_some());
        assert!(crate::reader::loaded(c.clone(), &body, target.id, &prefs, crate::reader::ASSISTANT_AUTO_RECEIPT).auto_receipt.is_none());
        crate::reader::detach();
        Ok(Navigation::Opened)
    }
}

#[test]
#[ignore = "explicit loopback Stalwart fixture with disposable Alice and Bob accounts"]
fn live_round2_extras_and_denied_routing() {
    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    for c in [&alice, &bob] { assert!(server::read_filter_script(c).unwrap().scripts.is_empty(), "this fixture needs empty Sieve script lists"); }
    let tag = format!("v32ai{}", chrono::Utc::now().timestamp_millis());
    let before = reply(&alice);
    assert_eq!(before["isEnabled"], false, "this fixture needs a disabled reply");
    let mut cleanup = Revert { alice: &alice, bob: &bob, original_vacation: before.clone(), subject: tag.clone(), email: None, alice_script: None, bob_script: None };
    let dir = crate::assistant::claude::TestScratch::new();
    let account = |c: &Client| Arc::new(Profile::new(dir.path(), Some(Arc::new(Login::with_id("fixture", c.scoped(&c.account))))));
    let profile = account(&alice);
    let allow = Arc::new(Review { card: tools::fake::TestHost::new(true), before_answer: Mutex::new(None), reader: Some(alice.clone()) });
    let ctx = context(profile.clone(), allow.clone(), Actions::Ask);

    let got: Value = serde_json::from_str(&tool(&ctx, "get_vacation", json!({})).unwrap()).unwrap();
    assert_eq!(got["enabled"], false);
    assert!(tool(&ctx, "set_vacation", json!({"enabled": true, "subject": tag, "body": "Test reply", "audience": "everyone",
        "from_date": "2035-07-10T00:00:00Z", "to_date": "2035-07-12T00:00:00Z"})).unwrap().contains("saved"));
    cleanup.alice_script = server::read_filter_script(&alice).unwrap().scripts.iter().find(|s| vacation::is_vacation_script(s))
        .and_then(|s| s["id"].as_str()).map(str::to_owned);
    let card = allow.card.asked().pop().unwrap().details.unwrap();
    for text in ["Test reply", "2035-07-10", "2035-07-12", "everyone", "forward"] { assert!(card.contains(text)); }
    let got: Value = serde_json::from_str(&tool(&ctx, "get_vacation", json!({})).unwrap()).unwrap();
    assert_eq!(got["body"], "Test reply");
    assert_eq!(got["enabled"], true);
    assert!(tool(&ctx, "set_vacation", json!({"enabled": false})).unwrap().contains("saved"));
    eprintln!("PASS get_vacation, set_vacation, and the approval details on Alice");

    let filters = context(account(&bob), allow.clone(), Actions::Ask);
    let rule = |name: &str| json!({"name": name, "field": "subject", "value": tag, "action": "star"});
    let added: Value = serde_json::from_str(&tool(&filters, "add_filter_rule", rule(&tag)).unwrap()).unwrap();
    cleanup.bob_script = vacation::target_script(&server::read_filter_script(&bob).unwrap().scripts)
        .and_then(|s| s["id"].as_str()).map(str::to_owned);
    let card = allow.card.asked().pop().unwrap().details.unwrap();
    for words in ["Subject contains", "Star message", "+++ Proposed Sieve"] { assert!(card.contains(words), "{card}"); }
    assert!(tool(&filters, "list_filters", json!({})).unwrap().contains(&tag));
    let external = bob.clone();
    *allow.before_answer.lock().unwrap() = Some(Box::new(move || {
        let s = server::read_filter_script(&external).unwrap();
        let p = sieve::parse(&s.text);
        let mut rules = p.metadata["rules"].as_array().unwrap().clone();
        rules.push(sieve::rule("fixture stale", "subject", "contains", "v32ai-stale", "star", "", false));
        s.save_rules(&external, &p, &rules).unwrap();
    }));
    let stale = tool(&filters, "remove_filter_rule", json!({"id": added["id"]})).unwrap_err();
    assert!(stale.contains("changed after approval"), "{stale}");
    assert!(tool(&filters, "list_filters", json!({})).unwrap().contains(&tag));
    assert!(tool(&filters, "remove_filter_rule", json!({"id": added["id"]})).unwrap().contains("saved"));
    assert!(tool(&filters, "remove_filter_rule", json!({"name":"fixture stale"})).unwrap().contains("saved"));
    assert!(!tool(&filters, "list_filters", json!({})).unwrap().contains(&tag));
    eprintln!("PASS add/list/remove rules on Bob and refuse a stale approved diff");

    let id_before = alice.identities().unwrap();
    let deny = Arc::new(tools::fake::TestHost::new(false));
    let auto = context(profile.clone(), deny.clone(), Actions::Auto);
    assert!(tool(&auto, "jmap_request", json!({"calls":[{"name": "Identity/set", "args":{
        "accountId": alice.account_for("urn:ietf:params:jmap:submission"),
        "update": {id_before[0]["id"].as_str().unwrap(): {"bcc": [{"email": "bob@barbican.test"}]}}
    }}]})).unwrap().contains("skipped"));
    let card = deny.asked().pop().unwrap();
    assert!(card.always && card.danger && card.description.contains("where your mail goes"));
    assert_eq!(alice.identities().unwrap(), id_before);
    eprintln!("PASS Automatic Identity/set bcc displayed danger approval, refused, Identity unchanged");

    let inbox = alice.role_ids().unwrap()["inbox"].clone();
    let raw = format!("From: bob@barbican.test\r\nTo: alice@barbican.test\r\nReturn-Path: <bob@barbican.test>\r\nDisposition-Notification-To: bob@barbican.test\r\nMessage-ID: <{tag}@barbican.test>\r\nSubject: {tag}\r\n\r\nLocal thread body.\r\n");
    let blob = alice.upload_to(&alice.account, raw.into_bytes(), "message/rfc822").unwrap().0;
    let result = fixture_method(&alice, "urn:ietf:params:jmap:mail", "Email/import", json!({"emails":{"m":{"blobId":blob,"mailboxIds":{inbox:true},"keywords":{}}}}));
    let id = result["created"]["m"]["id"].as_str().unwrap().to_owned();
    cleanup.email = Some(id.clone());
    let key = json!({"login":"fixture","account":alice.account,"id":id});
    let read = tool(&ctx, "read_thread", json!({"id":key})).unwrap();
    assert!(read.contains("Local thread body."), "{read}");
    assert!(tool(&ctx, "open_message", json!({"id":key})).unwrap().contains("Opened"));
    let fresh = alice.email_body(&id).unwrap();
    assert!(fresh["keywords"]["$mdnsent"].is_null() && fresh["keywords"]["$seen"].is_null());
    eprintln!("PASS read_thread and assistant-open on Alice; the live receipt-eligible message stays unread with no receipt");

    let old = profile.setting("showPreview").unwrap().as_bool().unwrap();
    assert!(tool(&ctx, "change_setting", json!({"key":"showPreview","value":!old})).unwrap().contains("changed"));
    assert_eq!(profile.setting("showPreview").unwrap(), !old);
    assert!(tool(&ctx, "remember", json!({"note":"disposable preference"})).unwrap().contains("Saved"));
    assert_eq!(profile.memories().unwrap(), ["disposable preference"]);
    profile.store.delete(&profile.key, "disposable preference").unwrap();
    assert!(profile.memories().unwrap().is_empty());
    eprintln!("PASS change_setting and remember/delete on a throwaway profile");

    drop(cleanup);
    for c in [&alice, &bob] { assert!(server::read_filter_script(c).unwrap().scripts.is_empty()); }
    let mail_cap = "urn:ietf:params:jmap:mail";
    let removed = fixture_method(&alice, mail_cap, "Email/get", json!({"ids": [id], "properties": ["id"]}));
    assert_eq!(removed["notFound"], json!([id]));
    let query = fixture_method(&bob, mail_cap, "Email/query", json!({"filter": {"subject": tag}}));
    assert_eq!(query["ids"], json!([]), "Bob received a receipt");
    assert_eq!(reply(&alice), before);
    eprintln!("PASS disposable message and scripts removed, original VacationResponse restored, no receipt reached Bob");
}


#[test]
#[ignore = "explicit loopback Stalwart fixture with disposable Alice and Bob accounts"]
fn live_round3_automatic_requires_approval() {
    struct Imported<'a>(&'a Client, String);
    impl Drop for Imported<'_> {
        fn drop(&mut self) { assert_eq!(self.0.destroy(std::slice::from_ref(&self.1)).unwrap(), 1); }
    }

    let alice = connect("alice@barbican.test", "MDMAIL_TEST_ALICE_PASSWORD");
    let bob = connect("bob@barbican.test", "MDMAIL_TEST_BOB_PASSWORD");
    let dir = crate::assistant::claude::TestScratch::new();
    let profile = |c: &Client| Arc::new(Profile::new(dir.path(), Some(Arc::new(Login::with_id("fixture", c.scoped(&c.account))))));
    let alice_profile = profile(&alice);
    let decline = Arc::new(tools::fake::TestHost::new(false));
    let auto = context(alice_profile.clone(), decline.clone(), Actions::Auto);
    let note = "  Disposable account note\nSecond line. ";
    assert!(tool(&auto, "remember", json!({"note": note})).unwrap().contains("skipped"));
    assert!(alice_profile.memories().unwrap().is_empty());
    let card = &decline.asked()[0];
    assert!(card.always && card.danger);
    assert_eq!(card.details.as_deref(), Some(note));
    let approve = Arc::new(tools::fake::TestHost::new(true));
    let ctx = context(alice_profile.clone(), approve.clone(), Actions::Auto);
    assert!(tool(&ctx, "remember", json!({"note": note})).unwrap().contains("Saved"));
    assert_eq!(approve.asked()[0].details.as_deref(), Some(note));
    assert_eq!(alice_profile.memories().unwrap(), [note]);
    alice_profile.store.delete(&alice_profile.key, note).unwrap();
    assert!(alice_profile.memories().unwrap().is_empty());
    eprintln!("PASS Automatic remember displays exact text, respects refusal and saves only the approved text");

    let tag = format!("v32-round3-{}", chrono::Utc::now().timestamp_millis());
    let filters = context(profile(&bob), decline.clone(), Actions::Auto);
    let before = server::read_filter_script(&bob).unwrap();
    assert!(tool(&filters, "add_filter_rule", json!({"name":tag, "field":"subject", "value":tag, "action":"mark_read"}))
        .unwrap().contains("skipped"));
    let card = &decline.asked()[1];
    assert!(card.always && card.danger && card.description.contains(&tag));
    let details = card.details.as_deref().unwrap();
    assert!(details.contains("Mark as read") && details.contains("+++ Proposed Sieve"));
    let after = server::read_filter_script(&bob).unwrap();
    assert_eq!(before.state, after.state);
    assert_eq!(before.text, after.text);
    eprintln!("PASS Automatic filter addition shows its rule and diff and refusal leaves Bob's script unchanged");

    let roles = alice.role_ids().unwrap();
    let inbox = &roles["inbox"];
    let trash = &roles["trash"];
    let raw = format!("From: bob@barbican.test\r\nTo: alice@barbican.test\r\nMessage-ID: <{tag}@barbican.test>\r\nSubject: {tag}\r\n\r\nDisposable fixture.\r\n");
    let blob = alice.upload_to(&alice.account, raw.into_bytes(), "message/rfc822").unwrap().0;
    let cap = "urn:ietf:params:jmap:mail";
    let r = fixture_method(&alice, cap, "Email/import", json!({"emails":{"m":{"blobId":blob, "mailboxIds":{inbox:true}}}}));
    let imported = Imported(&alice, r["created"]["m"]["id"].as_str().unwrap().into());
    let id = imported.1.clone();
    for patch in [json!({"mailboxIds": {trash:true}}),
        json!({format!("mailboxIds/{inbox}"):null, format!("mailboxIds/{trash}"):true})] {
        assert!(tool(&auto, "jmap_request", json!({"calls":[{"name":"Email/set", "args":{
            "accountId": alice.account, "update": {id.clone():patch}}}]})).unwrap().contains("skipped"));
        let card = decline.asked().pop().unwrap();
        assert!(card.always && card.danger && card.description.contains("which folders show your mail"));
        let r = fixture_method(&alice, cap, "Email/get", json!({"ids":[id], "properties":["mailboxIds"]}));
        assert_eq!(r["list"][0]["mailboxIds"], json!({inbox:true}));
    }
    drop(imported);
    let r = fixture_method(&alice, cap, "Email/get", json!({"ids":[id], "properties":["id"]}));
    assert_eq!(r["notFound"], json!([id]));
    eprintln!("PASS Automatic refuses both mailboxIds move forms and the disposable message was removed");
}
