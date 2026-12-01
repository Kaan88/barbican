//! Server notifications and the notification centre (G-045).
//!
//! * ShareNotification (RFC 9670 §3): someone shared a collection with the user, changed their
//!   access or took it away. CalendarEventNotification (draft-ietf-jmap-calendars §7): another
//!   participant invited the user, changed or cancelled an event. Both are pulled at sign-in (the
//!   push stream's open) and on their push, shown as toasts and then destroyed on the server
//!   ("acknowledged"), as Bulwark does (lib/pending-notification-store.ts:44-93,
//!   components/layout/share-notification-toaster.tsx:91-144,
//!   components/layout/calendar-event-notification-toaster.tsx:17-58,
//!   stores/email-store.ts:7566-7579, lib/jmap/client.ts:8085-8133 and 8441-8471).
//! * The centre behind the bell in the rail (components/notifications/notification-center.tsx,
//!   stores/notification-center-store.ts): the last 50 warnings and errors, newest first, kept on
//!   this device until the last account signs out; an entry is unread until "Mark all read",
//!   "Clear" empties the list. Bulwark records error and warning toasts there
//!   (stores/toast-store.ts:57-63): of ours, a revoked share and a cancelled event.
use crate::jmap::Client;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Mutex;

/// Bulwark MAX_ENTRIES (stores/notification-center-store.ts:10).
pub const MAX_ENTRIES: usize = 50;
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
#[derive(Default, Debug, PartialEq)]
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
        self.entries.truncate(MAX_ENTRIES);
        id
    }
    /// Unread entries of a kind (`None`: all).
    pub fn unread_of(&self, kind: Option<Kind>) -> usize { self.entries.iter().filter(|e| !e.read && kind.is_none_or(|k| e.kind == k)).count() }
    /// Removes one entry.
    pub fn remove(&mut self, id: &str) { self.entries.retain(|e| e.id != id); }
    /// An entry read (the centre marks it when it is opened or its mark is pressed).
    pub fn mark_read(&mut self, id: &str) { for e in self.entries.iter_mut().filter(|e| e.id == id) { e.read = true; } }
    pub fn mark_all_read(&mut self) { for e in &mut self.entries { e.read = true; } }
    pub fn clear(&mut self) { self.entries.clear(); }
    pub fn unread(&self) -> usize { self.entries.iter().filter(|e| !e.read).count() }

    pub fn to_json(&self) -> Value {
        Value::Array(self.entries.iter().map(|e| json!({"id": e.id, "time": e.time, "level": e.level.name(), "title": e.title, "body": e.body, "read": e.read, "kind": e.kind.name(), "target": e.target})).collect())
    }
    /// What was saved; malformed entries are dropped (Bulwark isEntry).
    pub fn from_json(v: &Value) -> Center {
        let entries: Vec<Entry> = v.as_array().map(|a| a.iter().filter_map(|e| Some(Entry {
            id: e["id"].as_str()?.into(), time: e["time"].as_i64()?, level: Level::parse(e["level"].as_str()?)?,
            title: e["title"].as_str()?.into(), body: e["body"].as_str()?.into(), read: e["read"].as_bool()?,
            kind: Kind::parse(e["kind"].as_str().unwrap_or("")), target: e["target"].as_str().unwrap_or("").into(),
        })).take(MAX_ENTRIES).collect()).unwrap_or_default();
        Center { next: entries.len() as u64, entries }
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

/// Acknowledge shown notifications; a failure only means they show again later (Bulwark logs it).
pub fn acknowledge(c: &Client, ty: &str, account: &str, ids: &[String]) {
    for calls in destroy_calls(ty, account, ids, c.max_set()) { let _ = c.request(calls); }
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

/// The toasts of event notifications, and the drafts: the user's own unsent changes, never
/// announced but acknowledged as Bulwark does (calendar-event-notification-toaster.tsx:30-50).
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

/// Ids already shown for a login: a fetch racing an acknowledge must not show them again
/// (pending-notification-store.ts:47-49).
#[derive(Default, Debug)]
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

/// A toast to show (`None`: only acknowledge, the drafts), and what to destroy once it was shown.
#[derive(Clone, Debug, PartialEq)]
pub struct QItem { pub owner: String, pub toast: Option<Toast>, pub ack: (&'static str, String, Vec<String>) }

/// The notifications' own toast queue: other toasts cannot drop it, an item is shown only when
/// the window can show it, and it is acknowledged only once it was shown.
#[derive(Default, Debug)]
pub struct Queue { items: std::collections::VecDeque<QItem> }

#[derive(Debug, PartialEq)]
pub enum Next { Idle, Wait, Show(QItem) }

impl Queue {
    pub fn push(&mut self, item: QItem) { self.items.push_back(item); }
    pub fn clear(&mut self) { self.items.clear(); }
    /// The next step: items of another login than `current` go (a switch or sign-out); a toast
    /// waits until the window is `ready` (shown, not minimised, its toast line free); an
    /// acknowledgement alone goes at once.
    pub fn next(&mut self, current: Option<&str>, ready: bool) -> Next {
        self.items.retain(|i| current == Some(i.owner.as_str()));
        let Some(front) = self.items.front() else { return Next::Idle };
        if front.toast.is_some() && !ready { return Next::Wait; }
        Next::Show(self.items.pop_front().expect("front"))
    }
}

// ---------------- the centre on disk ----------------

static CENTER: Mutex<Option<Center>> = Mutex::new(None);

fn path() -> std::path::PathBuf { crate::config_dir().join(FILE) }

/// Run `f` on the centre (read from disk the first time); `save` writes it back (an empty list
/// removes the file).
pub fn center<T>(f: impl FnOnce(&mut Center) -> T, save: bool) -> T {
    let mut g = CENTER.lock().unwrap_or_else(|e| e.into_inner());
    let c = g.get_or_insert_with(|| std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str(&s).ok()).map(|v| Center::from_json(&v)).unwrap_or_default());
    let out = f(c);
    if save {
        let _ = if c.entries.is_empty() { std::fs::remove_file(path()) } else { std::fs::write(path(), c.to_json().to_string()) };
    }
    out
}

/// Add an entry to the centre (warnings and errors, as Bulwark's toasts do).
/// Without a signed-in session nothing is kept: the list was wiped with the last account.
pub fn record(level: Level, title: &str, body: &str) {
    record_kind(Kind::System, level, title, body, "");
}

/// [`record`] for an entry of a kind (new mail, a reminder) with what a click on it opens.
pub fn record_kind(kind: Kind, level: Level, title: &str, body: &str, target: &str) {
    if crate::livesync::current().is_none() { return; }
    center(|c| c.add_kind(kind, level, title, body, target, chrono::Utc::now().timestamp_millis()), true);
    crate::ui::post::hop(|_, cx| cx.request_redraw_all());
}

/// One of several accounts signed out: its mail entries go, the others stay.
pub fn forget_account(accounts: &[&str]) {
    center(|c| c.drop_accounts(accounts), true);
}

/// The target of a calendar entry: "calendar", with the account's login when it is known.
pub fn calendar_target(account: &str) -> String {
    if account.is_empty() { "calendar".into() } else { format!("calendar:{account}") }
}

/// Whether a target opens the calendar.
pub fn is_calendar_target(t: &str) -> bool { t == "calendar" || t.starts_with("calendar:") }

/// The last account signed out: the list goes (Bulwark onFullSignOut), the file with the wipe.
pub fn forget() {
    *CENTER.lock().unwrap_or_else(|e| e.into_inner()) = Some(Center::default());
}

// ---------------- the session's pulls and toast queue ----------------

/// Shown ids of share and of event notifications.
static SEEN: Mutex<Option<(Seen, Seen)>> = Mutex::new(None);
static FLIGHTS: Mutex<Option<Flights>> = Mutex::new(None);
static QUEUE: Mutex<Option<Queue>> = Mutex::new(None);

/// The session ended: nothing of it is still shown, acknowledged or waited for.
pub fn forget_session() {
    *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *FLIGHTS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *QUEUE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Start a pull for login `owner` (a push, a sign-in): false when one runs already (it pulls once
/// more when it ends, see [`pulled`]).
pub fn begin_pull(owner: &str) -> bool {
    FLIGHTS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Flights::default).begin(owner)
}

/// Read both notification kinds the server offers (blocking).
pub fn pull(c: &Client) -> (Vec<Value>, Vec<Value>) {
    let shares = if c.has(PRINCIPALS) { list_shares(c).unwrap_or_default() } else { vec![] };
    let events = if c.has(crate::calendar::CAL) { list_events(c).unwrap_or_default() } else { vec![] };
    (shares, events)
}

/// A pull of `owner` ended: what it found that was not shown yet (`None` when the session
/// changed meanwhile), and whether to pull once more (a push came while it ran).
pub fn pulled(owner: &str, shares: Vec<Value>, events: Vec<Value>) -> (Option<(Vec<Value>, Vec<Value>)>, bool) {
    let again = FLIGHTS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Flights::default).end(owner);
    if !accept(owner, crate::livesync::current_key().as_deref()) { return (None, again); }
    let mut g = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let s = g.get_or_insert_with(Default::default);
    (Some((s.0.fresh(owner, shares), s.1.fresh(owner, events))), again)
}

fn enqueue(items: Vec<QItem>) {
    let mut g = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    let q = g.get_or_insert_with(Queue::default);
    for i in items { q.push(i); }
}

/// Queue the toasts of new event notifications of `owner` (account `acc`); drafts are only
/// acknowledged. The events on screen should be read again (livesync).
pub fn queue_events(owner: &str, acc: &str, events: &[Value]) {
    if events.is_empty() { return; }
    let (toasts, drafts) = event_toasts(events);
    let mut items: Vec<QItem> = toasts.into_iter().map(|t| QItem { owner: owner.into(), ack: ("CalendarEventNotification", acc.into(), t.ids.clone()), toast: Some(t) }).collect();
    if !drafts.is_empty() { items.push(QItem { owner: owner.into(), toast: None, ack: ("CalendarEventNotification", acc.into(), drafts) }); }
    enqueue(items);
}

/// Queue the toasts of new share notifications of `owner` (account `acc`), named by `name_of`:
/// the name a list had before its refresh, else the one it has now (Bulwark
/// share-notification-toaster.tsx:109 and 117-119; the UI refreshes the lists first, waiting at
/// most [`LIST_WAIT`]).
pub fn queue_shares(owner: &str, acc: &str, notes: &[Value], name_of: impl Fn(&Value) -> Option<String>) {
    if !crate::livesync::is_current(owner) { return; }
    enqueue(share_toasts(notes, name_of).into_iter().map(|t| QItem { owner: owner.into(), ack: ("ShareNotification", acc.into(), t.ids.clone()), toast: Some(t) }).collect());
}

/// How long share toasts wait for a list that does not load (the load failed).
pub const LIST_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

/// The queue's next step: `ready` when the window can show a toast (shown, not minimised, its
/// toast line free). Show the item's toast (if any) for the accessibility toast time (at least
/// 3 s), then call [`shown`] and ask again; `Wait`: ask again in a second.
pub fn next(ready: bool) -> Next {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Queue::default).next(crate::livesync::current_key().as_deref(), ready)
}

/// An item's toast is on screen: a warning stays in the centre, and what it showed is
/// acknowledged on the server (run the returned job off the UI thread). Only for the session it
/// belongs to.
pub fn shown(item: QItem) -> Option<impl FnOnce() + Send> {
    if let Some(t) = &item.toast { if t.level != Level::Info { record(t.level, &t.text, &t.body); } }
    let c = crate::livesync::current().filter(|c| c.state_key() == item.owner)?;
    let (ty, acc, ids) = item.ack;
    (!ids.is_empty()).then(move || move || acknowledge(&c, ty, &acc, &ids))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lt(v: Vec<Toast>) -> Vec<(Level, String)> { v.into_iter().map(|t| (t.level, t.text)).collect() }
    fn lte(v: Vec<Toast>) -> Vec<(Level, String, String)> { v.into_iter().map(|t| (t.level, t.text, t.body)).collect() }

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

    fn item(owner: &str, text: Option<&str>, ids: &[&str]) -> QItem {
        QItem { owner: owner.into(), toast: text.map(|t| Toast { level: Level::Info, text: t.into(), body: String::new(), ids: ids.iter().map(|s| s.to_string()).collect() }),
            ack: ("ShareNotification", "A".into(), ids.iter().map(|s| s.to_string()).collect()) }
    }

    #[test]
    fn the_queue_hands_out_acknowledgements_only_with_a_shown_toast() {
        let mut q = Queue::default();
        q.push(item("ann", Some("one"), &["n1"]));
        q.push(item("ann", None, &["d1"]));
        q.push(item("ann", Some("two"), &["n2"]));
        // not shown (minimised, the toast line busy): nothing is handed out, nothing lost
        assert_eq!(q.next(Some("ann"), false), Next::Wait);
        assert_eq!(q.next(Some("ann"), true), Next::Show(item("ann", Some("one"), &["n1"])));
        // the drafts' acknowledgement needs no toast line
        assert_eq!(q.next(Some("ann"), false), Next::Show(item("ann", None, &["d1"])));
        // a switch: ann's rest goes unshown and unacknowledged (it comes back with ann's next pull)
        q.push(item("bob", Some("b"), &["m1"]));
        assert_eq!(q.next(Some("bob"), true), Next::Show(item("bob", Some("b"), &["m1"])));
        assert_eq!(q.next(Some("bob"), true), Next::Idle);
        q.push(item("bob", Some("c"), &["m2"]));
        assert_eq!(q.next(None, true), Next::Idle, "signed out");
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
        let mixed = json!([{"id": "x", "time": 1, "level": "bogus", "title": "t", "body": "", "read": false}, {"id": "y"}, c.to_json()[0].clone()]);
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
    fn a_pull_without_the_session_shows_nothing_and_forgetting_clears_the_queue() {
        assert!(begin_pull("x"));
        assert!(!begin_pull("x"), "a second pull joins the running one");
        let (fresh, again) = pulled("x", vec![json!({"id": "n1"})], vec![]);
        assert!(fresh.is_none(), "no session: not shown");
        assert!(again, "one more pull was asked for");
        enqueue(vec![QItem { owner: "x".into(), toast: None, ack: ("ShareNotification", "a".into(), vec!["n1".into()]) }]);
        forget_session();
        assert!(QUEUE.lock().unwrap().is_none());
    }
}
