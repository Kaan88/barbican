//! The mail screen's at-a-glance data (design/mockups BNMail / NordMail): the list header
//! (folder title, unread count, greeting), the Bento summary tiles (flagged mail), the storage
//! meter and the sender panel beside the reader (contact details, recent mail from the sender,
//! files they sent). Everything here is read-only and comes from the account; nothing is made up.
use crate::jmap::Client;
use chrono::{Local, Timelike};
use serde_json::{json, Value};
use std::cell::RefCell;

thread_local! {
    /// First name from the sending identity, for "Good morning, Alex."
    static FIRST_NAME: RefCell<String> = const { RefCell::new(String::new()) };
}

/// One line of a panel list: a message subject or file name, its date, and the message id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PRow {
    pub label: String,
    pub value: String,
    pub tone: String,
}

fn prow(label: &str, value: &str, tone: &str) -> PRow {
    PRow { label: label.into(), value: value.into(), tone: tone.into() }
}

/// The first name in the identities' display names ("" when none has one).
pub fn first_name(identities: &[Value]) -> String {
    identities.iter().filter_map(|i| i["name"].as_str()).find(|n| !n.trim().is_empty() && !n.contains('@'))
        .and_then(|n| n.split_whitespace().next()).unwrap_or("").to_string()
}

/// Remember the user's first name (from an identity's display name).
pub fn set_name(identities: &[Value]) {
    let name = first_name(identities);
    FIRST_NAME.with(|f| *f.borrow_mut() = name);
}

pub fn greeting() -> String {
    let part = match Local::now().hour() { 5..=11 => "Good morning", 12..=17 => "Good afternoon", _ => "Good evening" };
    let name = FIRST_NAME.with(|f| f.borrow().clone());
    if name.is_empty() { format!("{part}.") } else { format!("{part}, {name}.") }
}

/// The line under the list title: the greeting and the unread count.
pub fn list_sub(unread: i32) -> String {
    match unread {
        0 => format!("{} Nothing unread here.", greeting()),
        1 => format!("{} 1 unread message.", greeting()),
        n => format!("{} {n} unread messages.", greeting()),
    }
}

/// Days mail is kept in Trash / Junk, as set by whoever runs the mail server (prefs.json
/// `retentionTrashDays` / `retentionJunkDays`; Bulwark takes them from the admin's policy.json
/// `organisation.retention`, since a normal user can't read the server's own value).
/// 0 or absent: nothing to say.
pub fn retention_days(role: &str, trash: i64, junk: i64) -> i64 {
    match role { "trash" => trash, "junk" => junk, _ => 0 }.clamp(0, 3650)
}

/// Bulwark retention_notice.line: the quiet line in the header of Trash and Junk.
pub fn retention_line(days: i64) -> String {
    if days <= 0 { return String::new(); }
    format!("Messages here are deleted {days} {} after they were moved here.", if days == 1 { "day" } else { "days" })
}

/// The retention line for the mailbox with `role`, from the saved settings.
pub fn retention_for(role: &str) -> String {
    let s = crate::settings::Settings::load();
    retention_line(retention_days(role, s.int("retentionTrashDays", 0), s.int("retentionJunkDays", 0)))
}

fn gb(n: u64) -> String {
    let g = n as f64 / 1e9;
    if g >= 10.0 { format!("{g:.0} GB") } else if g >= 0.1 { format!("{g:.1} GB") } else { format!("{} MB", (n as f64 / 1e6).round()) }
}

/// The storage meter: its text and the used fraction (-1 when there is no limit to show).
pub fn quota_meter(quota: Option<(u64, u64)>) -> (String, f32) {
    match quota {
        Some((used, limit)) if limit > 0 => (format!("{} of {}", gb(used), gb(limit)), (used as f64 / limit as f64).clamp(0.0, 1.0) as f32),
        Some((used, _)) => (format!("{} used", gb(used)), -1.0),
        None => (String::new(), -1.0),
    }
}

/// Flagged mail: how many, and the first names of who sent the latest (at most two).
pub fn fetch_flagged(c: &Client) -> Option<(u64, String)> {
    c.call(json!([
        ["Email/query", {"accountId": c.account, "filter": {"hasKeyword": "$flagged"}, "sort": [{"property": "receivedAt", "isAscending": false}], "limit": 3, "calculateTotal": true}, "q"],
        ["Email/get", {"accountId": c.account, "#ids": {"resultOf": "q", "name": "Email/query", "path": "/ids"}, "properties": ["from"]}, "g"]
    ])).ok().map(|r| {
        let total = r[0][1]["total"].as_u64().unwrap_or(0);
        let mut who: Vec<String> = vec![];
        for m in r[1][1]["list"].as_array().cloned().unwrap_or_default() {
            let f = &m["from"][0];
            // a first name, or the address's local part when there is no display name
            let n = match f["name"].as_str().filter(|s| !s.trim().is_empty() && !s.contains('@')) {
                Some(name) => name.split_whitespace().next().unwrap_or("").to_string(),
                None => f["email"].as_str().unwrap_or("").split('@').next().unwrap_or("").to_string(),
            };
            if !n.is_empty() && !who.contains(&n) { who.push(n); }
        }
        (total, who.into_iter().take(2).collect::<Vec<_>>().join(", "))
    })
}

fn short_date(v: &Value) -> String {
    crate::mail::parse_time(v).map(|t| {
        let days = (Local::now().date_naive() - t.date_naive()).num_days();
        match days { 0 => t.format("%H:%M").to_string(), 1..=6 => t.format("%a").to_string(), _ => t.format("%-d %b").to_string() }
    }).unwrap_or_default()
}

/// The latest messages (id, subject, receivedAt, attachments) matching `filter`.
fn fetch_recent(c: &Client, filter: Value) -> Vec<Value> {
    c.call(json!([
        ["Email/query", {"accountId": c.account, "filter": filter, "sort": [{"property": "receivedAt", "isAscending": false}], "limit": 12}, "q"],
        ["Email/get", {"accountId": c.account, "#ids": {"resultOf": "q", "name": "Email/query", "path": "/ids"}, "properties": ["id", "subject", "receivedAt", "attachments"]}, "g"]
    ])).ok().map(|r| r[1][1]["list"].as_array().cloned().unwrap_or_default()).unwrap_or_default()
}

/// Recent-mail rows (at most `max_rows`, skipping message `skip`) and up to four distinct files
/// (inline images left out) from `recent`.
pub fn panel_rows(recent: &[Value], skip: &str, max_rows: usize) -> (Vec<PRow>, Vec<PRow>) {
    let mut rows = vec![];
    let mut files: Vec<PRow> = vec![];
    for m in recent {
        let id = m["id"].as_str().unwrap_or("");
        let date = short_date(&m["receivedAt"]);
        for a in m["attachments"].as_array().cloned().unwrap_or_default() {
            let Some(name) = a["name"].as_str().filter(|n| !n.is_empty()) else { continue };
            if crate::mail::is_inline_image(&a) || files.iter().any(|f| f.label == name) { continue; }
            if files.len() < 4 { files.push(prow(name, &date, id)); }
        }
        if (!skip.is_empty() && id == skip) || rows.len() >= max_rows { continue; }
        let subject = m["subject"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or("(no subject)");
        rows.push(prow(subject, &date, id));
    }
    (rows, files)
}

/// What the sender panel shows for one sender.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SenderPanel {
    pub recent: Vec<PRow>,
    pub files: Vec<PRow>,
    /// "Organisation · Title".
    pub org: String,
    pub phone: String,
}

/// The sender panel for `email` (the open message is `current`): the contact card if there is
/// one, the latest other messages from them and files they sent.
pub fn fetch_sender(c: &Client, email: &str, current: &str) -> SenderPanel {
    let recent = fetch_recent(c, json!({"from": email}));
    let card = if c.has("urn:ietf:params:jmap:contacts") {
        let acc = c.account_for("urn:ietf:params:jmap:contacts");
        c.call(json!([
            ["ContactCard/query", {"accountId": acc, "filter": {"email": email}, "limit": 1}, "q"],
            ["ContactCard/get", {"accountId": acc, "#ids": {"resultOf": "q", "name": "ContactCard/query", "path": "/ids"}}, "g"]
        ])).ok().and_then(|r| r[1][1]["list"].as_array().and_then(|l| l.first().cloned()))
    } else { None };
    let real = crate::unified::real_id(current).to_string();
    let (recent, files) = panel_rows(&recent, &real, 3);
    let mut p = SenderPanel { recent, files, ..Default::default() };
    if let Some(card) = card {
        let org = crate::contacts::first(&card, "organizations", "name").unwrap_or_default();
        let title = crate::contacts::first(&card, "titles", "name").unwrap_or_default();
        p.org = [org, title].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        p.phone = crate::contacts::first(&card, "phones", "number").unwrap_or_default();
    }
    p
}

/// The contact detail tiles (design/mockups BNContacts): recent mail from the contact (drafts
/// left out) and files they sent. `email` is the contact's first address.
pub fn fetch_contact(c: &Client, email: &str) -> (Vec<PRow>, Vec<PRow>) {
    if email.is_empty() { return (vec![], vec![]); }
    let recent = fetch_recent(c, json!({"operator": "AND", "conditions": [{"from": email}, {"notKeyword": "$draft"}]}));
    panel_rows(&recent, "", 4)
}

#[cfg(test)]
mod retention_tests {
    use super::*;

    #[test]
    fn the_retention_line_is_for_trash_and_junk_only() {
        assert_eq!(retention_days("trash", 30, 7), 30);
        assert_eq!(retention_days("junk", 30, 7), 7);
        assert_eq!(retention_days("inbox", 30, 7), 0);
        assert_eq!(retention_days("", 30, 7), 0);
        assert_eq!(retention_days("trash", -5, 7), 0);
        assert_eq!(retention_days("trash", 99999, 7), 3650);
        assert_eq!(retention_line(0), "");
        assert_eq!(retention_line(1), "Messages here are deleted 1 day after they were moved here.");
        assert_eq!(retention_line(30), "Messages here are deleted 30 days after they were moved here.");
    }
}
