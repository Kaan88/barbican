//! Mail folders reachable through the active login's JMAP Session.
use crate::{jmap::Client, mail::{self, Folder}, settings::{self, Settings}, unified, ui_types::SettingRow};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::{HashMap, HashSet}};

pub const SHOW: &str = "showSharedMailAccounts";
pub const COMPACT: &str = "compactSharedMailboxes";
pub const HIDDEN: &str = "hiddenSharedMailAccounts";
pub const ORDER: &str = "sharedMailAccountOrder";
pub const ALL_FOLDERS: &str = "allMailFolderIds";
pub const ALL_VIEW: &str = "enableCrossAllView";
pub const ALL_MAIL: &str = "__all_mail";
pub const ACCOUNT_HEADER: &str = "*"; // outside the JMAP Id alphabet
pub const ACTION: &str = "shared-mail:";

#[derive(Clone)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub boxes: Vec<Value>,
}

#[derive(Default)]
struct Sidebar {
    owner: String,
    login: String,
    accounts: Vec<Account>,
}

thread_local! { static SIDE: RefCell<Sidebar> = RefCell::new(Sidebar::default()); }

pub fn clear() { SIDE.with(|s| *s.borrow_mut() = Sidebar::default()); }

pub fn install(owner: String, login: String, accounts: Vec<Account>) {
    SIDE.with(|s| *s.borrow_mut() = Sidebar { owner, login, accounts });
}

/// Resolve shares with the current Session, including a share granted since sign-in.
pub fn fetch(c: &Client, rediscover: bool) -> Result<Vec<Account>, String> {
    if rediscover { c.refresh_session()?; }
    let session = c.session_snapshot();
    let mut accounts = Vec::new();
    for id in unified::shared_accounts(&session, &c.account) {
        let name = session["accounts"][&id]["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(&id).to_owned();
        let boxes = unified::mailboxes_of(c, &id)?;
        if !boxes.is_empty() { accounts.push(Account { id, name, boxes }); }
    }
    Ok(accounts)
}

pub fn names() -> Vec<Account> { SIDE.with(|s| s.borrow().accounts.clone()) }

pub fn folder(id: &str) -> Option<Value> {
    let (login, account, real) = folder_ref(id)?;
    SIDE.with(|s| {
        let s = s.borrow();
        if login != s.login { return None; }
        s.accounts.iter().find(|a| a.id == account)?.boxes.iter().find(|b| b["id"] == real).cloned()
    })
}

pub fn folder_ref(id: &str) -> Option<(&str, &str, &str)> {
    let (login, account, real) = unified::parse_row(id)?;
    Some((login, account?, real))
}

pub fn is_shared(id: &str) -> bool { folder_ref(id).is_some() }

pub fn ids(prefs: &Settings, key: &str, owner: &str) -> Option<Vec<String>> {
    Some(prefs.prefs.get(key)?[owner].as_array()?.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
}

fn save_ids(key: &str, owner: &str, ids: Vec<String>) {
    let p = Settings::load();
    let mut map = p.prefs.get(key).and_then(Value::as_object).cloned().unwrap_or_default();
    map.insert(owner.into(), json!(ids));
    settings::set_pref(key, Value::Object(map));
}

pub fn valid_pref(v: &Value) -> bool {
    v.as_object().is_some_and(|m| m.values().all(|v| v.as_array().is_some_and(|a| a.iter().all(Value::is_string))))
}

fn ordered<'a>(s: &'a Sidebar, prefs: &Settings) -> Vec<&'a Account> {
    let order = ids(prefs, ORDER, &s.owner).unwrap_or_default();
    let mut accounts: Vec<_> = s.accounts.iter().collect();
    accounts.sort_by_cached_key(|a| (order.iter().position(|id| id == &a.id).unwrap_or(usize::MAX), a.name.to_lowercase(), a.id.clone()));
    accounts
}

/// A compact account makes its Inbox the heading. Empty special folders can be
/// omitted as long as doing so does not hide their children.
fn account_rows(account: &Account, login: &str, compact: bool, totals: bool) -> Vec<Folder> {
    let valid: HashSet<_> = account.boxes.iter().filter_map(|b| b["id"].as_str()).collect();
    let mut children: HashMap<&str, Vec<&Value>> = HashMap::new();
    for b in account.boxes.iter().filter(|b| b["id"].is_string()) {
        let parent = b["parentId"].as_str().filter(|p| valid.contains(p)).unwrap_or("");
        children.entry(parent).or_default().push(b);
    }
    for siblings in children.values_mut() { siblings.sort_by_key(|b| crate::folders::sibling_key(b, false)); }
    let inbox = compact.then(|| children.get("").and_then(|roots| roots.iter().copied().find(|b| b["role"] == "inbox"))).flatten();
    let root = inbox.and_then(|b| b["id"].as_str()).unwrap_or(ACCOUNT_HEADER);
    let mut out = vec![make_row(login, &account.id, root, &account.name, inbox, 0, totals)];
    let mut roots = children.get("").cloned().unwrap_or_default();
    if inbox.is_some() { roots.sort_by_key(|b| b["role"].as_str().is_some_and(|role| !role.is_empty())); }
    let mut stack: Vec<_> = roots.into_iter().rev().map(|b| (b, 1)).collect();
    if let Some(boxes) = children.get(root) { stack.extend(boxes.iter().rev().map(|b| (*b, 1))); }
    let mut seen = HashSet::from([root]);
    while let Some((b, depth)) = stack.pop() {
        let Some(id) = b["id"].as_str().filter(|id| seen.insert(*id)) else { continue };
        let empty_special = matches!(b["role"].as_str(), Some("drafts" | "scheduled" | "junk" | "trash"))
            && b["totalEmails"] == 0 && !children.contains_key(id);
        if inbox.is_some() && empty_special { continue; }
        out.push(make_row(login, &account.id, id, b["name"].as_str().unwrap_or(""), Some(b), depth, totals));
        if let Some(boxes) = children.get(id) { stack.extend(boxes.iter().rev().map(|b| (*b, depth + 1))); }
    }
    out
}

fn make_row(login: &str, account: &str, id: &str, name: &str, b: Option<&Value>, depth: i32, totals: bool) -> Folder {
    let role = b.and_then(|b| b["role"].as_str()).unwrap_or("");
    let count = |key| b.and_then(|b| b[key].as_i64()).unwrap_or(0);
    let (unread, total) = (count("unreadEmails"), count("totalEmails"));
    Folder {
        id: unified::row_id(login, Some(account), id), name: name.into(), depth,
        icon: mail::role_icon(role).into(), unread: unread as i32, total: total as i32,
        count: if totals { mail::count_text(role, unread, total) } else if unread > 0 { unread.to_string() } else { String::new() },
        ..Folder::default()
    }
}

pub fn rows() -> Vec<Folder> {
    let prefs = Settings::load();
    if !prefs.bool(SHOW, true) { return vec![]; }
    SIDE.with(|s| {
        let s = s.borrow();
        let hidden = ids(&prefs, HIDDEN, &s.owner).unwrap_or_default();
        ordered(&s, &prefs).into_iter().filter(|a| !hidden.contains(&a.id))
            .flat_map(|a| account_rows(a, &s.login, prefs.bool(COMPACT, false), prefs.bool("showFolderTotalCount", false))).collect()
    })
}

pub fn destinations(account: &str) -> Vec<Folder> {
    SIDE.with(|s| {
        let s = s.borrow();
        let Some(a) = s.accounts.iter().find(|a| a.id == account) else { return vec![] };
        let mut rows = account_rows(a, &s.login, false, false);
        rows.remove(0);
        rows
    })
}

fn setting(kind: &str, key: String, label: &str, text: &str) -> SettingRow {
    SettingRow { kind: kind.into(), key, label: label.into(), text: text.into(), ..SettingRow::default() }
}

pub fn settings_rows(p: &Settings) -> Vec<SettingRow> {
    SIDE.with(|s| {
        let s = s.borrow();
        if s.owner.is_empty() { return vec![]; }
        let mut rows = Vec::new();
        if !s.accounts.is_empty() {
            rows.push(setting("section", String::new(), "Shared mail accounts", ""));
            let hidden = ids(p, HIDDEN, &s.owner).unwrap_or_default();
            let ordered = ordered(&s, p);
            for (i, a) in ordered.iter().enumerate() {
                rows.push(setting("button", format!("{ACTION}visibility:{}", a.id), &a.name,
                    if hidden.contains(&a.id) { "Show" } else { "Hide" }));
                if i > 0 { rows.push(setting("button", format!("{ACTION}up:{}", a.id), &format!("Move {} up", a.name), "Move up")); }
                if i + 1 < ordered.len() { rows.push(setting("button", format!("{ACTION}down:{}", a.id), &format!("Move {} down", a.name), "Move down")); }
            }
        }
        if unified::enabled() {
            let on = p.bool(ALL_VIEW, false);
            rows.push(setting("section", String::new(), "All mail", ""));
            rows.push(setting("button", format!("{ACTION}all:"), "All mail view", if on { "Hide" } else { "Show" }));
            if on {
                let boxes = mail::mailboxes();
                let selected = ids(p, ALL_FOLDERS, &s.owner).unwrap_or_else(|| default_all_folders(&boxes));
                for b in &boxes {
                    let Some((id, name)) = b["id"].as_str().zip(b["name"].as_str()) else { continue };
                    rows.push(setting("button", format!("{ACTION}folder:{id}"), name,
                        if selected.iter().any(|f| f == id) { "Exclude" } else { "Include" }));
                }
                rows.push(setting("button", format!("{ACTION}reset:"), "All mail folder selection", "Use defaults"));
            }
        }
        rows
    })
}

pub fn default_all_folders(boxes: &[Value]) -> Vec<String> {
    boxes.iter().filter(|b| b["role"].as_str().is_none_or(|r| r == "inbox" || r.is_empty()))
        .filter_map(|b| b["id"].as_str().map(str::to_owned)).collect()
}

pub fn change(key: &str) {
    let Some((op, target)) = key.strip_prefix(ACTION).and_then(|k| k.split_once(':')) else { return };
    let prefs = Settings::load();
    SIDE.with(|s| {
        let s = s.borrow();
        if s.owner.is_empty() { return; }
        match op {
            "visibility" if s.accounts.iter().any(|a| a.id == target) => {
                let mut hidden = ids(&prefs, HIDDEN, &s.owner).unwrap_or_default();
                if let Some(i) = hidden.iter().position(|id| id == target) { hidden.remove(i); }
                else { hidden.push(target.into()); }
                save_ids(HIDDEN, &s.owner, hidden);
            }
            "up" | "down" => {
                let mut order: Vec<_> = ordered(&s, &prefs).into_iter().map(|a| a.id.clone()).collect();
                let Some(i) = order.iter().position(|id| id == target) else { return };
                let other = if op == "up" { i.checked_sub(1) } else { Some(i + 1).filter(|j| *j < order.len()) };
                if let Some(j) = other { order.swap(i, j); save_ids(ORDER, &s.owner, order); }
            }
            "all" => settings::set_pref(ALL_VIEW, json!(!prefs.bool(ALL_VIEW, false))),
            "folder" => {
                let boxes = mail::mailboxes();
                if !boxes.iter().any(|b| b["id"] == target) { return; }
                let mut selected = ids(&prefs, ALL_FOLDERS, &s.owner).unwrap_or_else(|| default_all_folders(&boxes));
                if let Some(i) = selected.iter().position(|id| id == target) { selected.remove(i); }
                else { selected.push(target.into()); }
                save_ids(ALL_FOLDERS, &s.owner, selected);
            }
            "reset" => {
                let mut map = prefs.prefs.get(ALL_FOLDERS).and_then(Value::as_object).cloned().unwrap_or_default();
                map.remove(&s.owner);
                settings::set_pref(ALL_FOLDERS, Value::Object(map));
            }
            _ => {}
        }
    });
}
