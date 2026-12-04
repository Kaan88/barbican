use super::{fake, run_tool, Approve, Ctx, Host, Navigation, NavigationTarget, Risk};
use crate::assistant::{config::{Actions, Settings}, Cancel, ToolCall};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

fn call(ctx: &Ctx, name: &str, args: Value) -> String {
    run_tool(&ToolCall { id: "test".into(), name: name.into(), args, invalid: false }, ctx).unwrap().content
}

fn context(s: &fake::Store, actions: Actions, host: Arc<dyn Host>) -> Ctx {
    let mut settings = Settings::default();
    settings.actions = actions;
    Ctx::new(&settings, host, Arc::new(fake::mail(s, vec![])), Cancel::new())
}

#[test]
fn jmap_classification_and_no_approval_no_write() {
    use super::jmap::jmap_risk;
    assert_eq!(super::all().len(), 51);
    for (method, args, risk) in [
        ("Mailbox/get", json!({}), Risk::Read),
        ("Email/changes", json!({}), Risk::Read),
        ("Core/echo", json!({}), Risk::Read),
        ("Mailbox/set", json!({"update": {}, "destroy": []}), Risk::Change),
        ("Email/set", json!({"destroy": ["M1"]}), Risk::Confirm),
        ("Email/set", json!({"#destroy": {"resultOf": "q", "name": "Email/query", "path": "/ids"}}), Risk::Confirm),
        ("Email/copy", json!({"onSuccessDestroyOriginal": true}), Risk::Confirm),
        ("CalendarEvent/set", json!({"sendSchedulingMessages": true}), Risk::Confirm),
        ("Mailbox/set", json!({"onDestroyRemoveEmails": true}), Risk::Confirm),
        ("EmailSubmission/set", json!({}), Risk::Confirm),
        ("Email/import", json!({}), Risk::Confirm),
    ] {
        let args = json!({"calls": [{"name": method, "args": args}]});
        assert_eq!(jmap_risk(&args), risk, "{method}");
        let store = fake::store();
        let h = Arc::new(fake::TestHost::new(false));
        let ctx = context(&store, Actions::Ask, h.clone());
        if risk.is_action() {
            if args["calls"][0]["args"].get("#destroy").is_some() { continue; }
            assert!(call(&ctx, "jmap_request", args.clone()).contains("skipped"));
            assert_eq!(h.asked()[0].danger, risk == Risk::Confirm);
            assert!(store.requests().is_empty());
        }
        let ctx = context(&store, Actions::Off, h);
        if risk.is_action() {
            assert!(call(&ctx, "jmap_request", args).contains("switched off"));
            assert!(store.requests().is_empty());
        }
    }
}

#[test]
fn raw_requests_preserve_call_ids_references_and_method_responses() {
    let s = fake::store();
    let host = Arc::new(fake::TestHost::new(true));
    let ctx = context(&s, Actions::Ask, host.clone());
    let account: Value = serde_json::from_str(&call(&ctx, "jmap_accounts", json!({}))).unwrap();
    assert_eq!(account[0]["server"], "l1");
    assert_eq!(account[0]["jmapAccounts"][0]["id"], "a");
    assert_eq!(account[0]["emails"], json!(["ann@example.test"]));
    let reads = call(&ctx, "jmap_request", json!({"account": "l1", "calls": [
        {"name": "Core/echo", "callId": "q", "args": {"x": "test"}},
        {"name": "Mailbox/get", "args": {"accountId": "a", "#ids": {"resultOf": "q", "name": "Core/echo", "path": "/x"}}}
    ]}));
    let r: Value = serde_json::from_str(&reads).unwrap();
    assert_eq!(r["responses"][0], json!(["Core/echo", {"x": "test"}, "q"]));
    assert_eq!(s.calls("Mailbox/get").last().unwrap()["#ids"]["resultOf"], "q");
    assert!(host.asked().is_empty());
    call(&ctx, "jmap_request", json!({"account": "ann@example.test", "calls": [
        {"name": "EmailSubmission/set", "args": {"accountId": "a", "create": {"s": {"emailId": "M1"}}}}
    ]}));
    assert_eq!(host.asked()[0].confirm_label.as_deref(), Some("Send"));
    assert!(host.asked()[0].description.contains("SENDS") && host.asked()[0].always);
    assert_eq!(s.calls("EmailSubmission/set").len(), 1);
}

#[test]
fn upload_needs_approval_and_download_keeps_truncated_json_valid() {
    let store = fake::store().blob("large", &"\0".repeat(75_000));
    let h = Arc::new(fake::TestHost::new(false));
    let ctx = context(&store, Actions::Ask, h);
    assert!(call(&ctx, "jmap_upload", json!({"text": "skipped"})).contains("skipped"));
    assert!(store.calls("blob/upload").is_empty());
    let h = Arc::new(fake::TestHost::new(true));
    let ctx = context(&store, Actions::Ask, h);
    let upload: Value = serde_json::from_str(&call(&ctx, "jmap_upload", json!({"text": "test"}))).unwrap();
    let small: Value = serde_json::from_str(&call(&ctx, "jmap_download", json!({"blobId": upload["blobId"], "type": "text/plain"}))).unwrap();
    assert_eq!(small, json!({"text": "test", "size": 4, "truncated": false, "contentType": "text/plain"}));
    let big: Value = serde_json::from_str(&call(&ctx, "jmap_download", json!({"blobId": "large"}))).unwrap();
    assert_eq!(big["size"], 75_000);
    assert_eq!(big["truncated"], true);
}

#[derive(Default)]
struct Window(Mutex<Vec<String>>, bool);

impl Host for Window {
    fn approve(&self, _: &str, _: Approve<'_>, _: &Cancel) -> bool { panic!("a navigation tool never asks") }
    fn navigate(&self, target: &NavigationTarget) -> Result<Navigation, String> {
        if self.1 { return Ok(Navigation::Deferred); }
        let path = match target {
            NavigationTarget::Message(m) => format!("{}/{}/{}", m.login, m.account, m.id),
            NavigationTarget::Folder { login, account, id } => format!("{login}/{account}/{id}"),
            NavigationTarget::Contacts => "contacts".into(),
        };
        self.0.lock().unwrap().push(path);
        Ok(Navigation::Opened)
    }
}

#[test]
fn window_tools_call_only_the_host() {
    let s = fake::store();
    let h = Arc::new(Window::default());
    let c = context(&s, Actions::Off, h.clone());
    call(&c, "open_message", json!({"id": fake::message("M1"), "where": "window"}));
    call(&c, "show_folder", json!({"folder": "/Inbox/Clients"}));
    call(&c, "open_address_book", json!({}));
    assert_eq!(*h.0.lock().unwrap(), ["l1/a/M1", "l1/a/work", "contacts"]);
    assert!(s.calls("Email/set").is_empty());
}

#[test]
fn superseded_window_tools_return_links_without_performing_navigation() {
    let s = fake::store();
    let host = Arc::new(Window(Mutex::default(), true));
    let ctx = context(&s, Actions::Off, host.clone());
    let cases = [
        ("open_message", json!({"id": fake::message("M1")}), NavigationTarget::Message(super::mail::MessageId {
            login: "l1".into(), account: "a".into(), id: "M1".into(),
        }), "Open Lunch on Thursday"),
        ("show_folder", json!({"folder": "/Inbox/Clients"}), NavigationTarget::Folder {
            login: "l1".into(), account: "a".into(), id: "work".into(),
        }, "Open /Inbox/Clients"),
        ("open_address_book", json!({}), NavigationTarget::Contacts, "Open Contacts"),
    ];
    for (name, args, target, label) in cases {
        let call = ToolCall { id: "test".into(), name: name.into(), args, invalid: false };
        let result = run_tool(&call, &ctx).unwrap();
        assert!(!result.is_error);
        assert!(result.content.contains("Navigation was deferred"));
        assert_eq!(result.navigation, Some((target, label.into())));
    }
    assert!(host.0.lock().unwrap().is_empty());
    assert!(s.calls("Email/set").is_empty());
}

#[test]
fn routing_and_back_referenced_writes_require_danger_approval_in_automatic() {
    let reference = json!({"resultOf": "q", "name": "Core/echo", "path": "/value"});
    let body = format!("{} END OF REVIEWED PAYLOAD", "a".repeat(5000));
    for (name, args, routing) in [
        ("Identity/set", json!({"update": {"i": {"bcc": [{"email": "bob@barbican.test"}], "textSignature":body}}}), true),
        ("SieveScript/set", json!({"onSuccessActivateScript":"x"}), true),
        ("VacationResponse/set", json!({"update":{"singleton":{"isEnabled":true}}}), false),
        ("Mailbox/set", json!({"update":{"m":{"shareWith/r":{"mayRead":true}}}}), true),
        ("Mailbox/set", json!({"#update":reference}), true),
        ("Mailbox/set", json!({"update":{"m":{"#shareWith":reference}}}), true),
        ("PushSubscription/set", json!({"create":{"s":{"url":"https://invalid.test/"}}}), false),
        ("MailboxACL/set", json!({}), true),
        ("CalendarEvent/set", json!({"#sendSchedulingMessages": false}), false),
        ("CalendarEvent/set", json!({"sendSchedulingMessages": [1]}), false),
        ("EmailSubmission/set", json!({"#onSuccessDestroyEmail": false}), false),
    ] {
        let store = fake::store();
        let host = Arc::new(fake::TestHost::new(false));
        let ctx = context(&store, Actions::Auto, host.clone());
        assert!(call(&ctx, "jmap_request", json!({"calls": [{"name": name, "args": args, "callId":"shown"}],
            "using": ["urn:test:extra"]})).contains("skipped"), "{name}");
        let cards = host.asked();
        let card = &cards[0];
        assert!(card.always && card.danger, "{name}");
        if routing { assert!(card.description.contains("where your mail goes"), "{name}: {}", card.description); }
        if name == "Identity/set" {
            let details: Value = serde_json::from_str(card.details.as_deref().unwrap()).unwrap();
            assert_eq!(details["methodCalls"][0][2], "shown");
            assert_eq!(details["methodCalls"][0][1]["update"]["i"]["textSignature"], body);
            assert!(details["using"].as_array().unwrap().contains(&json!("urn:test:extra")));
        }
        assert!(store.requests().is_empty(), "{name}");
    }
    let store = fake::store();
    let host = Arc::new(fake::TestHost::new(false));
    let ctx = context(&store, Actions::Auto, host.clone());
    assert!(call(&ctx, "jmap_upload", json!({"text": r#"redirect "bob@barbican.test";"#,"type":"application/sieve"})).contains("skipped"));
    assert!(host.asked()[0].always && host.asked()[0].danger && store.requests().is_empty());
}


#[test]
fn automatic_requires_approval_for_folder_changes_and_case_varied_methods() {
    let reference = json!({"resultOf":"q", "name":"Core/echo", "path":"/value"});
    for (name, args) in [
        ("eMaIl/SeT", json!({"create":{"new":{"mailboxIds":{"destination":true}}}})),
        ("EMAIL/COPY", json!({"create":{"copy":{"id":"M1","mailboxIds":{"destination":true}}}})),
        ("Email/set", json!({"#create":reference})),
        ("Email/copy", json!({"#create":reference,"onSuccessDestroyOriginal":false})),
        ("Email/set", json!({"#create":null})),
        ("Email/copy", json!({"#create":{}})),
        ("EMAIL/SET", json!({"update":{"m":{"mailboxIds":{"destination":true}}}})),
        ("Email/set", json!({"update":{"m":{"mailboxIds/original":null, "mailboxIds/destination":true}}})),
        ("Email/set", json!({"update":{"m":{"#mailboxIds":reference}}})),
        ("Mailbox/set", json!({"update":{"b":{"parentId":null}}})),
        ("mAiLbOx/SeT", json!({"update":{"b":{"role":"junk"}}})),
        ("Mailbox/set", json!({"update":{"b":{"#parentId":reference}}})),
        ("Mailbox/set", json!({"update":{"b/parentId":null}})),
        ("Mailbox/set", json!({"update":{"b/role":"junk"}})),
        ("ParticipantIdentity/set", json!({"update":{"p":{"replyTo":"bob@barbican.test"}}})),
        ("emailSubmission/SET", json!({"create":{"s":{"emailId":"m"}}})),
        ("emaiL/IMPORT", json!({})),
        ("Email/DESTROY", json!({})),
    ] {
        let store = fake::store();
        let host = Arc::new(fake::TestHost::new(false));
        let ctx = context(&store, Actions::Auto, host.clone());
        let request = json!({"calls":[{"name":name, "args":args}]});
        assert_eq!(super::jmap::jmap_risk(&request), Risk::Confirm, "{name} {args}");
        assert!(call(&ctx, "jmap_request", request).contains("skipped"), "{name} {args}");
        let card = &host.asked()[0];
        assert!(card.always && card.danger);
        assert!(store.requests().is_empty());
    }
    for name in ["EMAIL/GET", "Mailbox/QUERYCHANGES", "ParticipantIdentity/GET", "CalendarEvent/GETAvailability"] {
        assert_eq!(super::jmap::jmap_risk(&json!({"calls":[{"name":name}]})), Risk::Read);
    }
    for name in ["Email/set", "Email/copy"] {
        assert_eq!(super::jmap::jmap_risk(&json!({"calls":[{"name":name,"args":{"create":{}}}]})), Risk::Change);
    }
    for (name, patch) in [("Email/set", json!({"keywords/$seen":true})), ("Mailbox/set", json!({"name":"Renamed"}))] {
        assert_eq!(super::jmap::jmap_risk(&json!({"calls":[{"name":name,"args":{"update":{"id":patch}}}]})), Risk::Change);
    }
}

#[test]
fn raw_jmap_refuses_security_methods_before_dispatch_in_every_mode() {
    for actions in [Actions::Off, Actions::Ask, Actions::Auto] {
        let store = fake::store();
        let host = Arc::new(fake::TestHost::new(true));
        let ctx = context(&store, actions, host.clone());
        for name in ["x:AppPassword/query", "X:ApiKey/set", "x:AccountPassword/get", "x:TOTP/set",
            "x:OTP/get", "x:PublicKey/get", "x:AccountSettings/set", "x:FutureAccountMethod/get",
            "Credential/set", "Account/changePassword"] {
            let result = call(&ctx, "jmap_request", json!({"account":"must-not-look-up@example.test", "calls":[
                {"name":"Core/echo", "args":{"ok":true}}, {"name":name}
            ]}));
            assert!(result.contains("unavailable to the assistant"), "{name}: {result}");
        }
        assert!(host.asked().is_empty() && store.requests().is_empty());
    }
}

#[test]
fn raw_mask_delivery_and_unknown_writes_always_ask() {
    for (name, args) in [
        ("x:MaskedEmail/set", json!({"update":{"m":{"enable":false}}})),
        ("x:MaskedEmail/set", json!({"update":{"m":{"enabled":true}}})),
        ("x:MaskedEmail/set", json!({"destroy":["m"]})),
        ("EntirelyNew/set", json!({"update":{"id":{"custom":true}}})),
        ("Email/futureWrite", json!({})),
    ] {
        let store = fake::store();
        let host = Arc::new(fake::TestHost::new(false));
        let ctx = context(&store, Actions::Auto, host.clone());
        assert!(call(&ctx, "jmap_request", json!({"calls":[{"name":name, "args":args}]})).contains("skipped"));
        assert!(host.asked()[0].always && host.asked()[0].danger && store.requests().is_empty());
    }
}

#[test]
fn raw_results_drop_secret_fields_and_scrub_configured_keys() {
    let store = fake::store();
    let mut ctx = context(&store, Actions::Auto, Arc::new(fake::TestHost::new(true)));
    let settings = Arc::make_mut(&mut ctx.settings);
    settings.openai_key = "synthetic-key-90244".into();
    settings.anthropic_key = "another-key-13199".into();
    let result = call(&ctx, "jmap_request", json!({"calls":[{"name":"Core/echo", "args":{
        "password":"fake-password-01", "credentials":[{"value":"fake-secret-02"}],
        "nested":[{"refreshToken":"fake-token-03","private_key":"fake-private-04","otpAuth":"fake-otp-05",
            "sshKey":"fake-key-06", "keys":["fake-key-07"], "ordinary":"from synthetic-key-90244"}],
        "another-key-13199":"retained", "accountId":"a"
    }}]}));
    assert!(!result.contains("fake-") && !result.contains("synthetic-key-90244") && !result.contains("another-key-13199"));
    let r: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(r["responses"][0][1], json!({"nested":[{"ordinary":"from [redacted key]"}],
        "[redacted key]":"retained", "accountId":"a"}));
}

#[test]
fn raw_query_deletion_previews_and_pins_ids_and_refuses_a_changed_query() {
    let args = json!({"calls":[
        {"name":"Email/query","callId":"q","args":{"accountId":"a","limit":1}},
        {"name":"Email/set","args":{"accountId":"a","#destroy":{"resultOf":"q","name":"Email/query","path":"/ids"}}}
    ]});
    let store = fake::store();
    let read = store.emails("a").into_iter().max_by_key(|mail| mail["receivedAt"].as_str().unwrap_or_default().to_owned()).unwrap();
    struct ApproveAndInsert(fake::Store, String);
    impl Host for ApproveAndInsert {
        fn approve(&self, description: &str, opts: Approve<'_>, _: &Cancel) -> bool {
            assert!(description.contains("Delete 1 reviewed ID"));
            assert!(opts.details.unwrap().lines().take(4).any(|line| line.contains(&self.1)));
            assert!(self.0.calls("Email/set").is_empty());
            self.0.clone().email("a", fake::email("late", "inbox", "a@example.test", "b@example.test",
                "Late", "2026-11-30T11:00:00Z", "", &[]));
            true
        }
    }
    let newest = read["id"].as_str().unwrap().into();
    let ctx = context(&store, Actions::Auto, Arc::new(ApproveAndInsert(store.clone(), newest)));
    let response = run_tool(&ToolCall { id:"test".into(), name:"jmap_request".into(), args:args.clone(), invalid:false }, &ctx);
    assert!(response.unwrap_err().contains("targets changed"));
    assert!(store.calls("Email/set").is_empty());

    let host = Arc::new(fake::TestHost::new(true));
    let ctx = context(&store, Actions::Auto, host);
    call(&ctx, "jmap_request", args);
    let writes = store.calls("Email/set");
    assert_eq!(writes[0]["destroy"], json!(["late"]));
    assert!(writes[0].get("#destroy").is_none());
    assert_eq!(writes[0]["ifInState"], "s1");
}
