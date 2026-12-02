//! Trash and Junk retention (Settings > Reading > Deleting & archiving: "Trash retention (days)"
//! and "Junk retention (days)"; Bulwark shows them as the folder's retention notice).
//!
//! Stalwart empties Trash and Junk itself only by a server-wide admin setting
//! (`expunge-trash-after`), which JMAP gives a user no way to set, so mdmail does it on sync.
//! Deleting is for good, so (each rule tested below):
//! - it only ever starts from the user's own act in mdmail: setting the days in mdmail's
//!   Settings and saying yes to the question, or "Turn on" in the Trash / Junk note and yes. The
//!   answer is kept on this computer only (`consent.json`, never synced) with the days it was
//!   for: a value that arrives by settings sync or an import (Bulwark's was only a note) never
//!   deletes anything, and another number needs another yes. Nothing asks by itself;
//! - only the account's Trash and Junk (by role, read fresh each time, never a cached map), and
//!   only messages in that folder and no other: destroying a message takes it out of every
//!   folder, so one also kept elsewhere is never chosen;
//! - only messages received *and* first seen in that folder by mdmail more than the days ago.
//!   JMAP has no "moved here at"; the first-seen record stands in for it and is never earlier
//!   than the move, so nothing goes sooner than the setting says. A message that leaves the
//!   folder loses its record; one the server reports changed since the last look (Email/changes,
//!   Stalwart's backwards states included) is first seen again; when the server cannot say what
//!   changed, every record starts again;
//! - the clock: nothing is deleted when this computer's time is before the last look, or more
//!   than [`CLOCK_SLACK`] ahead of the server's (its HTTP Date), or the server's is unknown;
//! - just before deleting, the messages are read again and chosen again, anything changed
//!   since the last look is left, and the destroy carries `ifInState` (the state of that read):
//!   a message restored in between makes the server refuse, and the next look tries again. Not
//!   while the account has mail writes waiting (a move back to the Inbox may be one);
//! - one look at a time in this process, and the record file is read, changed and written under
//!   one lock; the file is per account, named by a hash of its key.
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

const DAY: i64 = 86_400;
/// Messages of one folder the record follows at most (beyond them nothing is deleted).
const MAX_TRACKED: usize = 20_000;
/// How far this computer's clock may run ahead of the server's before nothing is deleted.
pub const CLOCK_SLACK: i64 = 10 * 60;

/// The roles with a retention setting, and their setting keys and names.
pub const ROLES: [(&str, &str, &str); 2] = [("trash", "retentionTrashDays", "Trash"), ("junk", "retentionJunkDays", "Junk")];

/// The days set for `role` (0: off).
pub fn days_for(s: &crate::settings::Settings, role: &str) -> i64 {
    ROLES.iter().find(|r| r.0 == role).map_or(0, |r| s.int(r.1, 0).clamp(0, crate::settings::RETENTION_MAX))
}

/// The folder name of a role ("Trash", "Junk").
pub fn name_of(role: &str) -> &'static str { ROLES.iter().find(|r| r.0 == role).map_or("", |r| r.2) }

/// The role whose setting `key` is.
pub fn role_of_key(key: &str) -> Option<&'static str> { ROLES.iter().find(|r| r.1 == key).map(|r| r.0) }

/// The read-change-write lock of every retention file, and the one-look-at-a-time flag.
static FILES: Mutex<()> = Mutex::new(());
static LOOKING: AtomicBool = AtomicBool::new(false);

fn lock() -> std::sync::MutexGuard<'static, ()> { FILES.lock().unwrap_or_else(|e| e.into_inner()) }

fn dir() -> std::path::PathBuf { crate::config_dir().join("retention") }

fn write_json(path: &std::path::Path, v: &Value) {
    if let Some(d) = path.parent() { let _ = std::fs::create_dir_all(d); }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() { let _ = std::fs::rename(&tmp, path); }
}

fn read_json(path: &std::path::Path) -> Value {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
}

// ---------------------------------------------------------------- the user's yes

/// What the user turned on in mdmail on this computer: role -> days.
pub type Consent = BTreeMap<String, i64>;

/// The user's answers (read once, then kept: only `set_consent` changes them).
static CONSENT: Mutex<Option<Consent>> = Mutex::new(None);

pub fn consent() -> Consent {
    let mut c = CONSENT.lock().unwrap_or_else(|e| e.into_inner());
    if c.is_none() {
        let _g = lock();
        *c = Some(consent_from(&read_json(&dir().join("consent.json"))));
    }
    c.clone().unwrap_or_default()
}

fn consent_from(v: &Value) -> Consent {
    v.as_object().into_iter().flatten().filter_map(|(k, d)| Some((k.clone(), d.as_i64()?))).collect()
}

/// The user said yes (Some(days)) or turned it off (None) for `role`.
pub fn set_consent(role: &str, days: Option<i64>) {
    let _g = lock();
    let f = dir().join("consent.json");
    let mut c = consent_from(&read_json(&f));
    match days { Some(d) if d > 0 => { c.insert(role.into(), d); } _ => { c.remove(role); } }
    write_json(&f, &json!(c));
    *CONSENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(c);
}

/// The days deletion is on for `role`: the setting's, when the user said yes to exactly them
/// here. A setting alone (synced, imported) is never enough.
pub fn enabled(prefs: &crate::settings::Settings, consent: &Consent, role: &str) -> Option<i64> {
    let d = days_for(prefs, role);
    (d > 0 && consent.get(role) == Some(&d)).then_some(d)
}

/// The line in the head of Trash or Junk: Bulwark's notice once deleting is on, else the offer
/// to turn it on (with the days set), else nothing.
#[derive(Clone, Debug, PartialEq)]
pub enum Note { None, On(i64), Offer(i64) }

pub fn note(prefs: &crate::settings::Settings, consent: &Consent, role: &str) -> Note {
    match (days_for(prefs, role), enabled(prefs, consent, role)) {
        (0, _) => Note::None,
        (d, Some(_)) => Note::On(d),
        (d, None) => Note::Offer(d),
    }
}

impl Note {
    pub fn text(&self) -> String {
        match self {
            Note::None => String::new(),
            Note::On(d) => crate::glance::retention_line(*d),
            Note::Offer(d) => format!("Delete messages here after {d} {}?", if *d == 1 { "day" } else { "days" }),
        }
    }
}

/// The question that turns deletion on: title and text.
pub fn question(role: &str, days: i64) -> (String, String) {
    let name = name_of(role);
    let d = if days == 1 { "1 day".to_string() } else { format!("{days} days") };
    (format!("Delete old mail in {name}?"),
     format!("Messages in {name} for more than {d} are deleted\nfor good each time mdmail syncs, starting now.\nThis cannot be undone."))
}

// ---------------------------------------------------------------- the record

/// One account's record: when each message was first seen in a folder (keyed by role and
/// folder id), the mail state that is up to, and when the last look was (this computer's time).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ledger {
    pub seen: BTreeMap<String, BTreeMap<String, i64>>,
    pub state: Option<String>,
    pub last_look: Option<i64>,
}

/// The record's key of a folder.
pub fn seen_key(role: &str, folder: &str) -> String { format!("{role}:{folder}") }

impl Ledger {
    pub fn to_json(&self) -> Value { json!({"seen": self.seen, "state": self.state, "lastLook": self.last_look}) }

    /// [`Ledger::to_json`] read back; what it cannot read is left out.
    pub fn from_json(v: &Value) -> Ledger {
        let seen = v["seen"].as_object().into_iter().flatten().map(|(k, ids)| {
            (k.clone(), ids.as_object().into_iter().flatten().filter_map(|(id, t)| Some((id.clone(), t.as_i64()?))).collect())
        }).collect();
        Ledger { seen, state: v["state"].as_str().map(String::from), last_look: v["lastLook"].as_i64() }
    }
}

/// The record file of an account (`Client::state_key`): its name is a hash of the key, so two
/// accounts never share one and nothing of the address is in the name.
pub fn file_for(account: &str) -> std::path::PathBuf {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(account.as_bytes());
    dir().join(format!("{}.json", h.iter().take(16).map(|b| format!("{b:02x}")).collect::<String>()))
}

fn load(account: &str) -> Ledger { Ledger::from_json(&read_json(&file_for(account))) }
fn save(account: &str, l: &Ledger) { write_json(&file_for(account), &l.to_json()); }

/// The folder holds `ids` now (`now`, unix seconds): new ones are first seen now, ones that left
/// are forgotten (moved out and back, they start again).
pub fn note_seen(seen: &mut BTreeMap<String, i64>, ids: &[String], now: i64) {
    let here: HashSet<&str> = ids.iter().map(String::as_str).collect();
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

/// Whether this computer's clock may be trusted to delete: not before the last look, and not
/// more than [`CLOCK_SLACK`] ahead of the server's time (unknown: no).
pub fn clock_ok(now: i64, last_look: Option<i64>, server_now: Option<i64>) -> bool {
    last_look.is_none_or(|l| now >= l) && server_now.is_some_and(|s| now <= s + CLOCK_SLACK)
}

/// What a look found for one folder.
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

// ---------------------------------------------------------------- the server

/// The Trash / Junk folders now: role -> id, read now (never the client's cached map).
fn roles_now(c: &crate::jmap::Client) -> Result<BTreeMap<String, String>, String> {
    let r = c.call(json!([["Mailbox/get", {"accountId": c.account, "ids": null, "properties": ["id", "role"]}, "m"]]))?;
    Ok(r[0][1]["list"].as_array().into_iter().flatten()
        .filter_map(|m| Some((m["role"].as_str()?.to_string(), m["id"].as_str()?.to_string())))
        .filter(|(role, _)| ROLES.iter().any(|r| r.0 == role)).collect())
}

/// The mail state now.
fn state_now(c: &crate::jmap::Client) -> Result<String, String> {
    let r = c.call(json!([["Email/get", {"accountId": c.account, "ids": []}, "s"]]))?;
    r[0][1]["state"].as_str().map(String::from).ok_or_else(|| "The server sent no mail state.".to_string())
}

/// The messages created, changed or destroyed since `since`, and the state that runs to; None
/// for the set when there is no earlier state or the server cannot tell (`Client::changes`:
/// cannotCalculateChanges, a Stalwart state that went backwards).
fn changes(c: &crate::jmap::Client, since: Option<&str>) -> Result<(Option<HashSet<String>>, String), String> {
    let Some(mut state) = since.map(String::from) else { return Ok((None, state_now(c)?)) };
    let mut ids = HashSet::new();
    for _ in 0..20 {
        let Some(ch) = c.changes("Email", &c.account, &state, Some(5000))? else { return Ok((None, state_now(c)?)) };
        ids.extend(ch.created.into_iter().chain(ch.updated).chain(ch.destroyed));
        state = ch.new_state;
        if !ch.has_more { return Ok((Some(ids), state)); }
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

/// The messages `ids` as retention reads them, and the mail state of that read (None when the
/// state moved between its parts: nothing can be destroyed against it).
fn read(c: &crate::jmap::Client, ids: &[String]) -> Result<(Vec<Value>, Option<String>), String> {
    let mut list = vec![];
    let mut state: Option<String> = None;
    let mut same = true;
    for chunk in ids.chunks(c.max_get().max(1)) {
        let r = c.call(json!([["Email/get", {"accountId": c.account, "ids": chunk, "properties": ["id", "mailboxIds", "receivedAt"]}, "g"]]))?;
        let s = r[0][1]["state"].as_str().map(String::from);
        if state.is_some() && s != state { same = false; }
        if state.is_none() { state = s; }
        list.extend(r[0][1]["list"].as_array().cloned().unwrap_or_default());
    }
    Ok((list, state.filter(|_| same)))
}

/// What a deletion did: how many went, and why it stopped early (None: all of them went).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Done { pub deleted: usize, pub stopped: Option<String> }

/// Destroys `ids` in chunks, each only while the account is still in `state` (`ifInState`; each
/// answer's newState is the next chunk's). A refusal or an error stops it: what went is told.
pub fn destroy_in_state(c: &crate::jmap::Client, ids: &[String], state: &str) -> Done {
    let mut done = Done::default();
    let mut state = state.to_string();
    for chunk in ids.chunks(c.max_set()) {
        let r = match c.request(json!([["Email/set", {"accountId": c.account, "ifInState": state, "destroy": chunk}, "d"]])) {
            Ok(r) => r,
            Err(e) => { done.stopped = Some(e); return done; }
        };
        let Some(r) = r.first() else { done.stopped = Some("The server sent no answer.".into()); return done };
        if r[0] == "error" {
            done.stopped = Some(if r[1]["type"] == "stateMismatch" { "the mail changed meanwhile; the next look tries again".into() } else { r[1]["description"].as_str().or(r[1]["type"].as_str()).unwrap_or("the server refused").to_string() });
            return done;
        }
        done.deleted += r[1]["destroyed"].as_array().map_or(0, |a| a.len());
        if r[1]["notDestroyed"].as_object().is_some_and(|o| !o.is_empty()) {
            done.stopped = Some("the server kept some of them".into());
            return done;
        }
        match r[1]["newState"].as_str() { Some(s) => state = s.to_string(), None => { done.stopped = Some("the server sent no new state".into()); return done; } }
    }
    done
}

/// Ends a look (the flag) when dropped.
struct Looking;
impl Drop for Looking { fn drop(&mut self) { LOOKING.store(false, Ordering::SeqCst); } }

/// Why a look did not run.
pub const CLOCK_REFUSED: &str = "Trash and Junk retention waits: this computer's clock is behind its last look or ahead of the mail server's.";

/// Brings the record up to date for each folder with days set, and finds what is due where the
/// user turned deletion on (blocking: a worker). Nothing when another look runs. Folders with
/// no days set drop their record.
pub fn scan(c: &crate::jmap::Client, prefs: &crate::settings::Settings, consent: &Consent, now: i64) -> Result<Vec<Plan>, String> {
    if LOOKING.swap(true, Ordering::SeqCst) { return Ok(vec![]); }
    let _looking = Looking;
    let account = c.state_key();
    let _g = lock();
    let mut l = load(&account);
    let before = l.clone();
    // nothing set: no records kept (set again, every message starts from then)
    if ROLES.iter().all(|r| days_for(prefs, r.0) == 0) {
        l = Ledger::default();
        if l != before { save(&account, &l); }
        return Ok(vec![]);
    }
    let (changed, state) = changes(c, l.state.as_deref())?;
    // the clock went back: the records are not trusted to it (nothing written, nothing deleted)
    if l.last_look.is_some_and(|t| now < t) { return Err(CLOCK_REFUSED.into()); }
    let roles = roles_now(c)?;
    let mut plans = vec![];
    let mut keep: BTreeMap<String, BTreeMap<String, i64>> = BTreeMap::new();
    for (role, _, name) in ROLES {
        let days = days_for(prefs, role);
        let Some(folder) = roles.get(role).filter(|_| days > 0) else { continue };
        let key = seen_key(role, folder);
        let mut seen = l.seen.remove(&key).unwrap_or_default();
        let ids = folder_ids(c, folder)?;
        restart_changed(&mut seen, changed.as_ref(), now);
        note_seen(&mut seen, &ids, now);
        if enabled(prefs, consent, role) == Some(days) && clock_ok(now, l.last_look, c.server_now()) {
            let due: Vec<String> = ids.iter().filter(|i| seen.get(*i).is_some_and(|t| *t <= now - days * DAY)).cloned().collect();
            if !due.is_empty() {
                let picked = select(&read(c, &due)?.0, folder, &seen, days, now);
                if !picked.is_empty() {
                    plans.push(Plan { account: account.clone(), role: role.into(), folder: folder.clone(), name: name.into(), days, ids: picked });
                }
            }
        }
        keep.insert(key, seen);
    }
    // a folder whose role moved, or with no days set any more, keeps nothing
    l.seen = keep;
    l.state = Some(state);
    l.last_look = Some(now);
    if l != before { save(&account, &l); }
    Ok(plans)
}

/// Deletes the plan's messages for good, when every rule still holds: the user's yes for these
/// days, the role still that folder, the clock, no mail writes waiting for the account; the
/// messages are read and chosen again, anything changed since the last look is left, and the
/// destroy is refused by the server if the mail changed after that read.
pub fn apply(c: &crate::jmap::Client, p: &Plan, prefs: &crate::settings::Settings, consent: &Consent, now: i64) -> Result<Done, String> {
    let wait = |why: &str| Ok(Done { deleted: 0, stopped: Some(why.into()) });
    if c.state_key() != p.account || enabled(prefs, consent, &p.role) != Some(p.days) { return wait("retention changed"); }
    if crate::writeq::global().pending_for(&crate::writeq::key(c)) > 0 { return wait("mail changes are still being sent"); }
    let _g = lock();
    let l = load(&p.account);
    if !clock_ok(now, l.last_look, c.server_now()) { return wait(CLOCK_REFUSED); }
    if roles_now(c)?.get(&p.role) != Some(&p.folder) { return wait("the folder changed"); }
    let empty = BTreeMap::new();
    let seen = l.seen.get(&seen_key(&p.role, &p.folder)).unwrap_or(&empty);
    let (msgs, read_state) = read(c, &p.ids)?;
    let Some(read_state) = read_state else { return wait("the mail changed meanwhile") };
    // after the read: one changed since the last look (restored and deleted again, say) waits;
    // when the server cannot tell, nothing goes
    let (Some(changed), _) = changes(c, l.state.as_deref())? else { return wait("the server could not say what changed") };
    let mut ids = select(&msgs, &p.folder, seen, p.days, now);
    ids.retain(|i| !changed.contains(i));
    if ids.is_empty() { return Ok(Done::default()); }
    Ok(destroy_in_state(c, &ids, &read_state))
}

/// The status line after a deletion.
pub fn said(p: &Plan, d: &Done) -> String {
    let what = if d.deleted == 1 { "1 message".to_string() } else { format!("{} messages", d.deleted) };
    let days = if p.days == 1 { "1 day".to_string() } else { format!("{} days", p.days) };
    match &d.stopped {
        None => format!("Deleted {what} from {} that had been there more than {days}.", p.name),
        Some(why) if d.deleted > 0 => format!("Deleted {what} from {} that had been there more than {days}; the rest stayed ({why}).", p.name),
        Some(why) => format!("Nothing was deleted from {}: {why}.", p.name),
    }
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
    fn prefs(pairs: &[(&str, i64)]) -> crate::settings::Settings {
        crate::settings::Settings::with_prefs(pairs.iter().map(|(k, v)| (k.to_string(), json!(v))).collect())
    }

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
        let edge = [msg("h", &["trash"], NOW - 30 * DAY)];
        assert_eq!(select(&edge, "trash", &seen(&[("h", NOW - 30 * DAY)]), 30, NOW), ["h"]);
        assert!(select(&edge, "trash", &seen(&[("h", NOW - 30 * DAY + 1)]), 30, NOW).is_empty());
        assert!(select(&msgs, "trash", &s, 0, NOW).is_empty());
        assert!(select(&msgs, "trash", &s, -3, NOW).is_empty());
        assert!(select(&msgs, "", &s, 30, NOW).is_empty());
        let mut x = msg("i", &["trash"], old);
        x["mailboxIds"]["inbox"] = json!(false);
        let bad = json!({"id": "j", "mailboxIds": {"trash": true}, "receivedAt": "yesterday"});
        assert_eq!(select(&[x, bad], "trash", &seen(&[("i", old), ("j", old)]), 30, NOW), ["i"]);
    }

    #[test]
    fn the_record_follows_the_folder_and_changes_start_again() {
        let mut s = seen(&[("a", 100), ("gone", 100)]);
        note_seen(&mut s, &["a".into(), "new".into()], 500);
        assert_eq!(s, seen(&[("a", 100), ("new", 500)]));
        let changed: HashSet<String> = ["new".to_string(), "elsewhere".to_string()].into_iter().collect();
        restart_changed(&mut s, Some(&changed), 900);
        assert_eq!(s, seen(&[("a", 100), ("new", 900)]));
        restart_changed(&mut s, None, 1000);
        assert_eq!(s, seen(&[("a", 1000), ("new", 1000)]));
    }

    #[test]
    fn only_the_users_yes_in_mdmail_turns_deleting_on() {
        // a synced or imported value alone: an offer, never deleting
        let p = prefs(&[("retentionTrashDays", 30), ("retentionJunkDays", 7)]);
        let none = Consent::new();
        assert_eq!(enabled(&p, &none, "trash"), None);
        assert_eq!(note(&p, &none, "trash"), Note::Offer(30));
        assert_eq!(note(&p, &none, "trash").text(), "Delete messages here after 30 days?");
        // yes to 30: on; another number needs another yes
        let yes: Consent = [("trash".to_string(), 30)].into_iter().collect();
        assert_eq!(enabled(&p, &yes, "trash"), Some(30));
        assert_eq!(note(&p, &yes, "trash"), Note::On(30));
        assert_eq!(note(&p, &yes, "trash").text(), "Messages here are deleted 30 days after they were moved here.");
        assert_eq!(enabled(&prefs(&[("retentionTrashDays", 14)]), &yes, "trash"), None);
        assert_eq!(enabled(&p, &yes, "junk"), None);
        // nothing set: nothing at all
        assert_eq!(note(&prefs(&[]), &yes, "trash"), Note::None);
        assert_eq!(enabled(&prefs(&[]), &yes, "trash"), None);
        let (t, x) = question("junk", 1);
        assert_eq!(t, "Delete old mail in Junk?");
        assert!(x.starts_with("Messages in Junk for more than 1 day are deleted\nfor good") && x.contains("cannot be undone"), "{x}");
    }

    #[test]
    fn the_clock_must_agree_with_the_server_and_never_go_back() {
        assert!(clock_ok(NOW, Some(NOW - 60), Some(NOW)));
        assert!(clock_ok(NOW, None, Some(NOW - CLOCK_SLACK)));
        assert!(!clock_ok(NOW, None, Some(NOW - CLOCK_SLACK - 1)), "ahead of the server");
        assert!(!clock_ok(NOW, Some(NOW + 1), Some(NOW)), "before the last look");
        assert!(!clock_ok(NOW, None, None), "no server time");
        assert!(clock_ok(NOW - DAY, None, Some(NOW)), "behind the server only deletes later");
    }

    #[test]
    fn the_record_reads_back_and_is_named_by_a_hash() {
        let mut l = Ledger { state: Some("s1".into()), last_look: Some(NOW), ..Default::default() };
        l.seen.insert(seen_key("trash", "mb7"), seen(&[("a", 5), ("b", 7)]));
        assert_eq!(Ledger::from_json(&l.to_json()), l);
        assert_eq!(Ledger::from_json(&json!("broken")), Ledger::default());
        let f = file_for("https://mail.example.com\nann@example.com\nu1");
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.len() == 37 && name.ends_with(".json") && !name.contains("ann"), "{name}");
        assert_ne!(f, file_for("https://mail.example.com\nann@example.com\nu2"));
    }

    #[test]
    fn the_setting_reads_as_days() {
        let s = prefs(&[("retentionTrashDays", 30), ("retentionJunkDays", 99_999)]);
        assert_eq!((days_for(&s, "trash"), days_for(&s, "junk"), days_for(&s, "inbox")), (30, 3650, 0));
        assert_eq!(role_of_key("retentionJunkDays"), Some("junk"));
        assert_eq!(role_of_key("theme"), None);
    }

    /// A fake Stalwart for the deletion path: Trash "t", Inbox "i"; `state` moves on each write.
    fn server(log: std::sync::Arc<Mutex<Vec<Value>>>, mismatch: bool) -> crate::jmap::Client {
        crate::jmap::Client::fake("https://mail.example.test", "u1", &[], move |calls| {
            let call = &calls[0];
            log.lock().unwrap().push(call.clone());
            let (m, a) = (call[0].as_str().unwrap(), &call[1]);
            Ok(vec![match m {
                "Mailbox/get" => json!(["Mailbox/get", {"list": [{"id": "t", "role": "trash"}, {"id": "i", "role": "inbox"}]}, "m"]),
                "Email/get" => {
                    let list: Vec<Value> = a["ids"].as_array().into_iter().flatten().map(|id| {
                        let id = id.as_str().unwrap();
                        msg(id, if id == "both" { &["t", "i"] } else { &["t"] }, NOW - 40 * DAY)
                    }).collect();
                    json!(["Email/get", {"state": "s5", "list": list}, "g"])
                }
                "Email/changes" => json!(["Email/changes", {"oldState": a["sinceState"], "newState": "s5", "hasMoreChanges": false, "created": [], "updated": ["moved"], "destroyed": []}, "c"]),
                "Email/set" if mismatch => json!(["error", {"type": "stateMismatch"}, "d"]),
                "Email/set" => json!(["Email/set", {"newState": "s6", "destroyed": a["destroy"]}, "d"]),
                _ => json!(["error", {"type": "unknownMethod"}, "x"]),
            }])
        })
    }

    #[test]
    fn a_deletion_checks_again_and_carries_the_state_it_read() {
        let log = std::sync::Arc::new(Mutex::new(vec![]));
        let c = server(log.clone(), false);
        c.set_server_now(Some(NOW));
        let p = prefs(&[("retentionTrashDays", 30)]);
        let yes: Consent = [("trash".to_string(), 30)].into_iter().collect();
        let account = c.state_key();
        let mut l = Ledger { state: Some("s4".into()), last_look: Some(NOW - 60), ..Default::default() };
        l.seen.insert(seen_key("trash", "t"), seen(&[("old", NOW - 40 * DAY), ("both", NOW - 40 * DAY), ("moved", NOW - 40 * DAY)]));
        save(&account, &l);
        let plan = Plan { account: account.clone(), role: "trash".into(), folder: "t".into(), name: "Trash".into(), days: 30, ids: vec!["old".into(), "both".into(), "moved".into()] };
        // without the user's yes for these days: nothing is asked of the server at all
        assert_eq!(apply(&c, &plan, &p, &Consent::new(), NOW).unwrap().deleted, 0);
        assert!(log.lock().unwrap().is_empty());
        let d = apply(&c, &plan, &p, &yes, NOW).unwrap();
        assert_eq!(d, Done { deleted: 1, stopped: None });
        let sets: Vec<Value> = log.lock().unwrap().iter().filter(|x| x[0] == "Email/set").cloned().collect();
        assert_eq!(sets.len(), 1);
        // only the Trash-only message, not the one also in the Inbox nor the one that changed
        assert_eq!(sets[0][1]["destroy"], json!(["old"]));
        assert_eq!(sets[0][1]["ifInState"], "s5", "the state of the read");
        // the server refuses (a message restored after the read): nothing, and it says why
        let log2 = std::sync::Arc::new(Mutex::new(vec![]));
        let c2 = server(log2, true);
        c2.set_server_now(Some(NOW));
        let d = apply(&c2, &plan, &p, &yes, NOW).unwrap();
        assert_eq!(d.deleted, 0);
        assert!(d.stopped.as_deref().unwrap().contains("changed meanwhile"));
        // the clock ahead of the server: nothing
        let log3 = std::sync::Arc::new(Mutex::new(vec![]));
        let c3 = server(log3.clone(), false);
        c3.set_server_now(Some(NOW - DAY));
        assert_eq!(apply(&c3, &plan, &p, &yes, NOW).unwrap().deleted, 0);
        assert!(!log3.lock().unwrap().iter().any(|x| x[0] == "Email/set"));
        // the role moved to another folder: nothing
        let moved = Plan { folder: "elsewhere".into(), ..plan.clone() };
        assert_eq!(apply(&c, &moved, &p, &yes, NOW).unwrap().deleted, 0);
        let _ = std::fs::remove_file(file_for(&account));
    }

    #[test]
    fn a_partial_destroy_says_how_many_went() {
        let c = crate::jmap::Client::fake("https://mail.example.test", "u1", &[], |calls| {
            let ids = calls[0][1]["destroy"].as_array().unwrap().clone();
            Ok(vec![json!(["Email/set", {"newState": "s2", "destroyed": [ids[0]], "notDestroyed": {"x": {"type": "notFound"}}}, "d"])])
        });
        let d = destroy_in_state(&c, &["a".into(), "x".into()], "s1");
        assert_eq!(d.deleted, 1);
        assert!(d.stopped.is_some());
        let p = Plan { account: "a".into(), role: "trash".into(), folder: "t".into(), name: "Trash".into(), days: 30, ids: vec![] };
        assert_eq!(said(&p, &d), "Deleted 1 message from Trash that had been there more than 30 days; the rest stayed (the server kept some of them).");
        assert_eq!(said(&p, &Done { deleted: 0, stopped: Some("x".into()) }), "Nothing was deleted from Trash: x.");
    }

    /// Live, on the local throwaway Stalwart only (alice): backdated test messages, Trash and
    /// Junk at 1 day. Only Trash-only / Junk-only old messages go; one moved out, and one moved
    /// out and back, between the look and the delete stay; everything made here is removed.
    /// `cargo test live_retention -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_retention() {
        let c = crate::jmap::Client::connect("http://localhost:18090", "alice@barbican.test", "alice-pw-1234", "").expect("alice signs in");
        let roles = roles_now(&c).unwrap();
        let (trash, junk) = (roles["trash"].clone(), roles["junk"].clone());
        let inbox = c.call(json!([["Mailbox/query", {"accountId": c.account, "filter": {"role": "inbox"}}, "q"]])).unwrap()[0][1]["ids"][0].as_str().unwrap().to_string();
        let now = chrono::Utc::now().timestamp();
        let old = now - 3 * DAY;
        let tag = format!("v30-retention-{now}");
        // Email/import with a backdated receivedAt
        let import = |name: &str, boxes: &[&str], received: i64| -> String {
            let raw = format!("From: Retention Test <alice@barbican.test>\r\nTo: alice@barbican.test\r\nSubject: {tag} {name}\r\nDate: {}\r\nMessage-ID: <{tag}-{name}@barbican.test>\r\n\r\n{name}\r\n",
                chrono::DateTime::from_timestamp(received, 0).unwrap().to_rfc2822());
            let (blob, _) = c.upload(raw.into_bytes(), "message/rfc822").unwrap();
            let mb: serde_json::Map<String, Value> = boxes.iter().map(|b| (b.to_string(), json!(true))).collect();
            let r = c.call(json!([["Email/import", {"accountId": c.account, "emails": {"e": {"blobId": blob, "mailboxIds": mb, "receivedAt": at(received)}}}, "i"]])).unwrap();
            r[0][1]["created"]["e"]["id"].as_str().unwrap_or_else(|| panic!("import {name}: {}", r[0][1])).to_string()
        };
        let ids: BTreeMap<&str, String> = [
            ("old-trash", import("old-trash", &[&trash], old)),
            ("old-both", import("old-both", &[&trash, &inbox], old)),
            ("new-trash", import("new-trash", &[&trash], now)),
            ("old-inbox", import("old-inbox", &[&inbox], old)),
            ("moved-out", import("moved-out", &[&trash], old)),
            ("bounced", import("bounced", &[&trash], old)),
            ("old-junk", import("old-junk", &[&junk], old)),
        ].into_iter().collect();
        let all: Vec<String> = ids.values().cloned().collect();
        let p = prefs(&[("retentionTrashDays", 1), ("retentionJunkDays", 1)]);
        let yes: Consent = [("trash".to_string(), 1), ("junk".to_string(), 1)].into_iter().collect();
        let account = c.state_key();
        let _ = std::fs::remove_file(file_for(&account));
        // the first look sees them now: nothing is due, whatever their dates
        assert!(scan(&c, &p, &yes, now).unwrap().is_empty());
        // without the user's yes nothing is ever planned
        assert!(scan(&c, &p, &Consent::new(), now).unwrap().is_empty());
        // as if mdmail had first seen them two days ago
        {
            let _g = lock();
            let mut l = load(&account);
            // only this test's messages: anything else in alice's Trash and Junk keeps its time
            for seen in l.seen.values_mut() { for (id, t) in seen.iter_mut() { if all.contains(id) { *t = now - 2 * DAY; } } }
            save(&account, &l);
        }
        let plans = scan(&c, &p, &yes, now).unwrap();
        let planned: HashSet<String> = plans.iter().flat_map(|p| p.ids.clone()).collect();
        let want: HashSet<String> = ["old-trash", "moved-out", "bounced", "old-junk"].iter().map(|n| ids[n].clone()).collect();
        // only the old Trash-only and Junk-only ones (not the one also in the Inbox, the new one or the Inbox one)
        assert_eq!(planned, want, "only this test's old Trash-only and Junk-only messages");
        assert!(!planned.contains(&ids["old-both"]) && !planned.contains(&ids["new-trash"]) && !planned.contains(&ids["old-inbox"]));
        // between the look and the delete: one moved out, one moved out and back
        let set = |id: &str, boxes: Value| { c.call(json!([["Email/set", {"accountId": c.account, "update": {id: {"mailboxIds": boxes}}}, "u"]])).unwrap(); };
        set(&ids["moved-out"], json!({inbox.clone(): true}));
        set(&ids["bounced"], json!({inbox.clone(): true}));
        set(&ids["bounced"], json!({trash.clone(): true}));
        let mut deleted = 0;
        for plan in &plans { let d = apply(&c, plan, &p, &yes, chrono::Utc::now().timestamp()).unwrap(); eprintln!("{}: {d:?}", plan.name); deleted += d.deleted; }
        let r = c.call(json!([["Email/get", {"accountId": c.account, "ids": all, "properties": ["id", "mailboxIds"]}, "g"]])).unwrap();
        let left: HashSet<String> = r[0][1]["list"].as_array().unwrap().iter().filter_map(|m| m["id"].as_str().map(String::from)).collect();
        let gone: Vec<&str> = ids.iter().filter(|(_, id)| !left.contains(*id)).map(|(n, _)| *n).collect();
        eprintln!("deleted {deleted}; gone {gone:?}");
        // clean up before asserting: every test message goes
        let rest: Vec<String> = left.iter().cloned().collect();
        if !rest.is_empty() { c.destroy(&rest).unwrap(); }
        let _ = std::fs::remove_file(file_for(&account));
        let mut gone = gone; gone.sort();
        assert_eq!(gone, ["old-junk", "old-trash"]);
        assert_eq!(deleted, 2);
    }
}
