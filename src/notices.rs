//! Per-login history for the app’s notification centre (G-045).
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Mutex;

/// Bulwark MAX_ENTRIES (stores/notification-center-store.ts:10).
pub const MAX_ENTRIES: usize = 50;
pub const FILE: &str = "notification-center.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level { Info, Warning, Error }

impl Level {
    fn name(self) -> &'static str { match self { Level::Info => "info", Level::Warning => "warning", Level::Error => "error" } }
    fn parse(s: &str) -> Option<Level> { match s { "info" => Some(Level::Info), "warning" => Some(Level::Warning), "error" => Some(Level::Error), _ => None } }
}

/// What an entry of the centre is about (the mock's filters: Mail, Calendar, System).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Kind { Mail, Calendar, #[default] System }

impl Kind {
    pub fn name(self) -> &'static str { match self { Kind::Mail => "mail", Kind::Calendar => "calendar", Kind::System => "system" } }
    fn parse(s: &str) -> Kind { match s { "mail" => Kind::Mail, "calendar" => Kind::Calendar, _ => Kind::System } }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: String,
    /// Unix ms.
    pub time: i64,
    pub level: Level,
    pub title: String,
    pub body: String,
    pub read: bool,
    pub kind: Kind,
    /// What a click opens: "mail:<message id>:<mailbox id>" (empty: nothing).
    pub target: String,
}

/// The list behind the bell.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Center { pub entries: Vec<Entry>, next: u64 }

impl Center {
    /// Takes out the entries of mail that belongs to one of the logins `accounts` (their sender
    /// and subject must not stay for the accounts that remain).
    pub fn drop_accounts(&mut self, accounts: &[&str]) {
        self.entries.retain(|e| {
            let acc = crate::notify::parse_mail_context(&e.target).and_then(|r| r.account)
                .or_else(|| e.target.strip_prefix("calendar:").filter(|a| !a.is_empty()).map(String::from));
            !acc.as_deref().is_some_and(|a| accounts.contains(&a))
        });
    }
    /// Newest first, the last [`MAX_ENTRIES`] kept.
    pub fn add(&mut self, level: Level, title: &str, body: &str, time: i64) -> String {
        self.add_kind(Kind::System, level, title, body, "", time)
    }
    /// [`add`](Self::add) for an entry of a kind, with what a click on it opens.
    pub fn add_kind(&mut self, kind: Kind, level: Level, title: &str, body: &str, target: &str, time: i64) -> String {
        self.next += 1;
        let id = format!("{time:x}-{}", self.next);
        self.entries.insert(0, Entry { id: id.clone(), time, level, title: title.into(), body: body.into(), read: false, kind, target: target.into() });
        self.trim();
        id
    }
    /// Unread entries of a kind (`None`: all).
    pub fn unread_of(&self, kind: Option<Kind>) -> usize { self.entries.iter().filter(|e| !e.read && kind.is_none_or(|k| e.kind == k)).count() }
    /// Removes one entry.
    pub fn remove(&mut self, id: &str) {
        self.entries.retain(|e| e.id != id);
    }

    fn trim(&mut self) { self.entries.truncate(MAX_ENTRIES); }

    /// An entry read (the centre marks it when it is opened or its mark is pressed).
    pub fn mark_read(&mut self, id: &str) { for e in self.entries.iter_mut().filter(|e| e.id == id) { e.read = true; } }
    pub fn mark_all_read(&mut self) { for e in &mut self.entries { e.read = true; } }
    pub fn clear(&mut self) {
        self.entries.clear();
    }
    pub fn unread(&self) -> usize { self.entries.iter().filter(|e| !e.read).count() }

    pub fn to_json(&self) -> Value {
        let entries: Vec<_> = self.entries.iter().map(|e| json!({"id": e.id, "time": e.time, "level": e.level.name(),
            "title": e.title, "body": e.body, "read": e.read, "kind": e.kind.name(), "target": e.target})).collect();
        json!({"entries": entries})
    }
    /// What was saved; malformed entries are dropped (Bulwark isEntry).
    pub fn from_json(v: &Value) -> Center {
        let entries: Vec<Entry> = v.as_array().or_else(|| v["entries"].as_array()).map(|a| a.iter().filter_map(|e| Some(Entry {
            id: e["id"].as_str().filter(|id| !id.starts_with("notice:"))?.into(), time: e["time"].as_i64()?, level: Level::parse(e["level"].as_str()?)?,
            title: e["title"].as_str()?.into(), body: e["body"].as_str()?.into(), read: e["read"].as_bool()?,
            kind: Kind::parse(e["kind"].as_str().unwrap_or("")), target: e["target"].as_str().unwrap_or("").into(),
        })).collect()).unwrap_or_default();
        let mut center = Center { next: entries.len() as u64, entries };
        center.trim();
        center
    }
}

/// "99+" past two digits (Bulwark formatBadgeCount).
pub fn badge(n: usize) -> String { if n > 99 { "99+".into() } else { n.to_string() } }

/// How long ago, short.
pub fn ago(now: i64, t: i64) -> String {
    let s = (now - t).max(0) / 1000;
    match s {
        0..=59 => "now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86399 => format!("{} h ago", s / 3600),
        _ => format!("{} d ago", s / 86400),
    }
}

#[derive(Default)]
struct History {
    centers: std::collections::HashMap<String, Center>,
    retired: HashSet<String>,
}

static HISTORY: Mutex<Option<History>> = Mutex::new(None);

fn path(login: &str) -> Option<std::path::PathBuf> {
    crate::login_store::valid_id(login).then(|| crate::account_data_dir().join("notices").join(format!("{login}.json")))
}

fn read_center(path: &std::path::Path) -> std::io::Result<Center> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Center::default()),
        Err(error) => return Err(error),
    };
    let value: Value = serde_json::from_str(&text)?;
    if !value["entries"].is_array() { return Err(std::io::Error::other("Invalid notification history.")); }
    Ok(Center::from_json(&value))
}

pub fn center<T>(login: &str, f: impl FnOnce(&mut Center) -> T) -> T {
    let mut guard = HISTORY.lock().unwrap_or_else(|error| error.into_inner());
    let history = guard.get_or_insert_with(History::default);
    let center = history.centers.entry(login.into()).or_insert_with(|| {
        path(login).and_then(|path| read_center(&path).ok()).unwrap_or_default()
    });
    f(center)
}

fn update<T>(login: &str, apply: impl FnOnce(&mut Center) -> T) -> std::io::Result<T> {
    let Some(path) = path(login) else { return Err(std::io::Error::other("Notification history needs a login ID.")); };
    let mut guard = HISTORY.lock().unwrap_or_else(|error| error.into_inner());
    let history = guard.get_or_insert_with(History::default);
    if history.retired.contains(login) { return Err(std::io::Error::other("The login was removed.")); }
    let mut center = read_center(&path)?;
    let result = apply(&mut center);
    if center.entries.is_empty() {
        delete_file(&path)?;
    } else {
        crate::settings::write_text(&path, &center.to_json().to_string())?;
    }
    history.centers.insert(login.into(), center);
    Ok(result)
}

fn delete_file(path: &std::path::Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Add an entry to the issuing login's notice history.
pub fn record_kind(login: &str, kind: Kind, level: Level, title: &str, body: &str, target: &str) {
    if update(login, |c| c.add_kind(kind, level, title, body, target, chrono::Utc::now().timestamp_millis())).is_ok() {
        crate::ui::post::hop(|_, cx| cx.request_redraw_all());
    }
}

pub fn forget_account(login: &str) -> std::io::Result<()> {
    let Some(path) = path(login) else { return Ok(()); };
    let mut guard = HISTORY.lock().unwrap_or_else(|error| error.into_inner());
    let history = guard.get_or_insert_with(History::default);
    delete_file(&path)?;
    history.centers.remove(login);
    history.retired.insert(login.into());
    Ok(())
}

/// The target of a calendar entry: "calendar", with the account's login when it is known.
pub fn calendar_target(account: &str) -> String {
    if account.is_empty() { "calendar".into() } else { format!("calendar:{account}") }
}

/// Whether a target opens the calendar.
pub fn is_calendar_target(t: &str) -> bool { t == "calendar" || t.starts_with("calendar:") }

#[derive(Clone, Copy)]
pub enum Interaction { Read, MarkAll, Dismiss, Clear }

pub fn interact(login: &str, ids: &[String], action: Interaction, save: bool) -> std::io::Result<()> {
    let apply = |next: &mut Center| {
        for id in ids {
            match action {
                Interaction::Read | Interaction::MarkAll => next.mark_read(id),
                Interaction::Dismiss | Interaction::Clear => next.remove(id),
            }
        }
    };
    if save { update(login, apply) } else { center(login, apply); Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_a_login_deletes_unreadable_history_and_preserves_other_logins() {
        let first = crate::login_store::new_id();
        let other = crate::login_store::new_id();
        for login in [&first, &other] {
            update(login, |c| c.add(Level::Info, "Test", "", 1000)).unwrap();
        }
        let file = path(&first).unwrap();
        std::fs::write(&file, b"unreadable history").unwrap();
        assert_eq!(center(&first, |c| c.entries.len()), 1);
        forget_account(&first).unwrap();
        assert!(!file.exists());
        assert!(path(&other).unwrap().exists());
        assert!(update(&first, |c| c.add(Level::Info, "Stale worker", "", 1001)).is_err());
        forget_account(&other).unwrap();
    }

    #[test]
    fn signing_one_account_out_drops_only_its_mail_entries() {
        let mut c = Center::default();
        let t = |id: &str, acc: &str| crate::notify::mail_context(id, "inbox", acc);
        c.add_kind(Kind::Mail, Level::Info, "Ann", "Secret subject", &t("m1", "a@x.test"), 1);
        c.add_kind(Kind::Mail, Level::Info, "Bob", "Other", &t("m2", "b@x.test"), 2);
        c.add(Level::Warning, "Server", "down", 3);
        c.add_kind(Kind::Calendar, Level::Info, "Standup A", "", &calendar_target("a@x.test"), 4);
        c.add_kind(Kind::Calendar, Level::Info, "Standup B", "", &calendar_target("b@x.test"), 5);
        c.drop_accounts(&["a@x.test"]);
        let titles: Vec<&str> = c.entries.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, vec!["Standup B", "Server", "Bob"]);
    }

    #[test]
    fn the_center_keeps_fifty_newest_first_and_counts_unread() {
        let mut c = Center::default();
        let first = c.add(Level::Warning, "a", "", 1);
        for i in 0..60 { c.add(Level::Error, &format!("e{i}"), "b", 2 + i); }
        assert_eq!(c.entries.len(), MAX_ENTRIES);
        assert_eq!(c.entries[0].title, "e59");
        assert!(c.entries.iter().all(|e| e.id != first), "the oldest went");
        assert_eq!(c.unread(), 50);
        let id = c.entries[3].id.clone();
        c.mark_read(&id);
        assert_eq!(c.unread(), 49);
        c.mark_all_read();
        assert_eq!(c.unread(), 0);
        c.add(Level::Info, "new", "", 99);
        assert_eq!(c.unread(), 1);
        c.clear();
        assert!(c.entries.is_empty());
        assert_eq!(c.unread(), 0);
    }

    #[test]
    fn the_center_round_trips_and_drops_malformed_entries() {
        let mut c = Center::default();
        c.add(Level::Warning, "w", "body", 5);
        c.add(Level::Error, "e", "", 6);
        c.mark_all_read();
        let back = Center::from_json(&c.to_json());
        assert_eq!(back.entries, c.entries);
        let mixed = json!([{"id": "x", "time": 1, "level": "bogus", "title": "t", "body": "", "read": false}, {"id": "y"}, c.to_json()["entries"][0].clone()]);
        assert_eq!(Center::from_json(&mixed).entries.len(), 1);
        // an id after a reload does not repeat a kept one
        let mut back = back;
        let id = back.add(Level::Info, "n", "", 6);
        assert!(back.entries.iter().filter(|e| e.id == id).count() == 1);
    }

    #[test]
    fn badge_and_ago() {
        assert_eq!(badge(0), "0");
        assert_eq!(badge(99), "99");
        assert_eq!(badge(100), "99+");
        assert_eq!(ago(10_000, 9_000), "now");
        assert_eq!(ago(10 * 60_000, 0), "10 min ago");
        assert_eq!(ago(3 * 3_600_000, 0), "3 h ago");
        assert_eq!(ago(2 * 86_400_000, 0), "2 d ago");
    }

}
