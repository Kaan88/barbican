//! Assistant compose, draft and send tools (5.7). The approval describes the same prepared
//! envelope and body the tool will use, including automatic reply recipients and identity Bcc.
use super::mail::{self, one_message, str_arg, str_list_arg, Login, Target};
use super::{bool_, obj, str_, str_list, Ctx, Outcome, Risk, RiskOf, Tool};
use crate::{compose, jmap, recipients, rte};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) fn tools() -> Vec<Tool> {
    let params = json!({
        "to": str_list("Recipients. Omit to use the default reply recipients."),
        "cc": str_list(""), "bcc": str_list(""),
        "subject": str_("Subject (replies and forwards get one automatically)."),
        "body": str_("The text you write. The original is quoted automatically."),
        "from": str_("Sending address or identity id from list_accounts. Omit for the default identity."),
        "replyTo": mail::ref_schema(), "replyAll": bool_(""), "forward": mail::ref_schema()
    });
    vec![
        Tool {
            name: "open_compose", risk: RiskOf::Fixed(Risk::Change),
            description: "Open a new message, reply or forward in the composer for the user to review. Prefer this unless the user clearly asked to send.",
            parameters: obj(params.clone(), &[]), describe: Some(describe_open), details: None,
            confirm_label: None, run: Some(open), timeout_ms: None,
        },
        Tool {
            name: "save_draft", risk: RiskOf::Fixed(Risk::Change),
            description: "Write a message, reply or forward and save it to Drafts without sending.",
            parameters: obj(params.clone(), &[]), describe: Some(describe_draft), details: Some(details),
            confirm_label: None, run: Some(save), timeout_ms: Some(60_000),
        },
        Tool {
            name: "send_message", risk: RiskOf::Fixed(Risk::Confirm),
            description: "Send an email (new, reply or forward) right away. The user always reviews the full message and must click Send. Only when explicitly asked to send.",
            parameters: obj(params, &["body"]), describe: Some(describe_send), details: Some(details),
            confirm_label: Some(|_| Some("Send".into())), run: Some(send), timeout_ms: Some(180_000),
        },
    ]
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Intent { Open, Draft, Send }

fn describe_open(a: &mut Value, ctx: &Ctx) -> Result<String, String> { prepare(a, ctx, Intent::Open) }
fn describe_draft(a: &mut Value, ctx: &Ctx) -> Result<String, String> { prepare(a, ctx, Intent::Draft) }
fn describe_send(a: &mut Value, ctx: &Ctx) -> Result<String, String> { prepare(a, ctx, Intent::Send) }

fn identities(t: &Target, ctx: &Ctx) -> Result<Vec<Value>, String> {
    t.send(ctx, false, || t.client.identities())
}

fn identity<'a>(list: &'a [Value], from: &str) -> Option<&'a Value> {
    if from.is_empty() {
        return list.first();
    }
    list.iter().find(|i| i["id"] == from || str_arg(i, "email").eq_ignore_ascii_case(from))
}

fn primary(login: &Arc<Login>, ctx: &Ctx) -> Result<Target, String> {
    mail::target_of(&*ctx.mail, &login.id, &login.client.account)
}

fn sender(a: &Value, ctx: &Ctx, thread: Option<&mail::MessageId>) -> Result<(Target, Vec<Value>, Value), String> {
    let from = str_arg(a, "from").trim();
    if let Some(msg) = thread {
        let t = mail::resolve(&*ctx.mail, msg.message())?;
        // The current composer cannot save or submit from a shared mail account.
        if t.client.account_for("urn:ietf:params:jmap:submission") != t.account
            || t.client.session["accounts"][&t.account]["isReadOnly"] == true {
            return Err("This message belongs to an account that cannot compose mail.".into());
        }
        let ids = identities(&t, ctx)?;
        let i = identity(&ids, from).cloned().ok_or_else(|| no_identity(from))?;
        return Ok((t, ids, i));
    }
    for login in ctx.mail.logins() {
        let t = primary(&login, ctx)?;
        let ids = identities(&t, ctx)?;
        if let Some(i) = identity(&ids, from).cloned() {
            return Ok((t, ids, i));
        }
        if from.is_empty() { break; }
    }
    Err(no_identity(from))
}

fn no_identity(from: &str) -> String {
    if from.is_empty() { "No sending identity on this account.".into() }
    else { format!("No identity with the address {from}. Use list_accounts.") }
}

fn prepare(a: &mut Value, ctx: &Ctx, intent: Intent) -> Result<String, String> {
    use compose::ComposeKind as Kind;
    if intent == Intent::Send && !a["body"].is_string() {
        return Err("Give the text to send.".into());
    }
    let (kind, thread, label) = if !a["replyTo"].is_null() {
        let all = a["replyAll"].as_bool() == Some(true);
        (if all { Kind::ReplyAll } else { Kind::Reply }, Some(one_message(a, "replyTo")?),
            if all { "reply to all" } else { "reply" })
    } else if !a["forward"].is_null() {
        (Kind::Forward, Some(one_message(a, "forward")?), "forward")
    } else {
        (Kind::New, None, "new message")
    };
    let (t, ids, mut ident) = sender(a, ctx, thread.as_ref())?;
    let original = thread.as_ref().map(|m| t.send(ctx, false, || t.client.email_body(&m.id))).transpose()?;
    let mine: Vec<String> = ids.iter().filter_map(|i| i["email"].as_str().map(str::to_owned)).collect();

    // These editor states are thread-local. The tool's prepare worker starts with a fresh
    // editor, so this reuses normal quoting, reply-all and attachment handling without
    // changing whatever the user has open on the UI thread.
    let defaults = compose::start(kind, original.as_ref(), &t.client.username, &mine);
    let body = str_arg(a, "body");
    if !body.is_empty() {
        let mut doc = rte::doc();
        let mut blocks = rte::html::import_text(body);
        if original.is_some() {
            blocks.append(&mut doc.blocks);
        }
        rte::set_doc(rte::model::Doc { blocks });
    }
    let recipient = |key: &str, default: String| -> Result<String, String> {
        if a.get(key).is_none() || (key == "to" && thread.is_some() && a[key].as_array().is_some_and(Vec::is_empty)) {
            return Ok(default);
        }
        let entries = a[key].as_array().ok_or_else(|| format!("Give {key} as an array of email addresses."))?;
        if entries.iter().any(|v| !v.is_string()) {
            return Err(format!("Give {key} as an array of email addresses."));
        }
        let text = str_list_arg(a, key).join(", ");
        if !recipients::invalid_addresses(&recipients::parse_list(&text)).is_empty() {
            return Err(format!("Check the email addresses in {key}."));
        }
        Ok(text)
    };
    let fields = compose::Fields {
        to: recipient("to", defaults.to)?, cc: recipient("cc", defaults.cc)?,
        bcc: recipient("bcc", defaults.bcc)?,
        subject: a["subject"].as_str().unwrap_or(&defaults.subject).to_owned(),
        plain: original.is_none(),
        ..Default::default()
    };
    if a["from"].as_str().is_none_or(|v| v.trim().is_empty()) && thread.is_some() {
        if let Some((i, _)) = compose::resolve_reply_identity(&ids, &defaults.reply, false, "") {
            ident = ids[i].clone();
        }
    }
    let mut message = compose::outgoing(&fields);
    message.from = str_arg(&ident, "email").to_owned();
    message.identity_id = ident["id"].as_str().map(str::to_owned);
    if message.identity_id.is_none() { return Err(no_identity(&message.from)); }

    let rcpts: Vec<String> = [&message.to, &message.cc, &message.bcc].into_iter()
        .flat_map(|v| jmap::parse_addresses(v)).filter_map(|v| v["email"].as_str().map(str::to_owned)).collect();
    if intent == Intent::Send && rcpts.is_empty() { return Err("Add at least one recipient.".into()); }
    let extra = if intent == Intent::Send {
        crate::identities::identity_bcc_extra(&message.to, &message.cc, &message.bcc, &ident)
    } else { Vec::new() };
    let bcc = [&message.bcc[..]].into_iter().filter(|s| !s.is_empty()).chain(extra.iter().map(String::as_str)).collect::<Vec<_>>().join(", ");
    let verb = match intent { Intent::Open => "Open a", Intent::Draft => "Save a draft", Intent::Send => "Send" };
    let subject = if message.subject.is_empty() { String::new() } else { format!(" “{}”", message.subject) };
    let recipients = [(&message.to[..], ""), (&message.cc[..], "cc "), (&bcc[..], "bcc ")]
        .into_iter().filter(|(s, _)| !s.is_empty()).map(|(s, prefix)| format!("{prefix}{s}")).collect::<Vec<_>>().join(", ");
    let to = if recipients.is_empty() { String::new() } else { format!(" to {recipients}") };
    let mut description = format!("{verb} {label}{subject}{to} from {}", message.from);
    let mut details = format!("From: {}\nSubject: {}\nTo: {}\nCc: {}\nBcc: {bcc}\n", message.from, message.subject, message.to, message.cc);
    if !message.attachments.is_empty() {
        let names = message.attachments.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
        details.push_str(&format!("Attachments: {names}\n"));
    }
    details.push('\n');
    details.push_str(&message.text);

    let mut calls = vec![];
    if intent == Intent::Open {
        description.push_str(" in the composer (not sent)");
    } else {
        let roles = t.send(ctx, false, || t.client.role_ids())?;
        let drafts = roles.get("drafts").ok_or("No Drafts folder.")?;
        let email = jmap::build_email_object(&message, &ident, drafts, true, &t.client.username)?;
        calls.push(json!(["Email/set", {"accountId": t.account, "create": {"d": email}}, "e"]));
        if intent == Intent::Send {
            let sent = roles.get("sent").ok_or("No Sent folder.")?;
            let mut submission = json!({"emailId": "#d", "identityId": message.identity_id});
            if let Some(envelope) = jmap::send_envelope(&message.from, &message.from, None, &rcpts, &extra) {
                submission["envelope"] = envelope;
            }
            let patch_key = |id: &str| id.replace('~', "~0").replace('/', "~1");
            calls.push(json!(["EmailSubmission/set", {
                "accountId": t.account, "create": {"s": submission},
                "onSuccessUpdateEmail": {"#s": {
                    (format!("mailboxIds/{}", patch_key(drafts))): null,
                    (format!("mailboxIds/{}", patch_key(sent))): true,
                    "keywords/$draft": null
                }}
            }, "s"]));
        }
    }
    a["_prepared"] = json!({
        "login": t.login, "account": t.account, "generation": t.generation(),
        "identity": message.identity_id, "from": message.from,
        "to": fields.to, "cc": fields.cc, "bcc": fields.bcc, "subject": fields.subject,
        "original": original, "details": details, "calls": calls,
        "answering": message.answering, "forwarding": message.forwarding,
    });
    Ok(description)
}

fn details(a: &Value) -> Option<String> { a["_prepared"]["details"].as_str().map(str::to_owned) }

fn target(a: &Value, ctx: &Ctx) -> Result<Target, String> {
    let p = &a["_prepared"];
    let t = mail::target_of(&*ctx.mail, str_arg(p, "login"), str_arg(p, "account"))?;
    if p["generation"].as_u64() != Some(t.generation()) { return Err(super::LOGGED_OUT.into()); }
    Ok(t)
}

fn open(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = target(a, ctx)?;
    t.send(ctx, true, || ctx.host.compose(a))?;
    Ok(Outcome::ok("Open in the composer. The user will review and send it."))
}

fn execute(a: &Value, ctx: &Ctx, send: bool) -> Result<Outcome, String> {
    let t = target(a, ctx)?;
    let p = &a["_prepared"];
    let count = if send { 2 } else { 1 };
    if t.client.max_calls() < count { return Err("The server cannot accept the complete mail request.".into()); }
    let using: Vec<&str> = t.client.caps.iter().map(String::as_str).collect();
    let responses = t.send(ctx, true, || t.client.request_using(&using, p["calls"].clone()))
        .map_err(|e| {
            if e == super::STOPPED || e == super::LOGGED_OUT { e }
            else { format!("The server did not confirm the mail request. Check the account before retrying. {e}") }
        })?;
    let response = |call: &str, method: &str| -> Result<&Value, String> {
        let r = responses.iter().find(|r| r[2] == call).ok_or("The server did not confirm the mail request. Check before retrying.")?;
        if r[0] == "error" { return Err(jmap::set_error(&r[1])); }
        if r[0] != method { return Err("The server did not confirm the mail request. Check before retrying.".into()); }
        Ok(&r[1])
    };
    jmap::created_id(response("e", "Email/set")?, "d")?;
    if !send { return Ok(Outcome::ok("Saved to Drafts.")); }
    let result = response("s", "EmailSubmission/set").and_then(|r| jmap::created_id(r, "s"));
    if let Err(e) = result {
        return Err(format!("Sending was not confirmed. The message was saved to Drafts before submission. Check Drafts and Sent before retrying. {e}"));
    }
    // Best-effort bookkeeping after confirmed submission. Failure does not make it safe to
    // submit again, and the checkpoint prevents this second request from starting after Stop.
    if let Some(id) = p["answering"].as_str() {
        let flag = if p["forwarding"] == true { "$forwarded" } else { "$answered" };
        let _ = mail::update(ctx, &t, &[id.to_owned()], &json!({(format!("keywords/{flag}")): true}));
    }
    Ok(Outcome::ok("Sent."))
}

fn save(a: &Value, ctx: &Ctx) -> Result<Outcome, String> { execute(a, ctx, false) }
fn send(a: &Value, ctx: &Ctx) -> Result<Outcome, String> { execute(a, ctx, true) }
