//! Raw JMAP and window navigation tools (5.10–5.11).
use super::mail::{self, str_arg, str_list_arg, BlobText, Login, Target};
use super::{json as pretty, obj, str_, str_list, Ctx, Navigation, NavigationTarget, Outcome, Risk, Tool, MAX_RESULT};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

pub(super) fn tools() -> Vec<Tool> {
    let p = || str_("");
    let account = || str_("JMAP account name, email or server key from jmap_accounts. The first login is used if omitted.");
    let read = |name, description, parameters, run| Tool {
        name, description, parameters, risk: Risk::Read, describe: None,
        details: None, confirm_label: None, run: Some(run), timeout_ms: None,
    };
    let ui = |name, description, parameters, run| Tool {
        risk: Risk::Ui,
        ..read(name, description, parameters, run)
    };
    vec![
        ui("open_message", "Show a message in mdmail's reader.",
            obj(json!({"id": mail::ref_schema(), "where": {"type": "string", "enum": ["tab", "window"]}}), &["id"]), open_message),
        ui("show_folder", "Show a folder in the user's mail view.",
            obj(json!({"folder": str_("Folder name, path or id from list_folders.")}), &["folder"]), show_folder),
        ui("open_address_book", "Open mdmail's Contacts view.", obj(json!({}), &[]), open_address_book),
        read("jmap_accounts", "List JMAP login keys, account ids, capabilities and limits. Use before jmap_request.",
            obj(json!({}), &[]), accounts),
        read("jmap_request", "Read data through JMAP in one request, including ResultReferences. Use the named tools for changes.",
            obj(json!({"account": account(), "calls": {"type": "array", "items": obj(json!({
                "name": str_("A read-only JMAP method, for example Mailbox/get."),
                "args": {"type": "object"}, "callId": p()
            }), &["name"])}, "using": str_list("Extra capability URNs.")}), &["calls"]), request),
        Tool {
            risk: Risk::Confirm, describe: Some(describe_masked),
            confirm_label: Some(|_| Some("Create address".into())),
            ..read("create_masked_address", "Create an enabled masked address. The user always approves.",
                obj(json!({"account": account(), "accountId": p(), "description": p(), "website": p()}), &[]),
                create_masked)
        },
        read("jmap_download", "Download a JMAP blob as text.",
            obj(json!({"account": account(), "blobId": p(), "accountId": p(), "type": p()}), &["blobId"]), download),
    ]
}

fn open_message(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let msg = mail::one_message(a, "id")?;
    let target = mail::resolve(&*ctx.mail, msg.message())?;
    let destination = NavigationTarget::Message(msg.clone());
    if target.send(ctx, false, || ctx.host.navigate(&destination))? == Navigation::Opened {
        return Ok(Outcome::ok("Opened in the reader."));
    }
    let headers = target.send(ctx, false, || target.client.get_all(
        "Email/get", &target.account, &[json!(msg.id)], Some(&json!(["id", "subject"]))
    )).unwrap_or_default();
    let subject = headers.iter().find(|m| m["id"] == msg.id).and_then(|m| m["subject"].as_str())
        .filter(|s| !s.trim().is_empty()).unwrap_or("(no subject)");
    Ok(Outcome::deferred(destination, subject))
}

fn show_folder(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let folders = ctx.folders.get(ctx)?;
    let f = mail::folder_or_throw(&folders, str_arg(a, "folder"))?;
    let t = mail::target_of(&*ctx.mail, &f.login, &f.account)?;
    let destination = NavigationTarget::Folder { login: f.login.clone(), account: f.account.clone(), id: f.id.clone() };
    Ok(match t.send(ctx, false, || ctx.host.navigate(&destination))? {
        Navigation::Opened => Outcome::ok(format!("Showing {}.", f.path)),
        Navigation::Deferred => Outcome::deferred(destination, &f.path),
    })
}

fn open_address_book(_: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    ctx.checkpoint()?;
    let destination = NavigationTarget::Contacts;
    Ok(match ctx.host.navigate(&destination)? {
        Navigation::Opened => Outcome::ok("Opened Contacts."),
        Navigation::Deferred => Outcome::deferred(destination, "Contacts"),
    })
}

fn identities(t: &Target, ctx: &Ctx) -> Result<Vec<Value>, String> {
    if !t.client.has("urn:ietf:params:jmap:submission") { return Ok(vec![]); }
    t.send(ctx, false, || t.client.identities())
}

fn login_label(t: &Target) -> String {
    mail::account_name(&t.client, &t.account)
}

fn accounts(_: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let mut out = vec![];
    for login in ctx.mail.logins() {
        let t = Target::for_account(login.clone(), &login.client.account);
        let client = &t.client;
        let all: Vec<_> = client.session["accounts"].as_object().into_iter().flatten().map(|(id, account)| {
            let caps: Vec<_> = account["accountCapabilities"].as_object().into_iter().flat_map(|a| a.keys()).collect();
            json!({"id": id, "name": account["name"], "isPersonal": account["isPersonal"], "isReadOnly": account["isReadOnly"], "capabilities": caps})
        }).collect();
        let emails: Vec<_> = identities(&t, ctx).unwrap_or_default().into_iter().filter_map(|i| i["email"].as_str().map(str::to_owned)).collect();
        out.push(json!({
            "server": login.id, "accountId": t.account, "name": login_label(&t), "username": client.username,
            "emails": emails, "capabilities": client.caps, "primaryAccounts": client.session["primaryAccounts"],
            "jmapAccounts": all, "limits": {
                "maxCallsInRequest": client.max_calls(), "maxObjectsInGet": client.max_get(), "maxObjectsInSet": client.max_set()
            }
        }));
    }
    Ok(Outcome::ok(pretty(&json!(out))))
}

fn find_login(ctx: &Ctx, spec: &str) -> Result<Arc<Login>, String> {
    let logins = ctx.mail.logins();
    if logins.is_empty() { return Err("There is no JMAP account in mdmail.".into()); }
    let spec = spec.trim();
    if let Some(login) = logins.iter().find(|l| spec.is_empty() || l.id == spec || l.client.username.eq_ignore_ascii_case(spec)
        || l.client.session["accounts"].as_object().is_some_and(|a| a.iter().any(|(id, x)| {
            id == spec || str_arg(x, "name").eq_ignore_ascii_case(spec)
        }))) {
        return Ok(login.clone());
    }
    for login in logins {
        let t = Target::for_account(login.clone(), &login.client.account);
        if identities(&t, ctx)?.iter().any(|i| str_arg(i, "email").eq_ignore_ascii_case(spec)) {
            return Ok(login);
        }
    }
    Err(format!("No JMAP account matches \"{spec}\"."))
}

fn select(a: &Value, ctx: &Ctx) -> Result<Target, String> {
    let login = find_login(ctx, str_arg(a, "account"))?;
    let account = str_arg(a, "accountId").trim();
    let account = if account.is_empty() { login.client.account.as_str() } else { account };
    if account != login.client.account && login.client.session["accounts"].get(account).is_none() {
        return Err(format!("No JMAP account with id \"{account}\" on that login."));
    }
    Ok(Target::for_account(login.clone(), account))
}

pub(super) fn allowed_methods(a: &Value) -> Result<(), String> {
    for call in a["calls"].as_array().into_iter().flatten() {
        check_method(str_arg(call, "name"))?;
        if write_arguments(&call["args"]) { return Err(READ_ONLY.into()); }
    }
    Ok(())
}

const READ_ONLY: &str = "Raw JMAP is read-only. Use the named assistant tools to make changes.";

fn normalized_field(field: &str) -> String {
    field.chars().filter(char::is_ascii_alphanumeric).map(|ch| ch.to_ascii_lowercase()).collect()
}

fn write_arguments(value: &Value) -> bool {
    match value {
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            key.split('/').any(|part| matches!(normalized_field(part).as_str(),
                "create" | "update" | "destroy" | "delete" | "purge" | "copy" | "import" | "upload"
                | "send" | "ifinstate" | "patch" | "replace" | "remove" | "activate" | "deactivate"
                | "sendschedulingmessages" | "ondestroyremoveemails" | "onsuccessdestroyoriginal"
                | "onsuccessdestroyemail" | "onsuccessupdateemail" | "onsuccessactivatescript" | "onsuccessdeactivatescript"
            ) || normalized_field(part).starts_with("onsuccess")) || write_arguments(value)
        }),
        Value::Array(values) => values.iter().any(write_arguments),
        _ => false,
    }
}

fn check_method(name: &str) -> Result<(), String> {
    let Some((kind, verb)) = name.split_once('/') else { return Err(READ_ONLY.into()); };
    if kind.is_empty() || verb.contains('/') || name.chars().any(char::is_whitespace) { return Err(READ_ONLY.into()); }
    let kind = kind.to_ascii_lowercase();
    let verb = verb.to_ascii_lowercase();
    let security_term = |part: &str| {
        ["password", "apikey", "publickey", "privatekey", "credential", "security", "totp", "otp", "encryption", "authentication"]
            .iter().any(|term| part.contains(term))
    };
    // Stalwart can add account-security extensions. Only known non-security extension
    // objects belong in this tool.
    let known_extension = matches!(kind.as_str(), "x:maskedemail" | "x:archiveditem" | "x:task"
        | "x:metric" | "x:clusternode" | "x:coordinator" | "x:queuedmessage");
    if security_term(&kind) || security_term(&verb) || (kind.starts_with("x:") && !known_extension) {
        return Err("Account security and credential methods are unavailable to the assistant. Use the named assistant tools for supported changes.".into());
    }
    let read = matches!(verb.as_str(), "get" | "query" | "querychanges" | "changes" | "parse")
        || matches!((kind.as_str(), verb.as_str()), ("core", "echo") | ("principal", "getavailability"));
    if kind == "emailsubmission" || !read { return Err(READ_ONLY.into()); }
    Ok(())
}

fn secret_field(field: &str) -> bool {
    field.split('/').any(|part| {
        let normalized = normalized_field(part);
        ["password", "passphrase", "secret", "token", "otp", "authorization", "credential", "recoverycode", "backupcode", "bearer"]
            .iter().any(|term| normalized.contains(term))
            || ["key", "keys", "keymaterial"].iter().any(|suffix| normalized.ends_with(suffix))
    })
}

fn normalized_calls(a: &Value, maximum: usize) -> Result<Value, String> {
    let calls = a["calls"].as_array().filter(|c| !c.is_empty()).ok_or("Give at least one JMAP call.")?;
    if calls.len() > maximum { return Err(format!("This server accepts at most {maximum} calls in one request.")); }
    let mut ids = HashSet::new();
    let calls = calls.iter().enumerate().map(|(i, c)| {
        let name = str_arg(c, "name");
        if !name.split_once('/').is_some_and(|(kind, verb)| !kind.is_empty() && !verb.is_empty() && !verb.contains('/'))
            || name.chars().any(char::is_whitespace) {
            return Err("Give each JMAP call a valid method name.".into());
        }
        check_method(name)?;
        let args = match c.get("args") {
            None => json!({}),
            Some(a) if a.is_object() => a.clone(),
            _ => return Err("JMAP call args must be an object.".into())
        };
        let id = match c.get("callId") {
            None => format!("c{i}"),
            Some(id) => id.as_str().filter(|s| !s.is_empty()).ok_or("Give callId as a nonempty string.")?.to_owned(),
        };
        if !ids.insert(id.clone()) { return Err(format!("Duplicate JMAP call id {id}.")); }
        Ok(json!([name, args, id]))
    }).collect::<Result<Vec<_>, String>>()?;
    Ok(json!(calls))
}

fn request_body(a: &Value, t: &Target) -> Result<Value, String> {
    let calls = normalized_calls(a, t.client.max_calls())?;
    let mut using = t.client.caps.clone();
    for capability in str_list_arg(a, "using") {
        if !using.contains(&capability) { using.push(capability); }
    }
    Ok(json!({"using": using, "methodCalls": calls}))
}

const CALENDAR_TOOLS_ONLY: &str =
    "Calendar Tasks is off. Use the calendar tools for events. Raw JMAP calendar and task methods are disabled.";

fn calendar_method(method: &str) -> bool {
    let Some((kind, action)) = method.split_once('/') else { return false };
    let kind = kind.rsplit([':', '.']).next().unwrap_or(kind).to_ascii_lowercase();
    kind.contains("calendar") || kind.contains("task") || matches!(kind.as_str(), "participantidentity" | "schedulingidentity" | "todo" | "vtodo")
        || (kind == "principal" && action.eq_ignore_ascii_case("getAvailability"))
}

fn request(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    allowed_methods(a)?;
    let calendar = a["calls"].as_array().into_iter().flatten().any(|call| calendar_method(str_arg(call, "name")));
    if calendar && !ctx.tasks_enabled() { return Err(CALENDAR_TOOLS_ONLY.into()); }
    let t = select(a, ctx)?;
    let payload = request_body(a, &t)?;
    let using: Vec<String> = serde_json::from_value(payload["using"].clone()).map_err(|e| e.to_string())?;
    let r = t.send(ctx, false, || {
        if calendar && !ctx.tasks_enabled() { return Err(CALENDAR_TOOLS_ONLY.into()); }
        t.client.assistant_request(&using, &payload["methodCalls"])
    })?;
    let mut result = json!({"server": t.login, "responses": r["methodResponses"], "createdIds": r["createdIds"]});
    let redactor = ctx.settings.provider_redactor();
    redactor.scrub(&mut result, &|field| secret_field(field) || redactor.contains_key(field), true);
    Ok(Outcome::ok(pretty(&result)))
}

fn describe_masked(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let t = select(a, ctx)?;
    if crate::masked::context(&t.client).is_none() {
        return Err("This account does not offer masked addresses.".into());
    }
    a["_maskedTarget"] = super::records::pin(&t);
    let site = super::super::context::one_line(str_arg(a, "website"));
    let description = super::super::context::one_line(str_arg(a, "description"));
    let detail = [site, description].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    let detail = if detail.is_empty() { String::new() } else { format!(" ({detail})") };
    Ok(format!("Create an enabled masked address on {}{detail}", login_label(&t)))
}

fn create_masked(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let target = &a["_maskedTarget"];
    let t = mail::target_of(ctx.mail.as_ref(), str_arg(target, "login"), str_arg(target, "account"))?;
    if target["generation"].as_u64() != Some(t.generation()) { return Err(super::LOGGED_OUT.into()); }
    let id = t.send(ctx, true, || crate::masked::create(&t.client, str_arg(a, "description"), str_arg(a, "website"))
        .map_err(|error| format!("Could not create a masked address ({}).", error.kind)))?;
    Ok(Outcome::ok(format!("Created masked address {id}.")))
}

fn mime<'a>(a: &'a Value, fallback: &'a str) -> &'a str {
    a["type"].as_str().filter(|t| !t.trim().is_empty()).unwrap_or(fallback)
}

fn download(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = select(a, ctx)?;
    let blob = a["blobId"].as_str().filter(|i| !i.is_empty()).ok_or("Give the blob id.")?;
    let typ = mime(a, "application/octet-stream");
    let mut body = BlobText::new(ctx);
    let (size, content_type) = t.send(ctx, false, || t.client.download_to_with_type(&t.account, blob, "", typ, &mut body))?;
    let (prefix, chars) = body.into_parts();
    let mut budget = MAX_RESULT.saturating_sub(pretty(&json!({
        "size": size, "text": "", "contentType": content_type, "truncated": false
    })).chars().count());
    let text: String = prefix.chars().take_while(|c| {
        // JSON escaping can grow one character to as many as six.
        let n = match c { '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2, '\0'..='\u{1f}' => 6, _ => 1 };
        if let Some(remainder) = budget.checked_sub(n) { budget = remainder; true } else { false }
    }).collect();
    let truncated = text.chars().count() < chars;
    Ok(Outcome::ok(pretty(&json!({"contentType": content_type, "size": size, "text": text, "truncated": truncated}))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::config::{Actions, Settings};
    use crate::assistant::tools::fake;
    use crate::assistant::Cancel;

    #[test]
    fn tasks_off_refuses_calendar_batches_before_dispatch_and_leaves_other_raw_methods_available() {
        let store = fake::store()
            .object("a", "CalendarEvent", json!({"id":"event", "@type":"Event", "title":"Visible event", "start":"2040-02-07T09:00:00"}));
        let mut settings = Settings::default();
        settings.actions = Actions::Ask;
        let mut ctx = Ctx::new(&settings, Arc::new(fake::TestHost::new(true)), Arc::new(fake::mail(&store, vec![])), Cancel::new());
        let reference = json!({"resultOf":"q","name":"CalendarEvent/query","path":"/ids"});
        let read = json!({"calls":[
            {"name":"CalendarEvent/query","args":{"accountId":"a"},"callId":"q"},
            {"name":"CalendarEvent/get","args":{"accountId":"a","#ids":reference}}
        ]});
        ctx.tasks_override = Some(false);
        assert_eq!(request(&read, &ctx).unwrap_err(), CALENDAR_TOOLS_ONLY);
        for name in ["Calendar/get", "CalendarEvent/parse", "CalendarEventNotification/get", "ParticipantIdentity/get",
            "cAlEnDaR/gEt", "Task/get", "vendor.CalendarTask/get", "CalendarShare/get", "Principal/GETAvailability"] {
            let raw = json!({"calls":[{"name":name, "args":{"properties":["title"]}}]});
            assert_eq!(request(&raw, &ctx).unwrap_err(), CALENDAR_TOOLS_ONLY, "{name}");
        }
        assert!(store.requests().is_empty());
        assert!(!calendar_method("Principal/get"));
        assert!(!calendar_method("Principal/query"));
        let echo = json!({"calls":[{"name":"Core/echo","args":{"value":"still allowed"}}]});
        assert!(request(&echo, &ctx).unwrap().content.contains("still allowed"));
        let typed = super::super::calendar::tools().into_iter().find(|t| t.name == "list_events").unwrap();
        assert!((typed.run.unwrap())(&json!({"start":"2040-02-07","end":"2040-02-08"}), &ctx).is_ok());

        ctx.tasks_override = Some(true);
        let returned = request(&read, &ctx).unwrap();
        assert!(returned.content.contains("Visible event"));
        assert!(store.calls("CalendarEvent/get").iter().any(|args| args["#ids"] == reference));
    }
}
