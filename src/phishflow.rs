//! "Report phishing" for one or several messages, from the message list's menu, the selection
//! bar and the reader (Bulwark components/email/message-actions.ts and mv-list-toolbar.tsx offer
//! it for the selection, phishing-report-host.tsx asks, lib/phishing-report-flow.ts reports and
//! undoes, locales phishing_report.*).
//!
//! * Asks once for the whole selection ("Report phishing?" with the address), then sends one
//!   report per message (phish.rs); the reports never go as one mail.
//! * Each reported message moves to Junk with `$junk $phishing` and read; a message whose move
//!   failed keeps the keyword alone, so its links are still off.
//! * The toast offers Undo while it shows: the messages go back to the folder they were in with
//!   `$junk` and `$phishing` cleared; the reports already sent are not recalled.
//! * A message in a shared account is not reported (its report would go out in the login's own
//!   name); the user is told, not silently refused.
//!
//! The safety rules of phish.rs stay: the address is only the one in Settings, nothing is sent
//! to an address a message names, and links of a reported message are turned off.
use crate::jmap::Client;
use crate::phish::{self, Failure, Setup};
use crate::mail;
use serde_json::Value;
use std::sync::Arc;

/// What a selection holds, for "Report phishing".
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// Rows that can be reported.
    pub ok: Vec<String>,
    /// Rows of a shared account.
    pub shared: usize,
    /// Rows of another signed-in login (unified inbox): its report would go out in this login's name.
    pub other: usize,
    /// Rows that cannot be reported: sent, drafts, scheduled, already reported, gone from the list.
    pub skipped: usize,
}

/// Sort `rows` (list row id, the message if the list still holds it, the roles of its folders);
/// `active`: the login reporting.
pub fn plan(rows: &[(String, Option<Value>, Vec<String>)], active: &str) -> Plan {
    let mut p = Plan::default();
    for (id, m, roles) in rows {
        if mail::shared_account(id).is_some() { p.shared += 1; }
        else if mail::owner(id).is_some_and(|o| o != active) { p.other += 1; }
        else if m.as_ref().is_some_and(|m| phish::is_reportable(m, roles)) { p.ok.push(id.clone()); }
        else { p.skipped += 1; }
    }
    p
}

fn plural<'a>(n: usize, one: &'a str, other: &'a str) -> &'a str { if n == 1 { one } else { other } }

pub const NO_ADDRESS: &str = "Set an address under Settings > Privacy & security to report phishing.";

/// Why nothing is reported (the toast of a click that has nothing to report).
pub fn nothing_text(p: &Plan) -> String {
    let mut parts = vec![];
    if p.other > 0 { parts.push(format!("{} of another account can't be reported from here. Switch to that account to report {}.", plural(p.other, "A message", "Messages"), plural(p.other, "it", "them"))); }
    if p.shared > 0 { parts.push(format!("{} in a shared account can't be reported from here.", plural(p.shared, "A message", "Messages"))); }
    if p.skipped > 0 || parts.is_empty() { parts.push("Sent, draft and already reported messages can't be reported.".to_string()); }
    parts.join(" ")
}

/// The question (Bulwark `confirm_message`).
pub fn confirm_text(address: &str, count: usize) -> String {
    if count == 1 { format!("The message goes to {address} and moves to Spam.") }
    else { format!("Each of the {count} messages goes to {address} as its own report and moves to Spam.") }
}

/// What the confirmation says is left out of a selection (nothing: empty).
pub fn left_out_text(p: &Plan) -> String {
    let n = p.other + p.shared + p.skipped;
    if n == 0 { return String::new(); }
    let why = if p.other > 0 { "another account, shared account, sent, draft or already reported" } else { "shared account, sent, draft or already reported" };
    format!("{n} {} left out ({why}).", plural(n, "message is", "messages are"))
}

/// The toast of a finished run (Bulwark `done`, `not_moved`, `failed`). `not_moved` and `failed`
/// are the reasons, one per message.
pub fn outcome_text(address: &str, moved: usize, not_moved: &[String], failed: &[String]) -> String {
    let mut parts: Vec<String> = vec![];
    if moved > 0 {
        parts.push(if moved == 1 { format!("Reported to {address} and moved to Spam.") }
                   else { format!("{moved} messages reported to {address} and moved to Spam.") });
    }
    if let Some(first) = not_moved.first() {
        let n = not_moved.len();
        parts.push(if n == 1 { format!("Reported to {address}, but the message couldn't be moved to Spam: {first}") }
                   else { format!("Reported to {address}, but {n} messages couldn't be moved to Spam: {first}") });
    }
    if let Some(first) = failed.first() {
        let n = failed.len();
        parts.push(if n == 1 { format!("The message couldn't be reported: {first}") } else { format!("{n} messages couldn't be reported: {first}") });
    }
    parts.join(" ")
}

/// The toast after Undo (Bulwark `undone`, `undo_failed`).
pub fn undone_text(back: usize) -> String {
    match back {
        0 => "Couldn't move it back.".to_string(),
        1 => "Moved back. The report was already sent.".to_string(),
        _ => "Moved back. The reports were already sent.".to_string(),
    }
}

/// The rows of `ids` the list holds, with the roles of their folders.
fn rows_of(ids: &[String]) -> Vec<(String, Option<Value>, Vec<String>)> {
    ids.iter().map(|id| {
        let m = mail::email(id);
        let roles = m.as_ref().and_then(|m| m["mailboxIds"].as_object()).map(|o| o.keys().map(|k| mail::mailbox_role(k)).collect()).unwrap_or_default();
        (id.clone(), m, roles)
    }).collect()
}

/// What a click on "Report phishing" does for `ids`.
pub enum Ask {
    /// Nothing to ask: say this.
    Say(String),
    /// Ask whether to report (address, how many, what is left out).
    Confirm { address: String, count: usize, left_out: String },
}

pub fn prepare(ids: &[String]) -> Ask {
    let Some(setup) = phish::setup_from_settings() else { return Ask::Say(NO_ADDRESS.into()) };
    let p = plan(&rows_of(ids), &crate::unified::active_user());
    if p.ok.is_empty() { return Ask::Say(nothing_text(&p)); }
    Ask::Confirm { address: setup.address, count: p.ok.len(), left_out: left_out_text(&p) }
}

// ---------------------------------------------------------------- Undo

/// A reported message to take back.
pub struct UndoItem { pub client: Arc<Client>, pub id: String, pub origin: String }

/// Take the reported messages back (to the folder they were in, `$junk` and `$phishing`
/// cleared); returns how many went back. Blocking: run off the UI thread.
pub fn undo_all(items: &[UndoItem]) -> usize {
    items.iter().filter(|i| undo_one(i).is_ok()).count()
}

fn undo_one(i: &UndoItem) -> Result<(), String> {
    let junk = i.client.role_ids()?.get("junk").cloned();
    // only a message that is still in Junk goes back: one the user filed elsewhere since stays
    let got = i.client.call(serde_json::json!([["Email/get", {"accountId": i.client.account, "ids": [i.id], "properties": ["mailboxIds"]}, "g"]]))?;
    let still = got.first().map(|x| &x[1]["list"][0]["mailboxIds"]).and_then(|m| junk.as_ref().map(|j| m[j.as_str()].as_bool() == Some(true))).unwrap_or(false);
    if !still { return Err("The message is no longer in Spam.".into()); }
    let r = i.client.call(phish::undo_call(&i.client.account, &i.id, &i.origin, junk.as_deref()))?;
    match r.first().and_then(|x| x[1]["notUpdated"].get(&i.id)).filter(|e| !e.is_null()) {
        Some(e) => Err(crate::jmap::set_error(e)),
        None => Ok(()),
    }
}

// ---------------------------------------------------------------- the run

pub struct Job { row: String, client: Arc<Client>, msg: Value, origin: Option<String> }

impl Job {
    pub fn for_row(row: String, client: Arc<Client>, mut msg: Value) -> Self {
        let origin = phish::origin_mailbox(&msg);
        msg["id"] = Value::String(crate::unified::real_id(&row).to_string());
        Self { row, client, msg, origin }
    }
}

/// The toast shown while the reports go out.
pub fn reporting_text(n: usize) -> String {
    format!("Reporting {n} message{}…", if n == 1 { "" } else { "s" })
}

/// One report's result.
pub struct Done { row: String, client: Arc<Client>, id: String, origin: Option<String>, res: Result<(), Failure>, skipped: bool }

/// Send one report per job and file each in Junk. Blocking: run off the UI thread.
pub fn report_jobs(setup: &Setup, jobs: Vec<Job>) -> Vec<Done> {
    jobs.into_iter().map(|j| {
        let id = j.msg["id"].as_str().unwrap_or("").to_string();
        // judged by this login's own folders, before anything is sent (the list's roles are the
        // open account's): a Sent, Drafts or Scheduled message of another login is not reported
        if j.client.role_ids().is_ok_and(|roles| phish::in_own_mail(&j.msg, &roles)) {
            return Done { row: j.row, client: j.client, id, origin: j.origin, res: Ok(()), skipped: true };
        }
        let res = phish::report(&j.client, &j.msg, setup);
        // reported but not filed: the keyword alone still turns the links off
        if matches!(res, Err(Failure::NotMoved(_))) { let _ = j.client.set_keyword(std::slice::from_ref(&id), phish::KEYWORD, true); }
        Done { row: j.row, client: j.client, id, origin: j.origin, res, skipped: false }
    }).collect()
}

/// What a finished run comes to.
pub struct Outcome {
    /// The toast.
    pub text: String,
    /// Rows filed in Junk, with their clients.
    pub filed: Vec<(Arc<Client>, String)>,
    /// Rows reported but not moved: they carry `$phishing` alone.
    pub not_moved: Vec<String>,
    /// What the toast's Undo takes back.
    pub undo: Vec<UndoItem>,
}

/// Sum up the results of a run (`failed`: the reasons of rows that could not be tried).
pub fn outcome(setup: &Setup, done: Vec<Done>, mut failed: Vec<String>) -> Outcome {
    let (mut filed, mut undo, mut not_moved, mut reasons, mut skipped) = (vec![], vec![], vec![], vec![], 0usize);
    for d in done {
        if d.skipped { skipped += 1; continue; }
        match d.res {
            Ok(()) => {
                filed.push((d.client.clone(), d.row.clone()));
                if let Some(origin) = d.origin { undo.push(UndoItem { client: d.client, id: d.id, origin }); }
            }
            Err(Failure::NotMoved(e)) => { not_moved.push(d.row); reasons.push(e); }
            Err(Failure::NotReported(e)) => failed.push(e),
        }
    }
    let mut text = outcome_text(&setup.address, filed.len(), &reasons, &failed);
    if skipped > 0 {
        let note = format!("{skipped} sent, draft or scheduled message{} left out.", if skipped == 1 { " was" } else { "s were" });
        text = if text.is_empty() { note } else { format!("{text} {note}") };
    }
    Outcome { text, filed, not_moved, undo }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(blob: bool) -> Value {
        let mut m = json!({"id": "m", "keywords": {"$seen": true}, "mailboxIds": {"i": true}});
        if blob { m["blobId"] = json!("b"); }
        m
    }
    fn row(id: &str, m: Option<Value>, roles: &[&str]) -> (String, Option<Value>, Vec<String>) {
        (id.to_string(), m, roles.iter().map(|r| r.to_string()).collect())
    }

    #[test]
    fn a_selection_is_sorted_into_what_can_be_reported() {
        let shared = crate::unified::row_id("ann@example.test", Some("acct-g"), "s1");
        let other = crate::unified::row_id("bob@example.test", None, "o1");
        let mine = crate::unified::row_id("me@example.test", None, "m1");
        let mut reported = msg(true);
        reported["keywords"]["$phishing"] = json!(true);
        let p = plan(&[
            row("a", Some(msg(true)), &["inbox"]),
            row(&shared, Some(msg(true)), &["inbox"]),
            row("sent", Some(msg(true)), &["sent"]),
            row("again", Some(reported), &["inbox"]),
            row("gone", None, &[]),
            row("noblob", Some(msg(false)), &["inbox"]),
            row("b", Some(msg(true)), &["junk"]),
            row(&other, Some(msg(true)), &["inbox"]),
            row(&mine, Some(msg(true)), &["inbox"]),
        ], "me@example.test");
        assert_eq!(p.ok, vec!["a".to_string(), "b".to_string(), mine.clone()]);
        assert_eq!((p.other, p.shared, p.skipped), (1, 1, 4));
        assert_eq!(plan(&[], "me@example.test"), Plan::default());
    }

    #[test]
    fn what_is_said_when_nothing_can_be_reported() {
        assert_eq!(nothing_text(&Plan { shared: 1, ..Plan::default() }), "A message in a shared account can't be reported from here.");
        assert_eq!(nothing_text(&Plan { shared: 3, ..Plan::default() }), "Messages in a shared account can't be reported from here.");
        assert_eq!(nothing_text(&Plan { skipped: 2, ..Plan::default() }), "Sent, draft and already reported messages can't be reported.");
        assert!(nothing_text(&Plan { shared: 1, skipped: 1, ..Plan::default() }).contains("shared account") && nothing_text(&Plan { shared: 1, skipped: 1, ..Plan::default() }).contains("Sent, draft"));
        assert_eq!(left_out_text(&Plan { ok: vec!["a".into()], ..Plan::default() }), "");
        assert_eq!(left_out_text(&Plan { ok: vec!["a".into()], shared: 1, skipped: 1, ..Plan::default() }), "2 messages are left out (shared account, sent, draft or already reported).");
        assert!(left_out_text(&Plan { shared: 1, ..Plan::default() }).starts_with("1 message is left out"));
        // another login's row: its own reason, not the sent/draft one
        assert_eq!(nothing_text(&Plan { other: 1, ..Plan::default() }), "A message of another account can't be reported from here. Switch to that account to report it.");
        assert!(!nothing_text(&Plan { other: 2, ..Plan::default() }).contains("Sent, draft"));
        assert_eq!(left_out_text(&Plan { ok: vec!["a".into()], other: 1, ..Plan::default() }), "1 message is left out (another account, shared account, sent, draft or already reported).");
    }

    #[test]
    fn the_question_names_the_address_and_the_count() {
        assert_eq!(confirm_text("sec@example.test", 1), "The message goes to sec@example.test and moves to Spam.");
        assert_eq!(confirm_text("sec@example.test", 3), "Each of the 3 messages goes to sec@example.test as its own report and moves to Spam.");
    }

    #[test]
    fn the_toast_follows_bulwark() {
        let a = "sec@example.test";
        assert_eq!(outcome_text(a, 1, &[], &[]), "Reported to sec@example.test and moved to Spam.");
        assert_eq!(outcome_text(a, 3, &[], &[]), "3 messages reported to sec@example.test and moved to Spam.");
        assert_eq!(outcome_text(a, 0, &["No Spam folder".into()], &[]), "Reported to sec@example.test, but the message couldn't be moved to Spam: No Spam folder");
        assert!(outcome_text(a, 1, &["x".into(), "y".into()], &[]).contains("but 2 messages couldn't be moved to Spam: x"));
        assert_eq!(outcome_text(a, 0, &[], &["Refused".into()]), "The message couldn't be reported: Refused");
        // some of each: everything is said
        let t = outcome_text(a, 2, &[], &["a".into(), "b".into()]);
        assert!(t.starts_with("2 messages reported") && t.ends_with("2 messages couldn't be reported: a"));
        assert_eq!(undone_text(0), "Couldn't move it back.");
        assert_eq!(undone_text(1), "Moved back. The report was already sent.");
        assert_eq!(undone_text(4), "Moved back. The reports were already sent.");
    }
}
