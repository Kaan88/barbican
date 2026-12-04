//! Server notifications and the notification centre (G-045).
//!
//! * ShareNotification (RFC 9670 §3): someone shared a collection with the user, changed their
//!   access or took it away. CalendarEventNotification (draft-ietf-jmap-calendars §7): another
//!   participant invited the user, changed or cancelled an event. Both are pulled at sign-in (the
//!   push stream's open) and on their push. Bulwark shows toasts and acknowledges them (lib/pending-notification-store.ts:44-93,
//!   components/layout/share-notification-toaster.tsx:91-144,
//!   components/layout/calendar-event-notification-toaster.tsx:17-58,
//!   stores/email-store.ts:7566-7579, lib/jmap/client.ts:8085-8133 and 8441-8471).
//! * The centre behind the bell in the rail (components/notifications/notification-center.tsx,
//!   stores/notification-center-store.ts): the last 50 warnings and errors, newest first, kept on
//!   this device until the last account signs out. The notice is acknowledged after the
//!   centre stores it and the toast runs. Reading and dismissing the history are local.
use crate::jmap::Client;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Mutex;

/// Bulwark MAX_ENTRIES (stores/notification-center-store.ts:10).
pub const MAX_ENTRIES: usize = 50;
const MAX_SERVER_ENTRIES_PER_LOGIN: usize = 500;
pub const FILE: &str = "notification-center.json";
const PRINCIPALS: &str = "urn:ietf:params:jmap:principals";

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
pub struct Center { pub entries: Vec<Entry>, dismissed: Vec<String>, pending_acks: HashSet<String>, next: u64 }

impl Center {
    /// Takes out the entries of mail that belongs to one of the logins `accounts` (their sender
    /// and subject must not stay for the accounts that remain).
    pub fn drop_accounts(&mut self, accounts: &[&str]) {
        self.entries.retain(|e| {
            let acc = crate::notify::parse_mail_context(&e.target).and_then(|r| r.account)
                .or_else(|| e.target.strip_prefix("calendar:").filter(|a| !a.is_empty()).map(String::from))
                .or_else(|| notice_login(&e.id));
            !acc.as_deref().is_some_and(|a| accounts.contains(&a))
        });
        self.dismissed.retain(|id| !notice_login(id).as_deref().is_some_and(|a| accounts.contains(&a)));
        self.pending_acks.retain(|id| !notice_login(id).as_deref().is_some_and(|a| accounts.contains(&a)));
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
        if self.entries.iter().any(|e| e.id == id) { self.remember_dismissed(id); }
        self.entries.retain(|e| e.id != id);
    }

    fn remember_dismissed(&mut self, id: &str) {
        if server_notice(id).is_none() || self.dismissed.iter().any(|old| old == id) { return; }
        self.dismissed.push(id.into());
        // Keep receipts for notices the user explicitly dismissed before acknowledgement.
        if self.dismissed.len() > MAX_NOTIFICATIONS { self.dismissed.remove(0); }
    }

    fn trim(&mut self) {
        let mut local = 0;
        let mut server = std::collections::HashMap::new();
        self.entries.retain(|entry| {
            let (count, limit) = if let Some((owner, ..)) = server_notice(&entry.id) {
                (server.entry(owner).or_insert(0), MAX_SERVER_ENTRIES_PER_LOGIN)
            } else { (&mut local, MAX_ENTRIES) };
            *count += 1;
            *count <= limit
        });
    }

    pub fn visible_to<'a>(&'a self, owner: Option<&'a str>) -> impl Iterator<Item = &'a Entry> + 'a {
        self.entries.iter().filter(move |e| server_notice(&e.id).is_none_or(|key| Some(key.0.as_str()) == owner))
    }
    /// An entry read (the centre marks it when it is opened or its mark is pressed).
    pub fn mark_read(&mut self, id: &str) { for e in self.entries.iter_mut().filter(|e| e.id == id) { e.read = true; } }
    pub fn mark_all_read(&mut self) { for e in &mut self.entries { e.read = true; } }
    pub fn clear(&mut self) {
        for entry in std::mem::take(&mut self.entries) { self.remember_dismissed(&entry.id); }
    }
    pub fn unread(&self) -> usize { self.entries.iter().filter(|e| !e.read).count() }

    pub fn to_json(&self) -> Value {
        let entries: Vec<_> = self.entries.iter().map(|e| json!({"id": e.id, "time": e.time, "level": e.level.name(),
            "title": e.title, "body": e.body, "read": e.read, "kind": e.kind.name(), "target": e.target})).collect();
        json!({"entries": entries, "dismissed": self.dismissed, "pendingAcks": self.pending_acks})
    }
    /// What was saved; malformed entries are dropped (Bulwark isEntry).
    pub fn from_json(v: &Value) -> Center {
        let entries: Vec<Entry> = v.as_array().or_else(|| v["entries"].as_array()).map(|a| a.iter().filter_map(|e| Some(Entry {
            id: e["id"].as_str()?.into(), time: e["time"].as_i64()?, level: Level::parse(e["level"].as_str()?)?,
            title: e["title"].as_str()?.into(), body: e["body"].as_str()?.into(), read: e["read"].as_bool()?,
            kind: Kind::parse(e["kind"].as_str().unwrap_or("")), target: e["target"].as_str().unwrap_or("").into(),
        })).collect()).unwrap_or_default();
        let dismissed = v["dismissed"].as_array().into_iter().flatten().filter_map(Value::as_str)
            .filter(|id| server_notice(id).is_some()).take(MAX_NOTIFICATIONS).map(str::to_owned).collect();
        let pending_acks = v["pendingAcks"].as_array().into_iter().flatten().filter_map(Value::as_str)
            .filter(|id| server_notice(id).is_some()).map(str::to_owned).collect();
        let mut center = Center { next: entries.len() as u64, entries, dismissed, pending_acks };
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

// ---------------- requests ----------------

/// ShareNotification/query + /get of the user's own account, oldest first (lib/jmap/client.ts:8441-8460).
pub fn share_list_calls(account: &str) -> Value {
    json!([
        ["ShareNotification/query", {"accountId": account, "sort": [{"property": "created", "isAscending": true}]}, "0"],
        ["ShareNotification/get", {"accountId": account, "#ids": {"resultOf": "0", "name": "ShareNotification/query", "path": "/ids"}}, "1"],
    ])
}

pub const EVENT_PROPERTIES: [&str; 8] = ["id", "created", "changedBy", "comment", "type", "calendarEventId", "isDraft", "event"];

/// One page of CalendarEventNotification, oldest first (lib/jmap/client.ts:8085-8121).
pub fn event_page_calls(account: &str, position: usize, limit: usize) -> Value {
    json!([
        ["CalendarEventNotification/query", {"accountId": account, "sort": [{"property": "created", "isAscending": true}], "position": position, "limit": limit}, "0"],
        ["CalendarEventNotification/get", {"accountId": account, "#ids": {"resultOf": "0", "name": "CalendarEventNotification/query", "path": "/ids"}, "properties": EVENT_PROPERTIES}, "1"],
    ])
}

/// `type`/set destroy, maxObjectsInSet at a time (client.ts:8124-8133, 8463-8471).
pub fn destroy_calls(ty: &str, account: &str, ids: &[String], max: usize) -> Vec<Value> {
    ids.chunks(max.max(1)).map(|b| json!([[format!("{ty}/set"), {"accountId": account, "destroy": b}, "0"]])).collect()
}

/// The /get list of a list response, or the server's error.
fn listed(r: &[Value], get: &str) -> Result<(Vec<Value>, usize), String> {
    let g = r.iter().find(|x| x[0] == get);
    let q = r.iter().find(|x| x[0].as_str().is_some_and(|m| m.ends_with("/query")));
    match (q, g) {
        (Some(q), Some(g)) => Ok((g[1]["list"].as_array().cloned().unwrap_or_default(), q[1]["ids"].as_array().map(|a| a.len()).unwrap_or(0))),
        _ => Err(r.iter().find(|x| x[0] == "error").map(|e| crate::jmap::method_error(&e[1])).unwrap_or_else(|| "Failed to load notifications".into())),
    }
}

/// Bulwark caps the pages as listPrincipals does, so a server ignoring `position` cannot loop.
const MAX_NOTIFICATIONS: usize = 20000;

pub fn list_shares(c: &Client) -> Result<Vec<Value>, String> {
    Ok(listed(&c.request(share_list_calls(&c.account))?, "ShareNotification/get")?.0)
}

pub fn list_events(c: &Client) -> Result<Vec<Value>, String> {
    let acc = c.account_for(crate::calendar::CAL);
    let limit = c.max_get();
    let mut out = vec![];
    let mut position = 0;
    while position < MAX_NOTIFICATIONS {
        let (list, n) = listed(&c.request(event_page_calls(&acc, position, limit))?, "CalendarEventNotification/get")?;
        out.extend(list);
        if n < limit { break; }
        position += limit;
    }
    Ok(out)
}

// ---------------- what is shown ----------------

fn who(n: &Value) -> String {
    let b = &n["changedBy"];
    b["name"].as_str().filter(|s| !s.is_empty()).or(b["email"].as_str().filter(|s| !s.is_empty())).unwrap_or("Someone").to_string()
}

/// A toast of one or more notifications (`ids`, destroyed once it was shown).
#[derive(Clone, Debug, PartialEq)]
pub struct Toast { pub level: Level, pub text: String, pub body: String, pub ids: Vec<String> }

fn id_of(n: &Value) -> String { n["id"].as_str().unwrap_or("").to_string() }

/// What happened to the user's rights (share-notification-toaster.tsx:15-19).
pub fn share_kind(n: &Value) -> &'static str {
    let empty = |v: &Value| v.as_object().is_none_or(|o| o.is_empty());
    if empty(&n["oldRights"]) { "shared" } else if empty(&n["newRights"]) { "revoked" } else { "changed" }
}

/// From this many notifications by one person, one toast says how many (SUMMARY_FROM).
pub const SUMMARY_FROM: usize = 3;

/// The toasts of a batch of share notifications: one each, unless one person changed
/// [`SUMMARY_FROM`] or more at once or an object's name is unknown (Stalwart sends an empty name):
/// then one per person with the count (share-notification-toaster.tsx:42-66).
pub fn share_toasts(notes: &[Value], name_of: impl Fn(&Value) -> Option<String>) -> Vec<Toast> {
    let mut people: Vec<(String, Vec<&Value>)> = vec![];
    for n in notes {
        let b = &n["changedBy"];
        let key = [&b["principalId"], &b["email"], &b["name"]].iter().find_map(|v| v.as_str().filter(|s| !s.is_empty())).unwrap_or("").to_string();
        match people.iter_mut().find(|p| p.0 == key) { Some(p) => p.1.push(n), None => people.push((key, vec![n])) }
    }
    let mut out = vec![];
    for (_, group) in people {
        let named: Vec<(&Value, String)> = group.iter().map(|n| (*n, n["name"].as_str().filter(|s| !s.is_empty()).map(String::from).or_else(|| name_of(n)).unwrap_or_default())).collect();
        if group.len() < SUMMARY_FROM && named.iter().all(|(_, o)| !o.is_empty()) {
            for (n, object) in named {
                let kind = share_kind(n);
                let what = match n["objectType"].as_str().unwrap_or("") { "Mailbox" => "folder", "Calendar" => "calendar", "AddressBook" => "address book", "FileNode" => "file folder", t => t };
                let name = who(n);
                let text = match kind {
                    "shared" => format!("{name} shared the {what} \"{object}\" with you"),
                    "revoked" => format!("{name} removed your access to the {what} \"{object}\""),
                    _ => format!("{name} changed your access to the {what} \"{object}\""),
                };
                out.push(Toast { level: if kind == "revoked" { Level::Warning } else { Level::Info }, text, body: String::new(), ids: vec![id_of(n)] });
            }
            continue;
        }
        let count = group.len();
        let items = if count == 1 { "1 shared item".to_string() } else { format!("{count} shared items") };
        let revoked = group.iter().all(|n| share_kind(n) == "revoked");
        out.push(Toast { level: if revoked { Level::Warning } else { Level::Info }, text: format!("{} changed your access to {items}", who(group[0])),
            body: String::new(), ids: group.iter().map(|n| id_of(n)).collect() });
    }
    out
}

/// More notifications at once than this come as one summary (MAX_SEPARATE_TOASTS).
pub const MAX_SEPARATE: usize = 3;

/// The toasts of event notifications, and the IDs of private drafts omitted from them.
pub fn event_toasts(notes: &[Value]) -> (Vec<Toast>, Vec<String>) {
    let drafts: Vec<String> = notes.iter().filter(|n| n["isDraft"] == true).map(id_of).collect();
    let announced: Vec<&Value> = notes.iter().filter(|n| n["isDraft"] != true).collect();
    if announced.len() > MAX_SEPARATE {
        let t = Toast { level: Level::Info, text: format!("Changes to events you take part in: {}", announced.len()), body: String::new(), ids: announced.iter().map(|n| id_of(n)).collect() };
        return (vec![t], drafts);
    }
    let toasts = announced.iter().map(|n| {
        let title = n["event"]["title"].as_str().filter(|s| !s.is_empty()).unwrap_or("Untitled event");
        let name = who(n);
        let body = n["comment"].as_str().unwrap_or("").to_string();
        let (level, text) = match n["type"].as_str() {
            Some("created") => (Level::Info, format!("{name} invited you to \"{title}\"")),
            Some("destroyed") => (Level::Warning, format!("{name} cancelled \"{title}\"")),
            _ => (Level::Info, format!("{name} updated \"{title}\"")),
        };
        Toast { level, text, body, ids: vec![id_of(n)] }
    }).collect();
    (toasts, drafts)
}

/// The lists a share's collection name is looked up in, with the accounts they were read from.
pub struct Lists<'a> {
    pub mailboxes: &'a [Value],
    pub mail_account: &'a str,
    pub calendars: &'a [Value],
    pub books: &'a [Value],
    pub book_account: &'a str,
}

/// The name of a shared collection as the loaded lists have it: same id, and the account the
/// notification names, when it names one (share-notification-toaster.tsx:69-82).
pub fn stored_name(n: &Value, l: &Lists) -> Option<String> {
    let id = n["objectId"].as_str()?;
    let acc = n["objectAccountId"].as_str().unwrap_or("");
    let of = |a: &str| acc.is_empty() || acc == a;
    let found = match n["objectType"].as_str()? {
        "Mailbox" if of(l.mail_account) => l.mailboxes.iter().find(|m| m["id"] == id),
        "AddressBook" if of(l.book_account) => l.books.iter().find(|b| b["id"] == id),
        // calendars of several accounts: each knows its own (and its id on the server)
        "Calendar" => l.calendars.iter().find(|x| x["_rid"].as_str().or(x["id"].as_str()) == Some(id) && x["_acc"].as_str().is_none_or(of)),
        _ => None,
    };
    found.and_then(|x| x["name"].as_str().filter(|s| !s.is_empty()).map(String::from))
}

/// Look up unnamed grants by object and account, including shares that just arrived and
/// whose collection is not loaded in the shell yet.
pub fn lookup_share_names(c: &Client, notes: &[Value]) -> std::collections::HashMap<String, String> {
    let mut groups: std::collections::HashMap<(&str, &str), Vec<(&str, &str)>> = Default::default();
    for note in notes {
        if note["name"].as_str().is_some_and(|name| !name.is_empty()) || share_kind(note) == "revoked" { continue; }
        let Some(((ty, account), (id, key))) = note["objectType"].as_str().zip(note["objectAccountId"].as_str())
            .zip(note["objectId"].as_str().zip(note["id"].as_str())) else { continue };
        if !matches!(ty, "Mailbox" | "Calendar" | "AddressBook" | "FileNode") { continue; }
        groups.entry((ty, account)).or_default().push((id, key));
    }
    let mut names = std::collections::HashMap::new();
    for ((ty, account), entries) in groups {
        let ids: HashSet<_> = entries.iter().map(|(id, _)| *id).collect();
        let Ok(found) = c.get_all(&format!("{ty}/get"), account, &ids.into_iter().map(Value::from).collect::<Vec<_>>(),
            Some(&json!(["id", "name"]))) else { continue };
        for (id, key) in entries {
            if let Some(name) = found.iter().find(|v| v["id"] == id).and_then(|v| v["name"].as_str()).filter(|n| !n.is_empty()) {
                names.insert(key.to_string(), name.to_string());
            }
        }
    }
    names
}

/// Ids already shown for a login: a fetch racing an acknowledge must not show them again
/// (pending-notification-store.ts:47-49).
#[derive(Default, Clone, Debug)]
pub struct Seen { owner: String, ids: HashSet<String> }

impl Seen {
    pub fn fresh(&mut self, owner: &str, list: Vec<Value>) -> Vec<Value> {
        if self.owner != owner { self.owner = owner.into(); self.ids.clear(); }
        list.into_iter().filter(|n| n["id"].as_str().is_some_and(|id| self.ids.insert(id.to_string()))).collect()
    }
}

/// Pulls running per login: a push arriving while that login's pull runs asks for one more.
#[derive(Default, Debug)]
pub struct Flights { running: HashSet<String>, again: HashSet<String> }

impl Flights {
    pub fn begin(&mut self, owner: &str) -> bool {
        if self.running.insert(owner.into()) { return true; }
        self.again.insert(owner.into());
        false
    }
    /// The pull ended; `true` when another was asked for.
    pub fn end(&mut self, owner: &str) -> bool { self.running.remove(owner); self.again.remove(owner) }
}

/// A pull's result is used only for the session it was made for.
pub fn accept(owner: &str, current: Option<&str>) -> bool { current == Some(owner) }

/// A toast waiting for the status line of the login it belongs to.
#[derive(Clone, Debug, PartialEq)]
pub struct QItem {
    pub owner: String,
    members: Vec<(NoticeKind, String)>,
    away: bool,
    detailed: bool,
    pub toast: Toast,
}

impl QItem {
    fn keep_visible(&mut self, visible: impl Fn(&(NoticeKind, String)) -> bool) -> bool {
        let before = self.members.len();
        self.members.retain(visible);
        if self.members.is_empty() { return false; }
        if self.away || self.members.len() != before {
            let n = self.members.len();
            let noun = if n == 1 { "notification" } else { "notifications" };
            self.toast.text = if self.away { format!("{n} {noun} while you were away") } else { format!("{n} new {noun}") };
            self.toast.body.clear();
            self.detailed = false;
        }
        true
    }
}

/// The notifications' toast queue waits for the window, separately from the centre's history.
#[derive(Default, Debug)]
pub struct Queue { items: std::collections::VecDeque<QItem> }

#[derive(Debug, PartialEq)]
pub enum Next { Idle, Wait, Show(QItem) }

impl Queue {
    pub fn push(&mut self, item: QItem) { self.items.push_back(item); }
    pub fn clear(&mut self) { self.items.clear(); }
    /// Only the active login’s toasts can show. A switch parks other logins’ toasts.
    pub fn next(&mut self, current: Option<&str>, ready: bool) -> Next {
        let Some(i) = self.items.iter().position(|item| current == Some(item.owner.as_str())) else { return Next::Idle };
        if !ready { return Next::Wait; }
        Next::Show(self.items.remove(i).expect("queued toast"))
    }
}

// ---------------- the centre on disk ----------------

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
    if center.entries.is_empty() && center.dismissed.is_empty() && center.pending_acks.is_empty() {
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

// ---------------- the session's pulls and toast queue ----------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoticeKind { Share, Event }

impl NoticeKind {
    const ALL: [Self; 2] = [Self::Share, Self::Event];
    fn ty(self) -> &'static str { match self { Self::Share => "ShareNotification", Self::Event => "CalendarEventNotification" } }
    fn from_type(ty: &str) -> Option<Self> { Self::ALL.into_iter().find(|kind| kind.ty() == ty) }
    fn account(self, c: &Client) -> String {
        match self { Self::Share => c.account.clone(), Self::Event => c.account_for(crate::calendar::CAL) }
    }
    fn supported(self, c: &Client) -> bool {
        c.has(match self { Self::Share => PRINCIPALS, Self::Event => crate::calendar::CAL })
    }
    fn properties(self) -> Option<Value> { (self == Self::Event).then(|| json!(EVENT_PROPERTIES)) }
}

#[derive(Default, Clone)]
struct Cursor { state: Option<String>, after: Option<i64> }

fn page_calls(kind: NoticeKind, account: &str, position: usize, limit: usize, after: Option<i64>) -> Value {
    let query = format!("{}/query", kind.ty());
    let mut args = json!({"accountId": account, "sort": [{"property": "created", "isAscending": true}],
        "position": position, "limit": limit});
    if let Some(at) = after.and_then(chrono::DateTime::from_timestamp_millis) {
        args["filter"] = json!({"after": at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)});
    }
    let mut get = json!({"accountId": account, "#ids": {"resultOf": "0", "name": query, "path": "/ids"}});
    if let Some(props) = kind.properties() { get["properties"] = props; }
    json!([[query, args, "0"], [format!("{}/get", kind.ty()), get, "1"]])
}

struct Batch { next: Cursor, notes: Vec<Value> }

fn fetch_notices(c: &Client, kind: NoticeKind, cursor: &Cursor, now: i64) -> Result<Batch, String> {
    let ty = kind.ty();
    let account = kind.account(c);
    // Whole-second filters overlap two seconds so changes arriving while the request runs
    // can appear in the next pull even on servers with second-resolution created times.
    let after = Some(now.saturating_sub(2_000));
    if let Some(state) = &cursor.state {
        if let Some(delta) = crate::livesync::delta(c, ty, &account, state, kind.properties().as_ref())? {
            return Ok(Batch { next: Cursor { state: Some(delta.state), after }, notes: delta.fetched });
        }
    }
    let state = crate::livesync::state_of(c, ty, &account);
    let get = format!("{ty}/get");
    let limit = c.max_get();
    let mut notes = Vec::new();
    for position in (0..MAX_NOTIFICATIONS).step_by(limit) {
        let r = c.request(page_calls(kind, &account, position, limit, cursor.after))?;
        let (page, n) = listed(&r, &get)?;
        notes.extend(page);
        if n < limit { break; }
    }
    Ok(Batch { next: Cursor { state, after }, notes })
}

#[derive(Default)]
struct PullState {
    session: std::sync::Weak<Client>,
    first: i64,
    cursors: [Cursor; 2],
    seen: [Seen; 2],
}

impl PullState {
    fn begin(&mut self, c: &std::sync::Arc<Client>, now: i64) -> bool {
        let session = std::sync::Arc::downgrade(c);
        if self.session.ptr_eq(&session) { return false; }
        self.session = session;
        self.first = now;
        true
    }
}

pub struct PullJob { owner: String, now: i64, cursors: [Cursor; 2] }

impl PullJob {
    /// Release the old worker's slot, even after switching away. A queued read belongs to
    /// the same account scope, including when that login now has a replacement client.
    pub fn finish_for(&self, current: Option<&Client>) -> bool {
        finish_pull(&self.owner) && current.is_some_and(|client| client.state_key() == self.owner)
    }
}

pub struct Pulled { batches: [Option<Batch>; 2] }

impl Pulled {
    pub fn shares(&self) -> &[Value] { self.batches[0].as_ref().map_or(&[], |b| b.notes.as_slice()) }
}

static PULLS: Mutex<Option<std::collections::HashMap<String, PullState>>> = Mutex::new(None);
static FLIGHTS: Mutex<Option<Flights>> = Mutex::new(None);
static QUEUE: Mutex<Option<Queue>> = Mutex::new(None);
static ACKS: Mutex<Option<std::collections::HashMap<String, PendingAck>>> = Mutex::new(None);

/// A session ending clears its cursors and pending toasts. A worker always ends its own
/// flight, even if a replacement session has already requested another pull.
pub fn forget_session() {
    *PULLS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *QUEUE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub fn begin_pull(c: &std::sync::Arc<Client>) -> Option<PullJob> {
    let now = c.server_now().map(|t| t.saturating_mul(1_000)).unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
    begin_pull_at(c, now)
}

fn begin_pull_at(c: &std::sync::Arc<Client>, now: i64) -> Option<PullJob> {
    let owner = c.state_key();
    if !FLIGHTS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Flights::default).begin(&owner) { return None; }
    let mut pulls = PULLS.lock().unwrap_or_else(|e| e.into_inner());
    let state = pulls.get_or_insert_with(Default::default).entry(owner.clone()).or_default();
    state.begin(c, now);
    Some(PullJob { owner, now, cursors: state.cursors.clone() })
}

fn finish_pull(owner: &str) -> bool {
    FLIGHTS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Flights::default).end(owner)
}

pub fn pull(c: &Client, job: &PullJob) -> Pulled {
    let batches = NoticeKind::ALL.map(|kind| {
        if !kind.supported(c) { return None; }
        fetch_notices(c, kind, &job.cursors[kind as usize], job.now).ok()
    });
    Pulled { batches }
}

fn created(n: &Value) -> Option<i64> {
    n["created"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|t| t.timestamp_millis())
}

fn toast_arrivals(owner: &str, shares: Vec<Value>, events: Vec<Value>, new: &HashSet<(&'static str, String)>, first: i64,
    name_of: &impl Fn(&Value) -> Option<String>) -> Vec<QItem>
{
    let mut away = QItem { owner: owner.into(), members: vec![], away: true, detailed: false,
        toast: Toast { level: Level::Info, text: String::new(), body: String::new(), ids: vec![] } };
    let mut out = vec![];
    for (kind, notes) in [(NoticeKind::Share, shares), (NoticeKind::Event, events)] {
        let arrivals: Vec<_> = notes.into_iter().filter(|n| new.contains(&(kind.ty(), id_of(n)))).filter(|n| {
            if created(n).is_some_and(|t| t >= first) { return true; }
            away.members.push((kind, id_of(n)));
            false
        }).collect();
        let toasts = match kind { NoticeKind::Share => share_toasts(&arrivals, name_of), NoticeKind::Event => event_toasts(&arrivals).0 };
        out.extend(toasts.into_iter().map(|toast| QItem { owner: owner.into(), away: false, detailed: toast.ids.len() == 1,
            members: toast.ids.iter().map(|id| (kind, id.clone())).collect(), toast }));
    }
    if away.keep_visible(|_| true) { out.insert(0, away); }
    out
}

/// Keep arrivals on disk before allowing a toast or a server acknowledgement. The
/// state advances only after the history is durable.
pub fn store_pulled(c: &Client, login: &str, pulled: Pulled, quiet: bool, name_of: impl Fn(&Value) -> Option<String>) -> std::io::Result<()> {
    store_pulled_at(c, login, pulled, quiet, chrono::Utc::now().timestamp_millis(), name_of)
}

fn store_pulled_at(c: &Client, login: &str, pulled: Pulled, quiet: bool, now: i64,
    name_of: impl Fn(&Value) -> Option<String>) -> std::io::Result<()> {
    let owner = c.state_key();
    let mut pulls = PULLS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(state) = pulls.as_mut().and_then(|p| p.get_mut(&owner)) else { return Ok(()) };
    let mut seen = state.seen.clone();
    let cursors = pulled.batches.each_ref().map(|batch| batch.as_ref().map(|b| b.next.clone()));
    let [shares, events] = pulled.batches.map(|batch| batch.map(|b| b.notes));
    let shares = seen[0].fresh(&owner, shares.unwrap_or_default());
    let events = seen[1].fresh(&owner, events.unwrap_or_default());
    let new = if shares.is_empty() && events.is_empty() { HashSet::new() }
        else { retain_durable(c, login, &shares, &events, now, &name_of)? };
    state.seen = seen;
    for (i, cursor) in cursors.into_iter().enumerate() {
        if let Some(cursor) = cursor { state.cursors[i] = cursor; }
    }
    if !quiet { enqueue(toast_arrivals(&owner, shares, events, &new, state.first, &name_of)); }
    Ok(())
}

fn enqueue(items: impl IntoIterator<Item = QItem>) {
    let mut g = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    let q = g.get_or_insert_with(Queue::default);
    for i in items { q.push(i); }
}

pub fn next(client: Option<&Client>, ready: bool) -> Next {
    let owner = client.map(Client::state_key);
    let visible: HashSet<_> = client.map(|client| center(client.login_key(), |c| {
        c.visible_to(owner.as_deref()).filter(|e| !e.read).filter_map(|e| server_notice(&e.id))
            .filter_map(|(_, _, ty, _, id)| Some((NoticeKind::from_type(&ty)?, id))).collect()
    })).unwrap_or_default();
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    let q = queue.get_or_insert_with(Queue::default);
    q.items.retain_mut(|item| Some(item.owner.as_str()) != owner.as_deref() || item.keep_visible(|member| visible.contains(member)));
    q.next(owner.as_deref(), ready)
}

#[derive(Default)]
struct PendingAck {
    running: bool,
    retry: Option<std::time::Instant>,
}

/// Only an individual toast presents the notice itself. Summaries leave their members
/// on the server until the user opens or dismisses those entries in the bell.
pub fn shown(mut item: QItem) -> std::io::Result<()> {
    if !item.detailed { return Ok(()); }
    let Some((kind, id)) = item.members.pop() else { return Ok(()) };
    let Some((login, _)) = item.owner.split_once('\n') else { return Ok(()); };
    update(login, |c| {
        let key = c.visible_to(Some(&item.owner)).find(|entry| server_notice(&entry.id)
            .is_some_and(|(_, _, ty, _, server_id)| ty == kind.ty() && server_id == id))
            .map(|entry| entry.id.clone());
        if let Some(key) = key { c.pending_acks.insert(key); }
    })
}

#[derive(Clone, Copy)]
pub enum Interaction { Read, MarkAll, Dismiss, Clear }

pub fn interact(login: &str, ids: &[String], action: Interaction, save: bool) -> std::io::Result<()> {
    let apply = |next: &mut Center| {
        for id in ids {
            if save && matches!(action, Interaction::Read | Interaction::Dismiss)
                && server_notice(id).is_some() && next.entries.iter().any(|e| &e.id == id)
            {
                next.pending_acks.insert(id.clone());
            }
            match action {
                Interaction::Read | Interaction::MarkAll => next.mark_read(id),
                Interaction::Dismiss | Interaction::Clear => next.remove(id),
            }
        }
    };
    if save { update(login, apply) } else { center(login, apply); Ok(()) }
}

fn ack_batch(c: &Client, kind: NoticeKind, pending: &HashSet<String>) -> Vec<(String, String)> {
    let owner = c.state_key();
    let account = kind.account(c);
    pending.iter().filter_map(|key| {
        let (target, _, ty, acc, id) = server_notice(key)?;
        (owner == target && kind.ty() == ty && account == acc).then(|| (key.clone(), id))
    }).collect()
}

/// Run the scoped acknowledgement jobs off the window thread. Pending keys stay on disk
/// until the server confirms the write, including while the worker is in flight.
pub fn flush_acknowledgements(c: &std::sync::Arc<Client>) {
    let owner = c.state_key();
    let batches = {
        let mut acks = ACKS.lock().unwrap_or_else(|e| e.into_inner());
        let state = acks.get_or_insert_with(Default::default).entry(owner.clone()).or_default();
        if state.running || state.retry.is_some_and(|at| at > std::time::Instant::now()) { return; }
        let batches = center(c.login_key(), |history| NoticeKind::ALL.map(|kind| ack_batch(c, kind, &history.pending_acks)));
        if batches.iter().all(Vec::is_empty) { return; }
        state.running = true;
        batches
    };
    let c = c.clone();
    std::thread::spawn(move || {
        let mut retry = false;
        let mut confirmed = Vec::new();
        for (kind, batch) in NoticeKind::ALL.into_iter().zip(batches) {
            let ids: Vec<_> = batch.iter().map(|(_, id)| id.clone()).collect();
            let failed: HashSet<_> = acknowledge(&c, kind, &ids).into_iter().collect();
            retry |= !failed.is_empty();
            confirmed.extend(batch.into_iter().filter(|(_, id)| !failed.contains(id)).map(|(key, _)| key));
        }
        if !confirmed.is_empty() {
            retry |= update(c.login_key(), |history| {
                for key in confirmed { history.pending_acks.remove(&key); }
            }).is_err();
        }
        let mut acks = ACKS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(state) = acks.as_mut().and_then(|a| a.get_mut(&owner)) {
            state.running = false;
            state.retry = retry.then(|| std::time::Instant::now() + std::time::Duration::from_secs(30));
        }
    });
}

/// Destroy only notification records. In particular ShareNotification/set never
/// touches a mailbox/collection ACL or changes who has access to the object.
fn acknowledge(c: &Client, kind: NoticeKind, ids: &[String]) -> Vec<String> {
    let method = format!("{}/set", kind.ty());
    let account = kind.account(c);
    let mut failed = Vec::new();
    for batch in ids.chunks(c.max_set()) {
        let calls = json!([[&method, {"accountId": &account, "destroy": batch}, "0"]]);
        let confirmed = c.request(calls).ok().and_then(|r| r.into_iter().find(|x| x[0] == method.as_str()));
        failed.extend(batch.iter().filter(|id| {
            confirmed.as_ref().is_none_or(|r| !r[1]["destroyed"].as_array().is_some_and(|ids| ids.iter().any(|v| v == id.as_str()))
                && r[1]["notDestroyed"][id.as_str()]["type"] != "notFound")
        }).cloned());
    }
    failed
}

/// A server notice's durable key. Each login and JMAP account has its own ID space.
type ServerNotice = (String, String, String, String, String);

fn server_notice(id: &str) -> Option<ServerNotice> {
    let key: ServerNotice = serde_json::from_str(id.strip_prefix("notice:")?).ok()?;
    matches!(key.2.as_str(), "ShareNotification" | "CalendarEventNotification").then_some(key)
}

pub fn notice_login(id: &str) -> Option<String> { server_notice(id).map(|(_, login, _, _, _)| login) }

/// Add exactly one entry per server object and keep existing local read or dismiss state.
fn retain_durable(c: &Client, login: &str, shares: &[Value], events: &[Value], now: i64, name_of: &impl Fn(&Value) -> Option<String>)
    -> std::io::Result<HashSet<(&'static str, String)>>
{
    let owner = c.state_key();
    let calendar_account = c.account_for(crate::calendar::CAL);
    update(c.login_key(), |centre| {
        centre.retain_server_notices(&owner, login, &c.account, &calendar_account, shares, events, now, name_of)
    })
}

#[cfg(test)]
pub fn retain_server_notices(c: &Client, login: &str, shares: &[Value], events: &[Value], name_of: impl Fn(&Value) -> Option<String>) {
    retain_durable(c, login, shares, events, chrono::Utc::now().timestamp_millis(), &name_of).expect("persist test fixture notice");
}

#[cfg(test)]
pub(crate) fn reload_test_notice_history() {
    *ACKS.lock().unwrap() = None;
    *HISTORY.lock().unwrap() = None;
}

#[cfg(test)]
pub(crate) fn test_ack_backing_off(c: &Client) -> bool {
    ACKS.lock().unwrap().as_ref().and_then(|acks| acks.get(&c.state_key())).is_some_and(|state| !state.running && state.retry.is_some())
}

#[cfg(test)]
pub(crate) fn test_ack_pending(id: &str) -> bool {
    server_notice(id).and_then(|(owner, ..)| {
        let (login, _) = owner.split_once('\n')?;
        Some(center(login, |history| history.pending_acks.contains(id)))
    }).unwrap_or(false)
}

#[cfg(test)]
pub fn acknowledge_test_notice(c: &Client, id: &str) -> Result<(), &'static str> {
    let (owner, _, ty, account, id) = server_notice(id).ok_or("invalid notice")?;
    let kind = if ty == "ShareNotification" { NoticeKind::Share } else { NoticeKind::Event };
    if c.state_key() != owner || kind.account(c) != account { return Err("wrong notice owner"); }
    if acknowledge(c, kind, &[id]).is_empty() { Ok(()) } else { Err("not acknowledged") }
}

impl Center {
    fn retain_server_notices(&mut self, owner: &str, login: &str, mail: &str, calendar: &str,
        shares: &[Value], events: &[Value], now: i64, name_of: impl Fn(&Value) -> Option<String>) -> HashSet<(&'static str, String)> {
        let mut added = HashSet::new();
        let dismissed: HashSet<_> = self.dismissed.iter().map(String::as_str).collect();
        let mut existing: HashSet<_> = self.entries.iter().map(|entry| entry.id.clone()).collect();
        for (ty, acc, kind, notes) in [
            ("ShareNotification", mail, Kind::System, shares),
            ("CalendarEventNotification", calendar, Kind::Calendar, events),
        ] {
            for note in notes.iter().filter(|n| n["isDraft"] != true) {
                let Some(server_id) = note["id"].as_str().filter(|id| !id.is_empty()) else { continue };
                let id = format!("notice:{}", json!([owner, login, ty, acc, server_id]));
                if dismissed.contains(id.as_str()) || existing.contains(&id) { continue; }
                let single = std::slice::from_ref(note);
                let toast = if kind == Kind::Calendar { event_toasts(single).0.pop() }
                    else { share_toasts(single, &name_of).pop() };
                let Some(Toast { level, text, body, .. }) = toast else { continue };
                let time = created(note).unwrap_or(now);
                let target = if kind == Kind::Calendar { calendar_target(login) } else { String::new() };
                added.insert((ty, server_id.to_string()));
                existing.insert(id.clone());
                self.entries.push(Entry { id, time, level, title: text, body, read: false, kind, target });
            }
        }
        self.entries.sort_by_key(|e| std::cmp::Reverse(e.time));
        self.trim();
        let visible: HashSet<_> = self.entries.iter().filter_map(|e| server_notice(&e.id))
            .filter(|(key, _, _, _, _)| key == owner).map(|(_, _, ty, _, id)| (ty, id)).collect();
        added.retain(|(ty, id)| visible.contains(&(ty.to_string(), id.clone())));
        added
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lt(v: Vec<Toast>) -> Vec<(Level, String)> { v.into_iter().map(|t| (t.level, t.text)).collect() }
    fn lte(v: Vec<Toast>) -> Vec<(Level, String, String)> { v.into_iter().map(|t| (t.level, t.text, t.body)).collect() }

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
    fn server_notices_keep_read_state_and_types_across_pulls() {
        let share = json!({"id": "same", "name": "Studio", "objectType": "Mailbox", "newRights": {"mayReadItems": true}});
        let event = json!({"id": "same", "type": "created", "event": {"title": "Planning"}});
        let draft = json!({"id": "draft", "isDraft": true});
        let mut centre = Center::default();
        let events = [event, draft];
        let put = |c: &mut Center, login: &str| c.retain_server_notices(
            login, login, "m", "cal", std::slice::from_ref(&share), &events, 123, |_| None);
        assert_eq!(put(&mut centre, "first").len(), 2);
        assert_eq!(centre.unread(), 2);
        assert!(centre.entries.iter().any(|e| e.kind == Kind::System && e.title.contains("Studio")));
        let calendar = centre.entries.iter().find(|e| e.kind == Kind::Calendar).unwrap().id.clone();
        centre.mark_read(&calendar);
        let mut restored = Center::from_json(&centre.to_json());
        assert!(put(&mut restored, "first").is_empty());
        assert_eq!(restored.unread(), 1);
        put(&mut restored, "second");
        assert_eq!(restored.entries.len(), 4);
        restored.drop_accounts(&["first"]);
        assert_eq!(restored.entries.len(), 2);
        assert_eq!(restored.unread(), 2);
        assert!(server_notice(r#"notice:["first","first","Email","m","same"]"#).is_none());
    }

    #[test]
    fn share_toasts_carry_the_ids_they_show() {
        let r = json!({"mayRead": true});
        let one = share("Bob", "Calendar", "Team", Value::Null, r.clone());
        assert_eq!(share_toasts(std::slice::from_ref(&one), |_| None)[0].ids, vec![id_of(&one)]);
        let many: Vec<Value> = (0..4).map(|i| share("Cy", "FileNode", &format!("f{i}"), Value::Null, r.clone())).collect();
        let t = share_toasts(&many, |_| None);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].ids, many.iter().map(id_of).collect::<Vec<_>>());
    }

    #[test]
    fn stored_names_match_the_id_and_the_account_the_list_came_from() {
        let boxes = [json!({"id": "m1", "name": "Ops"})];
        let cals = [json!({"id": "B/c1", "_rid": "c1", "_acc": "B", "name": "Team"}), json!({"id": "c1", "_rid": "c1", "_acc": "A", "name": "Mine"})];
        let books = [json!({"id": "b1", "name": "Clients"})];
        let l = Lists { mailboxes: &boxes, mail_account: "A", calendars: &cals, books: &books, book_account: "A" };
        let n = |ty: &str, acc: &str, id: &str| json!({"objectType": ty, "objectAccountId": acc, "objectId": id});
        assert_eq!(stored_name(&n("Mailbox", "A", "m1"), &l).as_deref(), Some("Ops"));
        assert_eq!(stored_name(&n("Mailbox", "", "m1"), &l).as_deref(), Some("Ops"));
        assert_eq!(stored_name(&n("Mailbox", "B", "m1"), &l), None, "another account's folder with the same id");
        assert_eq!(stored_name(&n("AddressBook", "B", "b1"), &l), None);
        assert_eq!(stored_name(&n("AddressBook", "A", "b1"), &l).as_deref(), Some("Clients"));
        assert_eq!(stored_name(&n("Calendar", "B", "c1"), &l).as_deref(), Some("Team"));
        assert_eq!(stored_name(&n("Calendar", "A", "c1"), &l).as_deref(), Some("Mine"));
        assert_eq!(stored_name(&n("Calendar", "C", "c1"), &l), None);
        assert_eq!(stored_name(&n("FileNode", "A", "x"), &l), None);
    }

    #[test]
    fn a_pull_counts_only_for_its_own_session() {
        assert!(accept("ann", Some("ann")));
        assert!(!accept("ann", Some("bob")), "switched while it ran");
        assert!(!accept("ann", None), "signed out while it ran");
        let mut f = Flights::default();
        assert!(f.begin("ann"));
        assert!(!f.begin("ann"));
        assert!(f.begin("bob"), "another login's pull is its own");
        assert!(f.end("ann"));
        assert!(!f.end("bob"));
        assert!(f.begin("ann"));
    }

    fn item(owner: &str, text: &str) -> QItem {
        QItem { owner: owner.into(), members: vec![], away: false, detailed: false,
            toast: Toast { level: Level::Info, text: text.into(), body: String::new(), ids: vec![] } }
    }

    #[test]
    fn the_queue_waits_for_the_status_line_and_parks_other_sessions() {
        let mut q = Queue::default();
        q.push(item("ann", "one"));
        q.push(item("ann", "two"));
        assert_eq!(q.next(Some("ann"), false), Next::Wait);
        assert_eq!(q.next(Some("ann"), true), Next::Show(item("ann", "one")));
        q.push(item("bob", "b"));
        assert_eq!(q.next(Some("bob"), true), Next::Show(item("bob", "b")));
        assert_eq!(q.next(Some("bob"), true), Next::Idle);
        q.push(item("bob", "c"));
        assert_eq!(q.next(None, true), Next::Idle, "signed out");
        assert_eq!(q.next(Some("ann"), true), Next::Show(item("ann", "two")), "switching back resumes pending toasts");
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

    #[test]
    fn list_and_destroy_request_shapes() {
        assert_eq!(share_list_calls("A"), json!([
            ["ShareNotification/query", {"accountId": "A", "sort": [{"property": "created", "isAscending": true}]}, "0"],
            ["ShareNotification/get", {"accountId": "A", "#ids": {"resultOf": "0", "name": "ShareNotification/query", "path": "/ids"}}, "1"]]));
        let e = event_page_calls("C", 500, 500);
        assert_eq!(e[0][1], json!({"accountId": "C", "sort": [{"property": "created", "isAscending": true}], "position": 500, "limit": 500}));
        assert_eq!(e[1][1]["#ids"]["name"], "CalendarEventNotification/query");
        assert_eq!(e[1][1]["properties"], json!(EVENT_PROPERTIES));
        let ids: Vec<String> = (0..5).map(|i| format!("n{i}")).collect();
        let d = destroy_calls("ShareNotification", "A", &ids, 2);
        assert_eq!(d.len(), 3);
        assert_eq!(d[0], json!([["ShareNotification/set", {"accountId": "A", "destroy": ["n0", "n1"]}, "0"]]));
        assert_eq!(d[2][0][1]["destroy"], json!(["n4"]));
    }

    #[test]
    fn event_notifications_are_paged_and_a_failed_listing_is_an_error() {
        let calls = std::sync::Arc::new(Mutex::new(0));
        let n = calls.clone();
        let c = Client::fake("https://mail.example.test", "A", &[], move |req| {
            *n.lock().unwrap() += 1;
            let pos = req[0][1]["position"].as_u64().unwrap() as usize;
            let limit = req[0][1]["limit"].as_u64().unwrap() as usize;
            let count = if pos == 0 { limit } else { 1 };
            let ids: Vec<Value> = (0..count).map(|i| json!(format!("e{}", pos + i))).collect();
            let list: Vec<Value> = ids.iter().map(|i| json!({"id": i, "type": "created"})).collect();
            Ok(vec![json!(["CalendarEventNotification/query", {"ids": ids}, "0"]), json!(["CalendarEventNotification/get", {"list": list}, "1"])])
        });
        let got = list_events(&c).unwrap();
        assert_eq!(got.len(), c.max_get() + 1);
        assert_eq!(*calls.lock().unwrap(), 2);
        let c = Client::fake("https://mail.example.test", "A", &[], |_| Ok(vec![json!(["error", {"type": "unknownMethod"}, "0"])]));
        assert!(list_shares(&c).is_err());
    }

    fn share(by: &str, ty: &str, name: &str, old: Value, new: Value) -> Value {
        json!({"id": format!("{by}{ty}{name}"), "changedBy": {"name": by, "email": null, "principalId": by}, "objectType": ty, "objectAccountId": "B", "objectId": "x", "name": name, "oldRights": old, "newRights": new})
    }

    #[test]
    fn share_kinds_and_texts() {
        let r = json!({"mayRead": true});
        let notes = [share("Bob", "Calendar", "Team", Value::Null, r.clone()), share("Cy", "Mailbox", "Ops", r.clone(), json!({}))];
        assert_eq!(share_kind(&notes[0]), "shared");
        assert_eq!(share_kind(&notes[1]), "revoked");
        assert_eq!(share_kind(&share("D", "FileNode", "f", r.clone(), json!({"mayWrite": true}))), "changed");
        assert_eq!(lt(share_toasts(&notes, |_| None)), vec![
            (Level::Info, "Bob shared the calendar \"Team\" with you".to_string()),
            (Level::Warning, "Cy removed your access to the folder \"Ops\"".to_string()),
        ]);
    }

    #[test]
    fn many_by_one_person_or_unknown_names_are_summed() {
        let r = json!({"mayRead": true});
        let many: Vec<Value> = (0..3).map(|i| share("Bob", "AddressBook", &format!("b{i}"), r.clone(), Value::Null)).collect();
        assert_eq!(lt(share_toasts(&many, |_| None)), vec![(Level::Warning, "Bob changed your access to 3 shared items".to_string())]);
        // Stalwart's empty name: looked up, else summed
        let unnamed = [share("Ann", "Calendar", "", Value::Null, r.clone())];
        assert_eq!(share_toasts(&unnamed, |_| Some("Work".into()))[0].text, "Ann shared the calendar \"Work\" with you");
        assert_eq!(lt(share_toasts(&unnamed, |_| None)), vec![(Level::Info, "Ann changed your access to 1 shared item".to_string())]);
        let mut anon = share("x", "FileNode", "Docs", Value::Null, r);
        anon["changedBy"] = json!({"name": "", "email": "", "principalId": null});
        assert_eq!(share_toasts(&[anon], |_| None)[0].text, "Someone shared the file folder \"Docs\" with you");
    }

    #[test]
    fn event_texts_skip_drafts_and_sum_past_three() {
        let ev = |t: &str, title: &str, draft: bool| json!({"id": t, "type": t, "isDraft": draft, "changedBy": {"name": "Bob", "email": "bob@example.test"}, "comment": if t == "destroyed" { "Sorry" } else { "" }, "event": {"title": title}});
        let got = lte(event_toasts(&[ev("created", "Sync", false), ev("updated", "", false), ev("destroyed", "Lunch", false), ev("created", "Mine", true)]).0);
        assert_eq!(got, vec![
            (Level::Info, "Bob invited you to \"Sync\"".to_string(), String::new()),
            (Level::Info, "Bob updated \"Untitled event\"".to_string(), String::new()),
            (Level::Warning, "Bob cancelled \"Lunch\"".to_string(), "Sorry".to_string()),
        ]);
        let many: Vec<Value> = (0..4).map(|_| ev("updated", "x", false)).collect();
        assert_eq!(lte(event_toasts(&many).0), vec![(Level::Info, "Changes to events you take part in: 4".to_string(), String::new())]);
        let (none, drafts) = event_toasts(&[ev("created", "d", true)]);
        assert!(none.is_empty());
        assert_eq!(drafts, ["created"], "a draft is not announced but acknowledged");
        assert_eq!(event_toasts(&many).0[0].ids.len(), 4, "the summary acknowledges every one it sums");
    }

    #[test]
    fn seen_ids_are_shown_once_per_login() {
        let mut s = Seen::default();
        let l = |ids: &[&str]| ids.iter().map(|i| json!({"id": i})).collect::<Vec<_>>();
        assert_eq!(s.fresh("ann", l(&["1", "2"])).len(), 2);
        assert_eq!(s.fresh("ann", l(&["1", "2", "3"])), l(&["3"]));
        // another login starts over
        assert_eq!(s.fresh("bob", l(&["1"])).len(), 1);
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;

    #[test]
    fn a_switched_away_pull_releases_its_slot_even_if_the_same_login_returns() {
        let active = std::sync::Arc::new(Client::fake("https://pull-switch.example.test", "A", &[], |_| panic!("no network")));
        let other = std::sync::Arc::new(Client::fake("https://pull-switch.example.test", "B", &[], |_| panic!("no network")));
        let first = begin_pull(&active).unwrap();
        let second = begin_pull(&other).unwrap();
        let replacement = std::sync::Arc::new(Client::fake("https://pull-switch.example.test", "A", &[], |_| panic!("no network")));
        assert!(!std::sync::Arc::ptr_eq(&active, &replacement));
        assert_ne!(replacement.account_scope(), replacement.state_key());
        // A returns before its old worker. The queued read must run on the new client for A.
        assert!(begin_pull(&replacement).is_none());
        assert!(first.finish_for(Some(&replacement)));
        let rescheduled = begin_pull(&replacement).expect("A's queued refresh");
        assert!(begin_pull(&other).is_none(), "finishing A left B's slot alone");
        assert!(!second.finish_for(Some(&replacement)), "B's refresh does not run under A");
        assert!(!rescheduled.finish_for(Some(&replacement)));
    }

    #[test]
    fn a_reopened_login_keeps_its_cursor_but_starts_a_new_toast_cutoff() {
        let first = std::sync::Arc::new(Client::fake("https://cutoff.example.test", "A", &[], |_| panic!("no network")));
        let replacement = std::sync::Arc::new(Client::fake("https://cutoff.example.test", "A", &[], |_| panic!("no network")));
        let mut state = PullState::default();
        assert!(state.begin(&first, 1000));
        state.cursors[0].state = Some("s1".into());
        assert!(!state.begin(&first, 2000));
        assert_eq!(state.first, 1000);
        assert!(state.begin(&replacement, 3000));
        assert_eq!(state.first, 3000);
        assert_eq!(state.cursors[0].state.as_deref(), Some("s1"));
    }

    #[test]
    fn incremental_pulls_use_changes_then_only_a_bounded_created_query() {
        let reads = std::sync::Arc::new(Mutex::new(Vec::new()));
        let log = reads.clone();
        let c = Client::fake("https://pull-delta.example.test", "A", &[], move |req| {
            log.lock().unwrap().push(req.clone());
            let response = match req[0][0].as_str().unwrap() {
                "ShareNotification/changes" if req[0][1]["sinceState"] == "s0" =>
                    vec![json!(["ShareNotification/changes", {"oldState": "s0", "newState": "s1", "hasMoreChanges": false,
                        "created": ["new"], "updated": [], "destroyed": []}, "c"])],
                "ShareNotification/changes" => vec![json!(["error", {"type": "cannotCalculateChanges"}, "c"])],
                "ShareNotification/get" => vec![json!(["ShareNotification/get", {"state": "s2", "list": [{"id": "new"}]}, "g"])],
                "ShareNotification/query" => vec![json!(["ShareNotification/query", {"ids": []}, "0"]),
                    json!(["ShareNotification/get", {"list": []}, "1"])],
                method => panic!("Unexpected method {method}"),
            };
            Ok(response)
        });
        let first = fetch_notices(&c, NoticeKind::Share, &Cursor { state: Some("s0".into()), after: Some(4_000) }, 6_000).unwrap();
        assert_eq!(first.notes[0]["id"], "new");
        assert_eq!(reads.lock().unwrap().len(), 2);
        fetch_notices(&c, NoticeKind::Share, &first.next, 8_000).unwrap();
        let calls = reads.lock().unwrap();
        assert_eq!(calls.last().unwrap()[0][1]["filter"], json!({"after": "1970-01-01T00:00:04Z"}));
    }

    #[test]
    fn old_draft_retained_and_dismissed_notices_do_not_toast_again() {
        let notes = [
            json!({"id": "old", "created": "1970-01-01T00:00:01Z"}),
            json!({"id": "new", "created": "1970-01-01T00:00:06Z", "type": "created", "event": {"title": "New"}}),
            json!({"id": "draft", "created": "1970-01-01T00:00:06Z", "isDraft": true}),
        ];
        let mut c = Center::default();
        let new = c.retain_server_notices("owner", "login", "M", "C", &[], &notes, 5000, |_| None);
        let toasts = toast_arrivals("owner", vec![], notes.to_vec(), &new, 5000, &|_| None);
        assert_eq!(toasts[0].toast.text, "1 notification while you were away");
        assert!(!toasts[0].detailed);
        assert_eq!(toasts[1].toast.ids, ["new"]);
        assert_eq!(c.visible_to(Some("owner")).count(), 2);
        assert_eq!(c.visible_to(Some("other")).count(), 0);
        c.clear();
        let mut restarted = Center::from_json(&c.to_json());
        let new = restarted.retain_server_notices("owner", "login", "M", "C", &[], &notes, 5000, |_| None);
        assert!(new.is_empty());
        assert!(restarted.entries.is_empty());
        let toasts = toast_arrivals("owner", vec![], notes.to_vec(), &new, 5000, &|_| None);
        assert!(toasts.is_empty());
    }

    #[test]
    fn eighty_away_notices_survive_the_local_cap_and_are_not_acknowledged_by_the_summary() {
        let owner = "eighty-away";
        let old = |id: usize| json!({"id": id.to_string(), "created": "1970-01-01T00:00:01Z"});
        let shares: Vec<_> = (0..40).map(old).collect();
        let events: Vec<_> = (40..80).map(old).collect();
        let mut c = Center::default();
        for n in 0..MAX_ENTRIES { c.add(Level::Info, "New mail", "", 6000 + n as i64); }
        let added = c.retain_server_notices(owner, "login", "M", "C", &shares, &events, 5000, |_| None);
        let saved = Center::from_json(&c.to_json());
        assert_eq!(saved.entries.len(), 80 + MAX_ENTRIES);
        assert!(saved.dismissed.is_empty());
        let mut toasts = toast_arrivals(owner, shares, events, &added, 5000, &|_| None);
        assert_eq!(toasts.len(), 1);
        let toast = toasts.pop().unwrap();
        assert_eq!(toast.toast.text, "80 notifications while you were away");
        assert_eq!(toast.members.len(), 80);
        shown(toast).unwrap();
        assert!(center("", |history| history.pending_acks.iter().all(|key|
            server_notice(key).is_none_or(|(target, ..)| target != owner))));
    }

    #[test]
    fn overflow_stays_unacknowledged_and_dismissed_members_never_toast() {
        let owner = "capped";
        let mut c = Center::default();
        let events: Vec<_> = (0..MAX_SERVER_ENTRIES_PER_LOGIN + 1)
            .map(|n| json!({"id": n.to_string(), "created": "1970-01-01T00:00:01Z"})).collect();
        let added = c.retain_server_notices(owner, "login", "M", "C", &[], &events, 5000, |_| None);
        assert_eq!(added.len(), MAX_SERVER_ENTRIES_PER_LOGIN);
        assert!(c.dismissed.is_empty());
        let mut toast = toast_arrivals(owner, vec![], events, &added, 5000, &|_| None).pop().unwrap();
        let removed = c.entries.last().unwrap().id.clone();
        c.remove(&removed);
        let (_, _, _, _, server_id) = server_notice(&removed).unwrap();
        assert!(toast.keep_visible(|(_, id)| id != &server_id));
        assert_eq!(toast.members.len(), MAX_SERVER_ENTRIES_PER_LOGIN - 1);
        assert!(!toast.keep_visible(|_| false));
    }

    #[test]
    fn fresh_notice_is_saved_while_its_acknowledgement_waits_for_the_toast() {
        let c = std::sync::Arc::new(Client::fake("https://notice-order.example.test", "A", &[], |_| panic!("no network")));
        let job = begin_pull_at(&c, 5_000).unwrap();
        let note = json!({"id": "pending", "created": "1970-01-01T00:00:06Z", "type": "created", "event": {"title": "Meeting"}});
        let batches = [None, Some(Batch { next: Cursor::default(), notes: vec![note] })];
        store_pulled_at(&c, "login", Pulled { batches }, false, job.now, |_| None).unwrap();
        finish_pull(&job.owner);
        center(c.login_key(), |centre| {
            let entry = centre.visible_to(Some(&job.owner)).find(|e| server_notice(&e.id).is_some_and(|key| key.0 == job.owner)).unwrap();
            let saved = Center::from_json(&serde_json::from_slice(&std::fs::read(path(c.login_key()).unwrap()).unwrap()).unwrap());
            assert!(saved.entries.contains(entry));
        });
        let pending = || center(c.login_key(), |history| ack_batch(&c, NoticeKind::Event, &history.pending_acks)
            .iter().any(|(_, id)| id == "pending"));
        assert!(!pending());
        let toast = QUEUE.lock().unwrap().as_mut().unwrap().next(Some(&job.owner), true);
        let Next::Show(toast) = toast else { panic!("no queued notice") };
        shown(toast).unwrap();
        assert!(pending());
    }

    #[test]
    fn mark_all_read_is_local_but_open_and_dismiss_can_acknowledge() {
        let c = Client::fake("https://notice-bulk-read.example.test", "a", &[], |_| panic!("no network"));
        let owner = c.state_key();
        let notes = [json!({"id": "open"}), json!({"id": "dismiss"})];
        retain_server_notices(&c, "login", &notes, &[], |_| None);
        let ids = ["open", "dismiss"].map(|id| format!("notice:{}", json!([owner, "login", "ShareNotification", "a", id])));
        interact(c.login_key(), &ids, Interaction::MarkAll, true).unwrap();

        let saved = Center::from_json(&serde_json::from_slice(&std::fs::read(path(c.login_key()).unwrap()).unwrap()).unwrap());
        assert!(ids.iter().all(|id| saved.entries.iter().any(|e| &e.id == id && e.read)));
        let pending = || center(c.login_key(), |history| ack_batch(&c, NoticeKind::Share, &history.pending_acks)
            .into_iter().map(|(_, id)| id).collect::<HashSet<_>>());
        assert!(pending().is_empty());

        interact(c.login_key(), &ids[..1], Interaction::Read, true).unwrap();
        assert_eq!(pending(), HashSet::from(["open".into()]));
        interact(c.login_key(), &ids[1..], Interaction::Dismiss, true).unwrap();
        assert_eq!(pending(), HashSet::from(["open".into(), "dismiss".into()]));
    }

    #[test]
    fn pending_acknowledgements_survive_reload_and_keep_their_account_scope() {
        let alice = Client::fake("https://notice-restart.example.test", "A", &[], |_| panic!("no network"));
        let bob = Client::fake("https://notice-restart.example.test", "B", &[], |_| panic!("no network"));
        let key = |owner, account| format!("notice:{}", json!([owner, "login", "ShareNotification", account, "same"]));
        let mut original = Center::default();
        let alice_key = key(alice.state_key(), "A");
        let bob_key = key(bob.state_key(), "B");
        original.pending_acks.extend([alice_key.clone(), bob_key.clone(), key(alice.state_key(), "former")]);
        let saved = serde_json::to_string(&original.to_json()).unwrap();
        let reopened = Center::from_json(&serde_json::from_str(&saved).unwrap());
        assert_eq!(ack_batch(&alice, NoticeKind::Share, &reopened.pending_acks), [(alice_key, "same".into())]);
        assert_eq!(ack_batch(&bob, NoticeKind::Share, &reopened.pending_acks), [(bob_key, "same".into())]);
        assert!(ack_batch(&alice, NoticeKind::Event, &reopened.pending_acks).is_empty());
    }

    #[test]
    fn acknowledgement_only_addresses_the_notification_and_retries_refusals() {
        let c = Client::fake("https://notice-ack.example.test", "A", &[], |calls| {
            assert_eq!(calls, &json!([["ShareNotification/set", {"accountId": "A", "destroy": ["ok", "gone", "no"]}, "0"]]));
            Ok(vec![json!(["ShareNotification/set", {"destroyed": ["ok"], "notDestroyed": {
                "gone": {"type": "notFound"}, "no": {"type": "forbidden"}}}, "0"])])
        });
        assert_eq!(acknowledge(&c, NoticeKind::Share, &["ok".into(), "gone".into(), "no".into()]), ["no"]);
    }
}
