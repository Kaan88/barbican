use super::{fake, run_tool, Approve, Ctx, Host, Navigation, NavigationTarget};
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
}

#[test]
fn download_keeps_truncated_json_valid() {
    let store = fake::store().blob("large", &"\0".repeat(75_000)).blob("small", "test");
    let ctx = context(&store, Actions::Off, Arc::new(fake::TestHost::new(false)));
    let small: Value = serde_json::from_str(&call(&ctx, "jmap_download", json!({"blobId": "small", "type": "text/plain"}))).unwrap();
    assert_eq!(small, json!({"text": "test", "size": 4, "truncated": false, "contentType": "text/plain"}));
    let big: Value = serde_json::from_str(&call(&ctx, "jmap_download", json!({"blobId": "large", "type": "text/plain"}))).unwrap();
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
fn raw_results_drop_secret_fields_and_scrub_configured_keys() {
    let store = fake::store();
    let mut ctx = context(&store, Actions::Auto, Arc::new(fake::TestHost::new(true)));
    let settings = Arc::make_mut(&mut ctx.settings);
    settings.openai_key = "synthetic-key-90244".into();
    settings.anthropic_key = "az9".into();
    let result = call(&ctx, "jmap_request", json!({"calls":[{"name":"Core/echo", "args":{
        "password":"fake-password-01", "credentials":[{"value":"fake-secret-02"}],
        "nested":[{"refreshToken":"fake-token-03","private_key":"fake-private-04","otpAuth":"fake-otp-05",
            "sshKey":"fake-key-06", "keys":["fake-key-07"], "ssh_key":"fake-key-08", "SSH-KEY":"fake-key-09", "SSHK eYS":"fake-key-10", "ordinary":"from synthetic-key-90244"}],
        "account-az9":"retained", "verificationCode":"fake-code-11", "accountId":"a"
    }}]}));
    assert!(!result.contains("fake-") && !result.contains("synthetic-key-90244") && !result.contains("az9"));
    let r: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(r["responses"][0][1], json!({"nested":[{"ordinary":"from [redacted key]"}], "account-[redacted key]":"retained", "accountId":"a"}));
}

#[test]
fn raw_jmap_rejects_write_methods_and_arguments_before_any_dispatch() {
    for mode in [Actions::Auto, Actions::Ask, Actions::Off] {
        let store = fake::store();
        let host = Arc::new(fake::TestHost::new(true));
        let ctx = context(&store, mode, host.clone());
        for (name, args) in [
            ("Email/set", json!({})), ("Email/CoPy", json!({})), ("Email/import", json!({})),
            ("EmailSubmission/get", json!({})), ("Future/write", json!({})),
            ("x:MaskedEmail/set", json!({"create": {"new": {"enable":true}}})),
            ("Email/get", json!({"onSuccessDestroyEmail":false})),
            ("Email/get", json!({"#onSuccessUpdateEmail":{"path":"/ids"}})),
            ("Email/query", json!({"filter":{"on-success-update-email":null}})),
            ("Core/echo", json!({"dummy/Destroy":[]})),
        ] {
            let result = call(&ctx, "jmap_request", json!({"account":"must-not-be-resolved", "calls":[
                {"name":"Core/echo","args":{"value":"first"}}, {"name":name,"args":args}
            ]}));
            assert!(result.contains("read-only") && result.contains("named assistant tools"), "{name}: {result}");
        }
        assert!(super::find("jmap_upload").is_none());
        assert!(host.asked().is_empty() && store.requests().is_empty());
    }
}

#[test]
fn named_masked_address_creation_asks_even_in_automatic_mode() {
    let store = fake::store().object("a", "x:MaskedEmail", json!({"id":"existing"}));
    for approved in [false, true] {
        let host = Arc::new(fake::TestHost::new(approved));
        let ctx = context(&store, Actions::Auto, host.clone());
        let output = call(&ctx, "create_masked_address", json!({"website":" shop.example ", "description":" Shopping "}));
        let card = &host.asked()[0];
        assert!(card.always && card.description.starts_with("Create an enabled masked address on "));
        assert_eq!(card.details.as_deref(), Some("Website: shop.example\nDescription: Shopping"));
        assert_eq!(store.calls("x:MaskedEmail/set").len(), usize::from(approved));
        if approved { assert!(output.contains("Created masked address")); }
        else { assert!(output.contains("skipped")); }
    }
    assert_eq!(store.calls("x:MaskedEmail/set")[0]["create"]["new"],
        json!({"enable":true, "description":"Shopping", "forDomain":"shop.example"}));
}

#[test]
fn download_scrubs_structured_secrets_and_configured_keys_before_truncation() {
    let small = json!({"a":{"private_key":"fake-attachment-private-key", "verificationCode":"fake-verification"},
        "account-az9":"visible az9"});
    let mut large = small.clone();
    large["z"] = json!("x".repeat(75_000));
    let large = large.to_string();
    let store = fake::store().blob("download-json", &small.to_string()).blob("large-json", &large);
    let mut ctx = context(&store, Actions::Auto, Arc::new(fake::TestHost::new(false)));
    Arc::make_mut(&mut ctx.settings).openai_key = "az9".into();
    let raw = call(&ctx, "jmap_download", json!({"blobId":"download-json", "type":"application/json"}));
    let result: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(result["truncated"], false);
    let text: Value = serde_json::from_str(result["text"].as_str().unwrap()).unwrap();
    assert_eq!(text, json!({"a":{}, "account-[redacted key]":"visible [redacted key]"}));
    let raw = call(&ctx, "jmap_download", json!({"blobId":"large-json", "type":"application/json"}));
    let result: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(result["size"], large.len());
    assert_eq!(result["truncated"], true);
    let text = result["text"].as_str().unwrap();
    assert!(text.starts_with(r#"{"a":{},"#) && text.contains(r#""z":"xxx"#), "{text}");
    assert!(!text.contains("fake-") && !text.contains("az9"));
}

#[test]
fn raw_jmap_refuses_push_subscriptions_and_sensitive_result_paths_before_dispatch() {
    let store = fake::store();
    let ctx = context(&store, Actions::Auto, Arc::new(fake::TestHost::new(false)));
    let denied = call(&ctx, "jmap_request", json!({"calls":[{"name":"PushSubscription/get"}]}));
    assert!(denied.contains("Push subscription details"));
    for path in ["/verificationCode", "/list/*/verifiCATION-code", "/list/0/private_key", "/keys", "/map~1accessToken"] {
        let denied = call(&ctx, "jmap_request", json!({"calls":[
            {"name":"Email/get", "callId":"q"},
            {"name":"Mailbox/get", "args":{"#ids":{"resultOf":"q", "name":"Email/get", "path":path}}}
        ]}));
        assert!(denied.contains("result references cannot select"), "{path}: {denied}");
    }
    assert!(store.requests().is_empty());
}

#[test]
fn raw_jmap_rejects_blob_body_access_before_dispatch() {
    let store = fake::store();
    let ctx = context(&store, Actions::Auto, Arc::new(fake::TestHost::new(false)));
    for (name, args) in [
        ("Blob/get", json!({"ids":["b2"]})),
        ("vendor.BLOB/get", json!({})),
        ("Email/parse", json!({"blobIds":["b2"]})),
        ("SieveScript/get", json!({})),
        ("Email/get", json!({"fetchAllBodyValues":true})),
        ("Email/get", json!({"properties":["id","bodyValues"]})),
        ("Email/get", json!({"#properties":{"resultOf":"q","name":"Core/echo","path":"/properties"}})),
    ] {
        let result = call(&ctx, "jmap_request", json!({"calls":[
            {"name":"Core/echo", "callId":"q", "args":{"properties":["bodyValues"]}}, {"name":name, "args":args}
        ]}));
        assert!(result.contains("cannot read blob bodies") && result.contains("jmap_download"), "{result}");
    }
    assert!(store.requests().is_empty());
    let result = call(&ctx, "jmap_request", json!({"calls":[{"name":"Email/get","args":{"accountId":"a","ids":["M2"],"properties":["id","blobId"]}}]}));
    assert!(result.contains("blobId"), "{result}");
}

#[test]
fn sensitive_stems_are_scrubbed_in_data_and_refused_in_references() {
    let fields = ["private_key_pem", "PRIVATE_KEY_PKCS8", "privateKeyBase64", "privATE-KEY-Bytes", "usersecretV2",
        "PASSWORDHash", "legacy-passwd-value", "session-token-value", "actual_API_key_value", "apiKeyV4",
        "CredentialStoreId", "publicPEMBytes", "verify-verification_code_text"];
    let store = fake::store();
    let ctx = context(&store, Actions::Auto, Arc::new(fake::TestHost::new(false)));
    for field in fields {
        let output = call(&ctx, "jmap_request", json!({"calls":[
            {"name":"Core/echo","args":{"data":{"safe":"visible", (field):"raw-secret-fixture"}}}
        ]}));
        let value: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(value["responses"][0][1]["data"], json!({"safe":"visible"}), "{field}");
    }
    let before = store.requests().len();
    for field in fields {
        let output = call(&ctx, "jmap_request", json!({"calls":[
            {"name":"Core/echo","callId":"q"},
            {"name":"Mailbox/get","args":{"#ids":{"resultOf":"q","name":"Core/echo","path":format!("/items/*/{field}")}}}
        ]}));
        assert!(output.contains("result references cannot select"), "{field}: {output}");
    }
    assert_eq!(store.requests().len(), before);
}

#[test]
fn raw_download_accepts_exactly_sixteen_mib_and_refuses_one_more_byte() {
    let limit = 16 * 1024 * 1024;
    let text = "v".repeat(limit);
    let store = fake::store().blob("at-limit", &text).blob("over-limit", &(text + "x"));
    let ctx = context(&store, Actions::Auto, Arc::new(fake::TestHost::new(false)));
    let output = call(&ctx, "jmap_download", json!({"blobId":"at-limit","type":"text/plain"}));
    let value: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(value["size"], limit);
    assert_eq!(value["truncated"], true);
    assert!(value["text"].as_str().unwrap().starts_with("vvvv"));
    let over = run_tool(&ToolCall { id:"test".into(), name:"jmap_download".into(),
        args: json!({"blobId":"over-limit","type":"text/plain"}), invalid:false }, &ctx);
    assert!(over.unwrap_err().contains("too large to inspect safely"));
}
