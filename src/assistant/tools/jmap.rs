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
            details: Some(jmap_details),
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

pub(super) fn allowed_methods(a: &Value) -> Result<(), String> {
    for call in a["calls"].as_array().into_iter().flatten() {
        check_method(str_arg(call, "name"))?;
    }
    Ok(())
}

fn check_method(name: &str) -> Result<(), String> {
    let Some((kind, verb)) = name.split_once('/') else { return Ok(()) };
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
        return Err("Account security and credential methods are unavailable to the assistant.".into());
    }
    Ok(())
}

fn secret_field(field: &str) -> bool {
    field.split('/').any(|part| {
        let normalized: String = part.chars().filter(char::is_ascii_alphanumeric).map(|ch| ch.to_ascii_lowercase()).collect();
        ["password", "passphrase", "secret", "token", "otp", "authorization", "credential", "recoverycode", "backupcode", "bearer"].iter().any(|term| normalized.contains(term))
            || ["key", "keys", "apikey", "publickey", "privatekey", "accesskey", "signingkey", "encryptionkey", "keymaterial"]
                .iter().any(|term| normalized == *term || (*term != "key" && *term != "keys" && normalized.contains(term)))
            || part.ends_with("Key") || part.ends_with("Keys")
    })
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
        "x:maskedemail" if method == "set" && update_has(call, &["enable", "enabled", "disabled", "isenabled", "status", "email", "fordomain"]) =>
            Some("Changes delivery to a masked address."),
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
            let ordinary = ["Email/set", "Email/copy", "Mailbox/set", "ContactCard/set", "AddressBook/set", "CalendarEvent/set",
                "Calendar/set", "x:MaskedEmail/set"];
            if !ordinary.iter().any(|known| name.eq_ignore_ascii_case(known)) {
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

fn describe_jmap(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let t = select(a, ctx)?;
    let payload = request_body(a, &t)?;
    let plan = t.guarded(ctx, |before| review_deletions(&t, ctx, &payload, before))?;
    a["_request"] = payload;
    a["_deletions"] = deletion_targets(&plan);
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
    let mut description = format!("JMAP on {}: {}. {}", login_label(&t), names.join(", "), warnings.join(" "));
    for deletion in plan {
        description.push_str(&format!(" Delete {}.", if deletion.ids.len() == 1 { "1 reviewed ID".into() } else { format!("{} reviewed IDs", deletion.ids.len()) }));
        if !deletion.folder_names.is_empty() {
            description.push_str(&format!(" Folders: {}.", super::folders::folder_names(&deletion.folder_names)));
        }
    }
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

const CALENDAR_TOOLS_ONLY: &str =
    "Calendar Tasks is off. Use the calendar tools for events. Raw JMAP calendar and task methods are disabled.";

fn calendar_method(method: &str) -> bool {
    let Some((kind, action)) = method.split_once('/') else { return false };
    let kind = kind.rsplit([':', '.']).next().unwrap_or(kind).to_ascii_lowercase();
    kind.contains("calendar") || kind.contains("task") || matches!(kind.as_str(), "participantidentity" | "schedulingidentity" | "todo" | "vtodo")
        || (kind == "principal" && action.eq_ignore_ascii_case("getAvailability"))
}

struct Deletion {
    call: usize,
    ids: Vec<String>,
    folder_ids: Vec<String>,
    folder_names: Vec<String>,
    state: Option<String>,
}

fn deletion_targets(plan: &[Deletion]) -> Value {
    json!(plan.iter().map(|item| json!({
        "call": item.call, "ids": item.ids, "folderIds": item.folder_ids, "folderNames": item.folder_names
    })).collect::<Vec<_>>())
}

fn jmap_details(a: &Value) -> Option<String> {
    let mut details = pretty(&a["_request"]);
    if let Some(plan) = a["_deletions"].as_array().filter(|plan| !plan.is_empty()) {
        let mut reviewed = String::from("Reviewed deletion IDs:\n");
        for deletion in plan {
            if let Some(ids) = deletion["ids"].as_array() {
                reviewed.push_str(&pretty(&json!(ids)));
                reviewed.push('\n');
            }
        }
        details.insert_str(0, &reviewed);
    }
    Some(details)
}

fn requested_ids(value: &Value) -> Result<Vec<String>, String> {
    let mut ids: Vec<String> = serde_json::from_value(value.clone()).map_err(|_| "The deletion did not resolve to a list of IDs.")?;
    ids.sort_unstable();
    ids.dedup();
    if ids.iter().any(|id| id.is_empty() || id.starts_with('#')) {
        return Err("Deletion needs existing, explicit IDs.".into());
    }
    Ok(ids)
}

fn review_deletions(t: &Target, ctx: &Ctx, payload: &Value, before: &dyn Fn(bool) -> Result<(), String>) -> Result<Vec<Deletion>, String> {
    let calls = payload["methodCalls"].as_array().ok_or("Give JMAP calls.")?;
    let using: Vec<String> = serde_json::from_value(payload["using"].clone()).map_err(|e| e.to_string())?;
    if calls.iter().any(|call| call[0].as_str().is_some_and(calendar_method)) && !ctx.tasks_enabled() {
        return Err(CALENDAR_TOOLS_ONLY.into());
    }
    let mut plan = Vec::new();
    for (index, call) in calls.iter().enumerate() {
        let args = &call[1];
        let kind = call[0].as_str().and_then(|name| name.split_once('/')).map(|(kind, _)| kind).unwrap_or("");
        let reference = args.get("#destroy");
        let mailbox = kind.eq_ignore_ascii_case("Mailbox") && args.get("destroy").is_some_and(truthy);
        if reference.is_none() && !mailbox { continue; }
        let account = args["accountId"].as_str().ok_or("Give the accountId for the deletion.")?;
        let (ids, state) = if let Some(reference) = reference {
            let name = format!("{kind}/query");
            let source = calls[..index].iter().find(|source| source[2] == reference["resultOf"]
                && source[0] == name && source[0] == reference["name"]
                && source[1]["accountId"] == account && !any_key(&source[1], &|_, _, is_ref| is_ref))
                .filter(|_| reference["path"] == "/ids" && args.get("destroy").is_none())
                .ok_or("Deletion references must point to an earlier independent query for IDs in the same account.")?;
            before(false)?;
            let get = format!("{kind}/get");
            // A set-state taken before the query also guards changes between this check and
            // the final write. The query's own queryState is a different token.
            let calls = json!([[get, {"accountId": account, "ids": [], "properties": ["id"]}, "state"]]);
            let baseline = t.client.assistant_request(&using, &calls)?;
            let baseline = &baseline["methodResponses"][0];
            let state = baseline[1]["state"].as_str().filter(|_| baseline[0] == get && baseline[1]["accountId"] == account)
                .ok_or("The server did not provide a state for the deletion query.")?;
            before(false)?;
            let response = t.client.assistant_request(&using, &json!([source]))?;
            let result = &response["methodResponses"][0];
            if result[0] != name || result[2] != source[2] || result[1]["accountId"] != account {
                return Err("The server did not resolve the deletion query.".into());
            }
            (requested_ids(&result[1]["ids"])?, Some(state.into()))
        } else {
            (requested_ids(&args["destroy"])?, None)
        };
        let mut deletion = Deletion { call: index, ids, folder_ids: Vec::new(), folder_names: Vec::new(), state };
        if kind.eq_ignore_ascii_case("Mailbox") {
            before(false)?;
            let (folders, state) = t.client.scoped(account).mailboxes_with_state()?;
            let state = state.ok_or("The server did not provide a state for the folder tree.")?;
            deletion.state.get_or_insert(state);
            for id in &deletion.ids {
                let subtree = super::folders::deletion_tree(&folders, id)?;
                deletion.folder_ids.extend(subtree);
            }
            deletion.folder_ids.sort_unstable();
            deletion.folder_ids.dedup();
            deletion.folder_names = super::folders::names_for_ids(&folders, &deletion.folder_ids);
        }
        plan.push(deletion);
    }
    Ok(plan)
}

fn request(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let write = jmap_risk(a).is_action();
    let t = if write { pinned(a, ctx)? } else { select(a, ctx)? };
    let mut payload = if write { a["_request"].clone() } else { request_body(a, &t)? };
    let using: Vec<String> = serde_json::from_value(payload["using"].clone()).map_err(|e| e.to_string())?;
    let calls = payload["methodCalls"].as_array().ok_or("Give JMAP calls.")?;
    for call in calls { check_method(call[0].as_str().unwrap_or(""))?; }
    let calendar = calls.iter().any(|call| call[0].as_str().is_some_and(calendar_method));
    let r = t.guarded(ctx, |before| {
        // The account queue may have waited for approval or an earlier request.
        if calendar && !ctx.tasks_enabled() { return Err(CALENDAR_TOOLS_ONLY.into()); }
        if write {
            let approved = a["_deletions"].as_array().ok_or("Missing reviewed deletion targets.")?;
            if !approved.is_empty() {
                let current = review_deletions(&t, ctx, &payload, before)?;
                if deletion_targets(&current) != a["_deletions"] {
                    return Err("The deletion targets changed during approval. Review them again.".into());
                }
                for deletion in current {
                    let args = payload["methodCalls"][deletion.call][1].as_object_mut().ok_or("Missing reviewed deletion arguments.")?;
                    if args.remove("#destroy").is_some() {
                        args.insert("destroy".into(), json!(deletion.ids));
                    }
                    if let Some(state) = deletion.state {
                        args.entry("ifInState").or_insert(json!(state));
                    }
                }
            }
        }
        before(write)?;
        let result = t.client.assistant_request(&using, &payload["methodCalls"])?;
        if !write { ctx.checkpoint()?; }
        Ok(result)
    })?;
    if write { ctx.folders.clear(); }
    let mut result = json!({"server": t.login, "responses": r["methodResponses"], "createdIds": r["createdIds"]});
    ctx.settings.provider_redactor().scrub(&mut result, &secret_field, true);
    Ok(Outcome::ok(pretty(&result)))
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
        let mut mixed = json!({"calls":[
            {"name":"CalendarEvent/set","args":{"accountId":"a","update":{"event":{"title":"Changed event"}}}},
            {"name":"CalendarEvent/get","args":{"accountId":"a","ids":["event"]}},
            {"name":"Core/echo","args":{"value":"mixed batch"}}
        ]});
        ctx.tasks_override = Some(true);
        describe_jmap(&mut mixed, &ctx).unwrap();
        ctx.tasks_override = Some(false);

        assert_eq!(request(&mixed, &ctx).unwrap_err(), CALENDAR_TOOLS_ONLY);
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
        let returned = request(&mixed, &ctx).unwrap();
        assert!(returned.content.contains("mixed batch"));
        assert_eq!(store.calls("CalendarEvent/set").len(), 1);
        assert!(store.calls("CalendarEvent/get").iter().any(|args| args["#ids"] == reference));
    }
}
