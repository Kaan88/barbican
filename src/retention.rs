//! Trash and Junk retention (Settings > Reading > Deleting & archiving: "Trash retention (days)"
//! and "Junk retention (days)"; Bulwark shows them as the folder's retention notice).
//!
//! Stalwart empties Trash and Junk itself only by a server-wide admin setting
//! (`expunge-trash-after`), which JMAP gives a user no way to set, so mdmail does it on sync, by
//! these rules (each tested below):
//! - only the account's Trash and Junk (found by role), and only messages that are in that folder
//!   and in no other: destroying a message takes it out of every folder, so one also kept
//!   elsewhere is never chosen;
//! - only messages received *and* first seen in that folder by mdmail more than the days ago.
//!   JMAP has no "moved here at"; the first-seen record stands in for it and is never earlier
//!   than the move, so nothing goes sooner than the setting says (a message moved while mdmail
//!   was closed goes later, never sooner). A message that leaves the folder loses its record, and
//!   one the server reports changed since the last look (Email/changes: moved out and back while
//!   mdmail was closed, or only marked read) is first seen again; when the server cannot say what
//!   changed, every record starts again;
//! - 0 or empty: off. Nothing is deleted and the folder's record is dropped;
//! - the first deletion under a setting asks (how many, which folder, how many days); the answer
//!   is kept per account and folder with the days it was for, so another number asks again, and
//!   No deletes nothing until the setting changes;
//! - just before deleting, the chosen messages are read again and chosen again by the same rule
//!   (one restored meanwhile stays), and what was deleted is said on the status line.
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

const DAY: i64 = 86_400;
/// Messages of one folder the record follows at most (beyond them nothing is deleted).
const MAX_TRACKED: usize = 20_000;

/// The roles with a retention setting, and their setting keys and names.
pub const ROLES: [(&str, &str, &str); 2] = [("trash", "retentionTrashDays", "Trash"), ("junk", "retentionJunkDays", "Junk")];

/// The days set for `role` (0: off).
pub fn days_for(s: &crate::settings::Settings, role: &str) -> i64 {
    ROLES.iter().find(|r| r.0 == role).map_or(0, |r| s.int(r.1, 0).clamp(0, crate::settings::RETENTION_MAX))
}

/// One account's record: when each message was first seen in Trash / Junk, and the user's
/// answer for each folder (the days it was given for, and yes or no).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ledger {
    pub seen: BTreeMap<String, BTreeMap<String, i64>>,
    pub answered: BTreeMap<String, (i64, bool)>,
    /// The mail state the records are up to (Email/changes since it restarts what changed).
    pub state: Option<String>,
}

/// What the user said for this folder and these days.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Consent { Ask, Yes, No }

impl Ledger {
    /// The record as its file holds it: `{"seen": {role: {id: secs}}, "answered": {role: [days, yes]}, "state": s}`.
    pub fn to_json(&self) -> Value {
        json!({"seen": self.seen, "answered": self.answered.iter().map(|(k, (d, y))| (k.clone(), json!([d, y]))).collect::<serde_json::Map<_, _>>(), "state": self.state})
    }

    /// [`Ledger::to_json`] read back; what it cannot read is left out.
    pub fn from_json(v: &Value) -> Ledger {
        let seen = v["seen"].as_object().into_iter().flatten().map(|(role, ids)| {
            (role.clone(), ids.as_object().into_iter().flatten().filter_map(|(id, t)| Some((id.clone(), t.as_i64()?))).collect())
        }).collect();
        let answered = v["answered"].as_object().into_iter().flatten()
            .filter_map(|(role, a)| Some((role.clone(), (a[0].as_i64()?, a[1].as_bool()?)))).collect();
        Ledger { seen, answered, state: v["state"].as_str().map(String::from) }
    }

    pub fn consent(&self, role: &str, days: i64) -> Consent {
        match self.answered.get(role) {
            Some(&(d, yes)) if d == days => if yes { Consent::Yes } else { Consent::No },
            _ => Consent::Ask,
        }
    }
}

/// The folder holds `ids` now (`now`, unix seconds): new ones are first seen now, ones that left
/// are forgotten (moved out and back, they start again).
pub fn note_seen(seen: &mut BTreeMap<String, i64>, ids: &[String], now: i64) {
    let here: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
    seen.retain(|id, _| here.contains(id.as_str()));
    for id in ids { seen.entry(id.clone()).or_insert(now); }
}

/// A message changed since the records were last brought up to date (in `changed`; all of them
/// when the server could not say) is first seen again `now`.
pub fn restart_changed(seen: &mut BTreeMap<String, i64>, changed: Option<&HashSet<String>>, now: i64) {
    for (id, t) in seen.iter_mut() {
        if changed.is_none_or(|c| c.contains(id)) { *t = now; }
    }
}

/// The messages of `msgs` (Email/get: id, mailboxIds, receivedAt) that retention deletes from
/// folder `folder` (its id): in that folder only, received and first seen there more than
/// `days` days before `now`. None with `days` 0 or less.
pub fn select(msgs: &[Value], folder: &str, seen: &BTreeMap<String, i64>, days: i64, now: i64) -> Vec<String> {
    if days <= 0 || folder.is_empty() { return vec![]; }
    let cutoff = now - days * DAY;
    msgs.iter().filter_map(|m| {
        let id = m["id"].as_str()?;
        let boxes = m["mailboxIds"].as_object()?;
        let only_here = boxes.iter().filter(|(_, on)| on.as_bool() == Some(true)).map(|(k, _)| k.as_str()).eq([folder]);
        let received = chrono::DateTime::parse_from_rfc3339(m["receivedAt"].as_str()?).ok()?.timestamp();
        let first = *seen.get(id)?;
        (only_here && received <= cutoff && first <= cutoff).then(|| id.to_string())
    }).collect()
}

/// What a scan found for one folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// The account (`Client::state_key`) and the folder's role, id and name.
    pub account: String,
    pub role: String,
    pub folder: String,
    pub name: String,
    pub days: i64,
    pub ids: Vec<String>,
}

fn file_for(account: &str) -> std::path::PathBuf {
    let safe: String = account.chars().map(|c| if c.is_ascii_alphanumeric() || "@._-".contains(c) { c } else { '_' }).collect();
    crate::config_dir().join("retention").join(format!("{safe}.json"))
}

pub fn load(account: &str) -> Ledger {
    std::fs::read_to_string(file_for(account)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).map(|v| Ledger::from_json(&v)).unwrap_or_default()
}

fn save(account: &str, l: &Ledger) {
    let f = file_for(account);
    if let Some(d) = f.parent() { let _ = std::fs::create_dir_all(d); }
    let _ = std::fs::write(f, l.to_json().to_string());
}

/// The user's answer for the plan's folder and days.
pub fn answer(p: &Plan, yes: bool) {
    let mut l = load(&p.account);
    l.answered.insert(p.role.clone(), (p.days, yes));
    save(&p.account, &l);
}

/// The mail state now.
fn state_now(c: &crate::jmap::Client) -> Result<String, String> {
    let r = c.call(json!([["Email/get", {"accountId": c.account, "ids": []}, "s"]]))?;
    r[0][1]["state"].as_str().map(String::from).ok_or_else(|| "The server sent no mail state.".to_string())
}

/// The messages created, changed or destroyed since `since`, and the state that runs to; None
/// for the set when there is no earlier state, or the server cannot tell any more.
fn changes(c: &crate::jmap::Client, since: Option<&str>) -> Result<(Option<HashSet<String>>, String), String> {
    let Some(mut state) = since.map(String::from) else { return Ok((None, state_now(c)?)) };
    let mut ids = HashSet::new();
    for _ in 0..20 {
        let r = c.request(json!([["Email/changes", {"accountId": c.account, "sinceState": state, "maxChanges": 5000}, "c"]]))?;
        if r[0][0] != "Email/changes" { return Ok((None, state_now(c)?)); }
        let b = &r[0][1];
        for k in ["created", "updated", "destroyed"] {
            ids.extend(b[k].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)));
        }
        state = b["newState"].as_str().ok_or("The server sent no mail state.")?.to_string();
        if b["hasMoreChanges"] != true { return Ok((Some(ids), state)); }
    }
    Ok((None, state_now(c)?))
}

/// The ids in `folder` (up to [`MAX_TRACKED`]).
fn folder_ids(c: &crate::jmap::Client, folder: &str) -> Result<Vec<String>, String> {
    let mut out = vec![];
    let page = c.max_get().clamp(50, 1000);
    loop {
        let r = c.call(json!([["Email/query", {"accountId": c.account, "filter": {"inMailbox": folder}, "position": out.len(), "limit": page}, "q"]]))?;
        let ids: Vec<String> = r[0][1]["ids"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        let n = ids.len();
        out.extend(ids);
        if n < page || out.len() >= MAX_TRACKED { break; }
    }
    out.truncate(MAX_TRACKED);
    Ok(out)
}

/// The messages `ids` as retention reads them.
fn read(c: &crate::jmap::Client, ids: &[String]) -> Result<Vec<Value>, String> {
    let ids: Vec<Value> = ids.iter().map(|i| json!(i)).collect();
    c.get_all("Email/get", &c.account, &ids, Some(&json!(["id", "mailboxIds", "receivedAt"])))
}

/// Brings the record up to date for each folder with retention on, and finds what is due
/// (blocking: a worker). Folders with retention off drop their record.
pub fn scan(c: &crate::jmap::Client, prefs: &crate::settings::Settings, now: i64) -> Result<Vec<Plan>, String> {
    let account = c.state_key();
    let mut l = load(&account);
    let before = l.clone();
    // all off: no records kept (turned on again, every message starts from then)
    if ROLES.iter().all(|r| days_for(prefs, r.0) == 0) {
        (l.seen, l.state) = (BTreeMap::new(), None);
        if l != before { save(&account, &l); }
        return Ok(vec![]);
    }
    let (changed, state) = changes(c, l.state.as_deref())?;
    l.state = Some(state);
    let roles = c.role_ids()?;
    let mut plans = vec![];
    for (role, _, name) in ROLES {
        let days = days_for(prefs, role);
        let Some(folder) = roles.get(role).filter(|_| days > 0) else { l.seen.remove(role); continue };
        let ids = folder_ids(c, folder)?;
        let seen = l.seen.entry(role.to_string()).or_default();
        restart_changed(seen, changed.as_ref(), now);
        note_seen(seen, &ids, now);
        let due: Vec<String> = ids.iter().filter(|i| seen.get(*i).is_some_and(|t| *t <= now - days * DAY)).cloned().collect();
        if due.is_empty() { continue; }
        let picked = select(&read(c, &due)?, folder, seen, days, now);
        if !picked.is_empty() {
            plans.push(Plan { account: account.clone(), role: role.into(), folder: folder.clone(), name: name.into(), days, ids: picked });
        }
    }
    if l != before { save(&account, &l); }
    Ok(plans)
}

/// Deletes the plan's messages for good once the user said yes for its folder and days: they are
/// read and chosen again first (one restored or moved meanwhile stays). The number deleted.
pub fn apply(c: &crate::jmap::Client, p: &Plan, prefs: &crate::settings::Settings, now: i64) -> Result<usize, String> {
    let l = load(&p.account);
    // the setting changed since the scan, or the answer is not yes: nothing
    if c.state_key() != p.account || days_for(prefs, &p.role) != p.days || l.consent(&p.role, p.days) != Consent::Yes { return Ok(0); }
    let empty = BTreeMap::new();
    let seen = l.seen.get(&p.role).unwrap_or(&empty);
    // one changed since the scan (restored and deleted again, say) waits for the next scan;
    // when the server cannot tell, nothing goes
    let (Some(changed), _) = changes(c, l.state.as_deref())? else { return Ok(0) };
    let mut ids = select(&read(c, &p.ids)?, &p.folder, seen, p.days, now);
    ids.retain(|i| !changed.contains(i));
    if ids.is_empty() { return Ok(0); }
    c.destroy(&ids)
}

/// The status line after a deletion.
pub fn said(p: &Plan, n: usize) -> String {
    let what = if n == 1 { "1 message".to_string() } else { format!("{n} messages") };
    format!("Deleted {what} from {} that had been there more than {} {} (Settings > Reading).", p.name, p.days, if p.days == 1 { "day" } else { "days" })
}

/// The question before the first deletion under a setting: title and text.
pub fn question(p: &Plan) -> (String, String) {
    let n = p.ids.len();
    let what = if n == 1 { "1 message has".to_string() } else { format!("{n} messages have") };
    let days = if p.days == 1 { "1 day".to_string() } else { format!("{} days", p.days) };
    (format!("Delete old mail in {}?", p.name),
     format!("{what} been in {} for more than {days}.\nmdmail deletes such messages for good from now on,\neach time it syncs. This cannot be undone.", p.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn at(secs: i64) -> String { chrono::DateTime::from_timestamp(secs, 0).unwrap().to_rfc3339() }
    fn msg(id: &str, boxes: &[&str], received: i64) -> Value {
        let b: serde_json::Map<String, Value> = boxes.iter().map(|x| (x.to_string(), json!(true))).collect();
        json!({"id": id, "mailboxIds": b, "receivedAt": at(received)})
    }
    fn seen(pairs: &[(&str, i64)]) -> BTreeMap<String, i64> { pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect() }

    #[test]
    fn only_messages_in_trash_alone_and_older_than_the_days_by_both_clocks() {
        let old = NOW - 40 * DAY;
        let msgs = [
            msg("a", &["trash"], old),                  // in Trash only, received and seen 40 days ago: goes
            msg("b", &["trash", "inbox"], old),         // also in the Inbox: destroying it would take it from there
            msg("c", &["inbox"], old),                  // not in Trash at all
            msg("d", &["trash"], NOW - 10 * DAY),        // received 10 days ago
            msg("e", &["trash"], old),                  // received long ago but moved here 5 days ago
            msg("f", &["trash"], old),                  // never seen by mdmail in Trash
            msg("g", &["junk"], old),                   // Junk's, not Trash's
        ];
        let s = seen(&[("a", old), ("b", old), ("c", old), ("d", old), ("e", NOW - 5 * DAY), ("g", old)]);
        assert_eq!(select(&msgs, "trash", &s, 30, NOW), ["a"]);
        // exactly at the limit counts; a second less does not
        let edge = [msg("h", &["trash"], NOW - 30 * DAY)];
        assert_eq!(select(&edge, "trash", &seen(&[("h", NOW - 30 * DAY)]), 30, NOW), ["h"]);
        assert!(select(&edge, "trash", &seen(&[("h", NOW - 30 * DAY + 1)]), 30, NOW).is_empty());
        // off (0, negative), or no folder: nothing
        assert!(select(&msgs, "trash", &s, 0, NOW).is_empty());
        assert!(select(&msgs, "trash", &s, -3, NOW).is_empty());
        assert!(select(&msgs, "", &s, 30, NOW).is_empty());
        // a mailboxIds entry set to false is not a folder it is in; a broken date is never chosen
        let mut x = msg("i", &["trash"], old);
        x["mailboxIds"]["inbox"] = json!(false);
        let bad = json!({"id": "j", "mailboxIds": {"trash": true}, "receivedAt": "yesterday"});
        assert_eq!(select(&[x, bad], "trash", &seen(&[("i", old), ("j", old)]), 30, NOW), ["i"]);
    }

    #[test]
    fn the_record_follows_the_folder() {
        let mut s = seen(&[("a", 100), ("gone", 100)]);
        note_seen(&mut s, &["a".into(), "new".into()], 500);
        assert_eq!(s, seen(&[("a", 100), ("new", 500)]));
        // moved out and back: it starts again
        note_seen(&mut s, &["new".into()], 600);
        note_seen(&mut s, &["new".into(), "a".into()], 700);
        assert_eq!(s, seen(&[("a", 700), ("new", 500)]));
    }

    #[test]
    fn a_message_changed_since_the_last_look_starts_again() {
        let mut s = seen(&[("a", 100), ("b", 100)]);
        let changed: HashSet<String> = ["b".to_string(), "elsewhere".to_string()].into_iter().collect();
        restart_changed(&mut s, Some(&changed), 900);
        assert_eq!(s, seen(&[("a", 100), ("b", 900)]));
        // the server could not say: every one starts again
        restart_changed(&mut s, None, 1000);
        assert_eq!(s, seen(&[("a", 1000), ("b", 1000)]));
        // and is then not old enough to go
        let m = [msg("a", &["trash"], NOW - 90 * DAY)];
        assert!(select(&m, "trash", &seen(&[("a", NOW)]), 30, NOW).is_empty());
    }

    #[test]
    fn an_answer_holds_for_its_folder_and_days_only() {
        let mut l = Ledger::default();
        assert_eq!(l.consent("trash", 30), Consent::Ask);
        l.answered.insert("trash".into(), (30, true));
        l.answered.insert("junk".into(), (7, false));
        assert_eq!(l.consent("trash", 30), Consent::Yes);
        assert_eq!(l.consent("trash", 14), Consent::Ask, "another number asks again");
        assert_eq!(l.consent("junk", 7), Consent::No);
        assert_eq!(l.consent("junk", 8), Consent::Ask);
        let p = Plan { account: "a".into(), role: "trash".into(), folder: "t".into(), name: "Trash".into(), days: 30, ids: vec!["1".into(), "2".into()] };
        let (title, text) = question(&p);
        assert_eq!(title, "Delete old mail in Trash?");
        assert!(text.starts_with("2 messages have been in Trash for more than 30 days.") && text.contains("cannot be undone"), "{text}");
        assert_eq!(said(&p, 1), "Deleted 1 message from Trash that had been there more than 30 days (Settings > Reading).");
    }

    #[test]
    fn the_record_reads_back() {
        let mut l = Ledger { state: Some("s1".into()), ..Default::default() };
        l.seen.insert("trash".into(), seen(&[("a", 5), ("b", 7)]));
        l.answered.insert("junk".into(), (7, false));
        assert_eq!(Ledger::from_json(&l.to_json()), l);
        assert_eq!(Ledger::from_json(&json!("broken")), Ledger::default());
    }

    #[test]
    fn the_setting_reads_as_days() {
        let s = crate::settings::Settings::with_prefs([("retentionTrashDays".to_string(), json!(30)), ("retentionJunkDays".to_string(), json!(99_999))].into_iter().collect());
        assert_eq!((days_for(&s, "trash"), days_for(&s, "junk"), days_for(&s, "inbox")), (30, 3650, 0));
        assert_eq!(days_for(&crate::settings::Settings::with_prefs(Default::default()), "trash"), 0);
    }
}
