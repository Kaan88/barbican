//! Raw JMAP and window navigation tools (5.10–5.11).
use super::mail::{self, str_arg, str_list_arg, BlobText, Login, Target};
use super::{json as pretty, obj, records, str_, str_list, Ctx, Navigation, NavigationTarget, Outcome, Risk, RiskOf, Tool, MAX_RESULT};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

pub(super) fn tools() -> Vec<Tool> {
    let p = || str_("");
    let account = || str_("JMAP account name, email or server key from jmap_accounts. The first login is used if omitted.");
    let read = |name, description, parameters, run| Tool {
        name, description, parameters, risk: RiskOf::Fixed(Risk::Read), describe: None,
        details: None, confirm_label: None, run: Some(run), timeout_ms: None,
    };
    let ui = |name, description, parameters, run| Tool {
        risk: RiskOf::Fixed(Risk::Ui),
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
        Tool {
            risk: RiskOf::PerCall(jmap_risk), describe: Some(describe_jmap),
            details: Some(|a| Some(pretty(&a["_request"]))),
            confirm_label: Some(|a| Some(if a["calls"].as_array().is_some_and(|calls| calls.iter().any(sends)) { "Send" } else { "Do it" }.into())),
            timeout_ms: Some(90_000),
            ..read("jmap_request", "Run JMAP method calls in one request, including ResultReferences. Changes follow the action setting. Sending or destroying always requires a click.",
                obj(json!({"account": account(), "calls": {"type": "array", "items": obj(json!({
                    "name": str_("JMAP method, for example Mailbox/get."),
                    "args": {"type": "object"}, "callId": p()
                }), &["name"])}, "using": str_list("Extra capability URNs.")}), &["calls"]), request)
        },
        read("jmap_download", "Download a JMAP blob as text.",
            obj(json!({"account": account(), "blobId": p(), "accountId": p(), "type": p()}), &["blobId"]), download),
        Tool {
            risk: RiskOf::Fixed(Risk::Confirm), describe: Some(describe_upload),
            details: Some(|a| a["text"].as_str().map(str::to_owned)), timeout_ms: Some(90_000),
            ..read("jmap_upload", "Upload text as a JMAP blob and get its blobId for a later request.",
                obj(json!({"account": account(), "text": p(), "type": p(), "accountId": p()}), &["text"]), upload)
        },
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

fn pinned(a: &Value, ctx: &Ctx) -> Result<Target, String> {
    let p = &a["_target"];
    let login = ctx.mail.logins().into_iter().find(|l| l.id == str_arg(p, "login")).ok_or(super::LOGGED_OUT)?;
    let t = Target::for_account(login, str_arg(p, "account"));
    if p["generation"].as_u64() != Some(t.generation()) { return Err(super::LOGGED_OUT.into()); }
    Ok(t)
}

fn truthy(v: &Value) -> bool {
    if let Some(values) = v.as_array() { return !values.is_empty(); }
    if let Some(value) = v.as_str() { return !value.is_empty(); }
    if let Some(value) = v.as_f64() { return value != 0.0; }
    *v != false && !v.is_null()
}

fn any_key(value: &Value, want: &impl Fn(&str, &Value, bool) -> bool) -> bool {
    match value {
        Value::Object(fields) => fields.iter().any(|(raw, v)| {
            let key = raw.strip_prefix('#').unwrap_or(raw);
            let reference = key != raw;
            key.split('/').any(|part| {
                want(&part.trim_start_matches('#').to_ascii_lowercase(), v, reference || part.starts_with('#'))
            }) || any_key(v, want)
        }),
        Value::Array(values) => values.iter().any(|v| any_key(v, want)),
        _ => false,
    }
}

fn sends(call: &Value) -> bool {
    str_arg(call, "name").eq_ignore_ascii_case("EmailSubmission/set") || any_key(&call["args"], &|key, v, reference| {
        key == "sendschedulingmessages" && (reference || truthy(v))
    })
}

fn read_method(method: &str) -> bool {
    ["get", "query", "changes", "queryChanges", "parse", "lookup", "validate", "getAvailability", "echo"]
        .iter().any(|name| method.eq_ignore_ascii_case(name))
}

fn routing(call: &Value) -> Option<&'static str> {
    let (kind, method) = str_arg(call, "name").split_once('/')?;
    if read_method(method) { return None; }
    let kind = kind.to_ascii_lowercase();
    let method = method.to_ascii_lowercase();
    match kind.as_str() {
        kind if kind.ends_with("identity") => Some("Changes where your mail goes or where recipients reply."),
        "email" if matches!(method.as_str(), "set" | "copy") && any_key(&call["args"], &|key, value, reference| {
            key == "create" && (reference || value.as_object().is_some_and(|items| !items.is_empty()))
        }) => Some("Adds messages to a mailbox."),
        "email" if method == "set" && update_has(call, &["mailboxids"]) => Some("Changes which folders show your mail."),
        "mailbox" if method == "set" && update_has(call, &["parentid", "role"]) => Some("Changes a folder's position or its role in handling mail."),
        "sievescript" => Some("Changes mail filtering and can change where your mail goes."),
        "vacationresponse" => Some("Changes automatic replies sent from this account."),
        "pushsubscription" => Some("Changes where this account sends push notifications."),
        _ => {
            let routing_term = |key: &str| {
                ["share", "sharing", "forward", "redirect", "acl", "permission", "delegat", "subscription", "accesscontrol"]
                    .iter().any(|term| key.contains(term))
            };
            if routing_term(&kind) || routing_term(&method)
                || any_key(&call["args"], &|key, _, _| routing_term(key)) {
                Some("Changes where your mail goes or who can access it.")
            } else {
                None
            }
        }
    }
}

fn update_has(call: &Value, keys: &[&str]) -> bool {
    any_key(&call["args"]["update"], &|key, _, _| keys.contains(&key))
}

pub(super) fn jmap_risk(a: &Value) -> Risk {
    let mut risk = Risk::Read;
    for call in a["calls"].as_array().into_iter().flatten() {
        let name = str_arg(call, "name");
        let method = name.rsplit_once('/').map_or("", |(_, method)| method);
        if sends(call) || routing(call).is_some() || name.eq_ignore_ascii_case("Email/import")
            || ["destroy", "delete", "purge"].iter().any(|verb| method.eq_ignore_ascii_case(verb))
            || any_key(&call["args"], &|key, value, reference| {
                matches!(key, "destroy" | "ondestroyremoveemails" | "onsuccessdestroyoriginal" | "onsuccessdestroyemail")
                    && (reference || truthy(value))
            }) {
            return Risk::Confirm;
        }
        if !read_method(method) {
            // A whole referenced write might contain sharing or forwarding fields.
            if any_key(&call["args"], &|key, _, reference| reference && matches!(key, "create" | "update")) {
                return Risk::Confirm;
            }
            risk = Risk::Change;
        }
    }
    risk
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

fn describe_jmap(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let t = select(a, ctx)?;
    a["_request"] = request_body(a, &t)?;
    let count = |v: &Value| v.as_array().map(Vec::len).or_else(|| v.as_object().map(|o| o.len())).unwrap_or(0);
    let calls = a["calls"].as_array().ok_or("Give JMAP calls.")?;
    let names: Vec<_> = calls.iter().map(|call| {
        let name = str_arg(call, "name");
        let args = &call["args"];
        if name.split_once('/').is_some_and(|(_, method)| method.eq_ignore_ascii_case("set")) {
            format!("{name} (create {}, update {}, destroy {})", count(&args["create"]), count(&args["update"]),
                count(&args["destroy"]) + usize::from(truthy(&args["#destroy"])))
        } else { name.to_owned() }
    }).collect();
    let mut warnings = vec![];
    if calls.iter().any(|call| {
        let method = str_arg(call, "name").split_once('/').map_or("", |(_, method)| method);
        !read_method(method) && any_key(&call["args"], &|key, _, reference| reference && matches!(key, "create" | "update"))
    }) { warnings.push("Referenced changes may change where your mail goes or who can access it."); }
    if calls.iter().any(sends) { warnings.push("This SENDS mail."); }
    for warning in calls.iter().filter_map(routing) {
        if !warnings.contains(&warning) { warnings.push(warning); }
    }
    let description = format!("JMAP on {}: {}. {}", login_label(&t), names.join(", "), warnings.join(" "));
    a["_target"] = records::pin(&t);
    Ok(description)
}

fn request_body(a: &Value, t: &Target) -> Result<Value, String> {
    let calls = normalized_calls(a, t.client.max_calls())?;
    let mut using = t.client.caps.clone();
    for capability in str_list_arg(a, "using") {
        if !using.contains(&capability) { using.push(capability); }
    }
    Ok(json!({"using": using, "methodCalls": calls}))
}

fn task_kind(kind: &str) -> bool {
    let kind = kind.rsplit([':', '.']).next().unwrap_or(kind);
    ["task", "calendartask", "todo", "vtodo"].iter().any(|k| kind.eq_ignore_ascii_case(k))
}

fn contains_task(value: &Value) -> bool {
    if crate::calendar::is_task(value) { return true; }
    match value {
        Value::Array(values) => values.iter().any(contains_task),
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            let key = key.rsplit('/').next().unwrap_or(key).to_ascii_lowercase();
            (matches!(key.as_str(), "@type" | "type" | "objecttype") && value.as_str().is_some_and(task_kind))
                || (key == "istask" && truthy(value)) || contains_task(value)
        }),
        _ => false,
    }
}

const TASK_SCOPE_UNKNOWN: &str = "Calendar Tasks is off. This raw request does not identify which calendar objects it would access.";

fn check_event_ids(t: &Target, before: &dyn Fn(bool) -> Result<(), String>, account: &str, ids: &Value) -> Result<(), String> {
    let check = |ids: Value| -> Result<(), String> {
        before(false)?;
        let reply = t.client.call(json!([["CalendarEvent/get", {"accountId": account, "ids": ids,
            "properties": ["id", "@type", "progress", "due", "percentComplete"]}, "types"]]))?;
        let list = reply.first().filter(|r| r[0] == "CalendarEvent/get").and_then(|r| r[1]["list"].as_array()).ok_or(TASK_SCOPE_UNKNOWN)?;
        if list.iter().any(contains_task) { return Err(super::calendar::TASKS_OFF.into()); }
        if ids.as_array().is_some_and(|ids| ids.iter().any(|id| !list.iter().any(|event| event.get("id") == Some(id)))) {
            return Err(TASK_SCOPE_UNKNOWN.into());
        }
        Ok(())
    };
    if ids.is_null() { return check(Value::Null); }
    for chunk in ids.as_array().ok_or(TASK_SCOPE_UNKNOWN)?.chunks(t.client.max_get()) { check(json!(chunk))?; }
    Ok(())
}

fn account_for<'a>(t: &'a Target, args: &'a Value) -> &'a str {
    args["accountId"].as_str().unwrap_or(&t.account)
}

fn check_task_access(t: &Target, before: &dyn Fn(bool) -> Result<(), String>, calls: &[Value]) -> Result<(), String> {
    for call in calls {
        let (kind, verb) = call[0].as_str().and_then(|s| s.split_once('/')).ok_or(TASK_SCOPE_UNKNOWN)?;
        let args = &call[1];
        if task_kind(kind) { return Err(super::calendar::TASKS_OFF.into()); }
        if kind.eq_ignore_ascii_case("calendar") && any_key(args, &|k, v, referenced| k == "ondestroyremoveevents" && (referenced || truthy(v))) {
            return Err(TASK_SCOPE_UNKNOWN.into());
        }
        if !kind.eq_ignore_ascii_case("calendarevent") { continue; }
        if contains_task(args) { return Err(super::calendar::TASKS_OFF.into()); }
        if any_key(args, &|_, _, referenced| referenced) { return Err(TASK_SCOPE_UNKNOWN.into()); }
        let account = account_for(t, args);
        match verb.to_ascii_lowercase().as_str() {
            "get" => check_event_ids(t, before, account, &args["ids"])?,
            "set" => {
                if any_key(&args["update"], &|k, _, _| matches!(k, "progress" | "due" | "percentcomplete")) {
                    return Err(super::calendar::TASKS_OFF.into());
                }
                let ids: Vec<Value> = args["update"].as_object().into_iter().flat_map(|o| o.keys().map(|id| json!(id)))
                    .chain(args["destroy"].as_array().into_iter().flatten().cloned()).collect();
                check_event_ids(t, before, account, &json!(ids))?;
            }
            "copy" => {
                let from = args["fromAccountId"].as_str().ok_or(TASK_SCOPE_UNKNOWN)?;
                let ids: Vec<Value> = args["create"].as_object().ok_or(TASK_SCOPE_UNKNOWN)?.values().map(|v| v["id"].clone()).collect();
                if ids.iter().any(|id| !id.is_string()) { return Err(TASK_SCOPE_UNKNOWN.into()); }
                check_event_ids(t, before, from, &json!(ids))?;
            }
            // These return IDs or parsed objects. Check the response before passing it to the assistant.
            "query" | "querychanges" | "changes" | "parse" => {}
            _ => return Err(TASK_SCOPE_UNKNOWN.into()),
        }
    }
    Ok(())
}

fn check_task_results(t: &Target, before: &dyn Fn(bool) -> Result<(), String>, calls: &[Value], result: &Value) -> Result<(), String> {
    for response in result["methodResponses"].as_array().into_iter().flatten() {
        let Some((kind, verb)) = response[0].as_str().and_then(|s| s.split_once('/')) else { continue };
        if !kind.eq_ignore_ascii_case("calendarevent") { continue; }
        let body = &response[1];
        let args = calls.iter().find(|c| c[2] == response[2]).ok_or(TASK_SCOPE_UNKNOWN)?;
        let account = account_for(t, &args[1]);
        match verb.to_ascii_lowercase().as_str() {
            "parse" | "get" if contains_task(body) => {
                return Err(super::calendar::TASKS_OFF.into());
            }
            "query" => check_event_ids(t, before, account, &body["ids"])?,
            "querychanges" | "changes" => {
                if truthy(&body["removed"]) || truthy(&body["destroyed"]) { return Err(TASK_SCOPE_UNKNOWN.into()); }
                let ids: Vec<_> = ["created", "updated", "added"].into_iter().flat_map(|k| body[k].as_array().into_iter().flatten())
                    .map(|v| if v.is_object() { v["id"].clone() } else { v.clone() }).collect();
                check_event_ids(t, before, account, &json!(ids))?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn request(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let write = jmap_risk(a).is_action();
    let t = if write { pinned(a, ctx)? } else { select(a, ctx)? };
    let payload = if write { a["_request"].clone() } else { request_body(a, &t)? };
    let using: Vec<String> = serde_json::from_value(payload["using"].clone()).map_err(|e| e.to_string())?;
    let calls = payload["methodCalls"].as_array().ok_or("Give JMAP calls.")?;
    let r = t.guarded(ctx, |before| {
        let mut guarded = !ctx.tasks_enabled();
        if guarded { check_task_access(&t, before, calls)?; }
        // Check under the same dispatch turn as the actual request, after any approval or wait.
        if !guarded && !ctx.tasks_enabled() {
            check_task_access(&t, before, calls)?;
            guarded = true;
        }
        before(write)?;
        let result = t.client.assistant_request(&using, &payload["methodCalls"])?;
        if guarded || !ctx.tasks_enabled() { check_task_results(&t, before, calls, &result)?; }
        if !write { ctx.checkpoint()?; }
        Ok(result)
    })?;
    Ok(Outcome::ok(pretty(&json!({"server": t.login, "responses": r["methodResponses"], "createdIds": r["createdIds"]}))))
}

fn mime<'a>(a: &'a Value, fallback: &'a str) -> &'a str {
    a["type"].as_str().filter(|t| !t.trim().is_empty()).unwrap_or(fallback)
}

fn describe_upload(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let text = a["text"].as_str().ok_or("Give text to upload.")?;
    let t = select(a, ctx)?;
    let description = format!("Upload {} characters ({}) to {}. A mail script can change where your mail goes.", text.chars().count(), mime(a, "text/plain"), login_label(&t));
    a["_target"] = records::pin(&t);
    Ok(description)
}

fn upload(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = pinned(a, ctx)?;
    let typ = mime(a, "text/plain");
    let data = a["text"].as_str().ok_or("The reviewed upload is missing.")?.as_bytes().to_vec();
    let (blob, size) = t.send(ctx, true, || t.client.upload_to(&t.account, data, typ))?;
    Ok(Outcome::ok(pretty(&json!({"accountId": t.account, "blobId": blob, "type": typ, "size": size}))))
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
    fn raw_tasks_are_blocked_at_dispatch_after_an_approval_was_prepared() {
        let store = fake::store()
            .object("a", "CalendarEvent", json!({"id":"task", "@type":"Task", "title":"Hidden task"}))
            .object("a", "CalendarEvent", json!({"id":"event", "@type":"Event", "title":"Visible event"}));
        let mut settings = Settings::default();
        settings.actions = Actions::Ask;
        let mut ctx = Ctx::new(&settings, Arc::new(fake::TestHost::new(true)), Arc::new(fake::mail(&store, vec![])), Cancel::new());
        ctx.tasks_override = Some(true);
        let call = |name, args| json!({"calls":[{"name":name, "args":args}]});
        let mut stale = call("CalendarEvent/set", json!({"accountId":"a", "update":{"task":{"title":"Stale"}}}));
        describe_jmap(&mut stale, &ctx).unwrap();
        ctx.tasks_override = Some(false);
        assert_eq!(request(&stale, &ctx).unwrap_err(), super::super::calendar::TASKS_OFF);
        for raw in [
            call("Task/get", json!({})),
            call("CalendarTask/set", json!({"destroy":["task"]})),
            call("CalendarEvent/get", json!({"accountId":"a", "properties":["title"], "ids":["task"]})),
        ] {
            let mut raw = raw;
            if jmap_risk(&raw).is_action() { describe_jmap(&mut raw, &ctx).unwrap(); }
            assert_eq!(request(&raw, &ctx).unwrap_err(), super::super::calendar::TASKS_OFF);
        }
        for body in [json!({"create":{"n":{"@type":"Task", "title":"Blocked"}}}), json!({"destroy":["task"]})] {
            let mut blocked = call("CalendarEvent/set", body);
            describe_jmap(&mut blocked, &ctx).unwrap();
            assert_eq!(request(&blocked, &ctx).unwrap_err(), super::super::calendar::TASKS_OFF);
        }
        assert!(store.calls("CalendarEvent/set").is_empty());
        let got = request(&call("CalendarEvent/get", json!({"accountId":"a", "ids":["event"]})), &ctx).unwrap();
        assert!(got.content.contains("Visible event"));
        let mut edit = call("CalendarEvent/set", json!({"accountId":"a", "update":{"event":{"title":"Changed event"}}}));
        describe_jmap(&mut edit, &ctx).unwrap();
        request(&edit, &ctx).unwrap();
        assert_eq!(store.calls("CalendarEvent/set").len(), 1);
    }
}
