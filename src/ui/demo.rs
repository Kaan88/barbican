//! A demo data source, so the window can be seen with no server: `BARBICAN_DEMO=1`, and only
//! together with the automation channel's throwaway profile (`BARBICAN_AUTOMATION=1`, never the
//! user's own profile). It makes up accounts, a nested folder tree with unread counts and a few
//! thousand messages over many dates, all generated (example.com / example.org / example.net),
//! and hands them over in the shapes the server path uses: Mailbox/get objects for
//! `mail::install_mailboxes` (then `mail::folder_rows`, as after a real folder load) and
//! Email/get objects in a `jmap::ListPage` for `mail::list_landed_local`.
//!
//! Every message is a pure function of (account, folder, index), so a page is made when it is
//! asked for and nothing is stored; the folder counts are counted from the same function.
use crate::jmap::ListPage;
use serde_json::{json, Value};
use std::collections::HashMap;

/// Whether the demo source may run: asked for, in an automation run, on a profile that is not
/// the user's own.
pub fn allowed(asked: bool, automation: bool, profile: &str) -> bool {
    asked && automation && !crate::profile::is_default(profile)
}

/// This process runs on the demo source.
pub fn enabled() -> bool {
    let asked = std::env::var("BARBICAN_DEMO").is_ok_and(|v| v == "1");
    allowed(asked, crate::automation::enabled(), crate::profile::current())
}

/// A made-up account.
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub name: String,
    pub email: String,
    /// The JMAP account id its folders are under.
    pub id: String,
    /// The pin and state scope (`Client::state_key` on the server path).
    pub scope: String,
}

const ACCOUNTS: [(&str, &str); 3] = [
    ("Robin Ashgrove", "robin@example.com"),
    ("Robin (work)", "r.ashgrove@example.org"),
    ("Support desk", "support@example.org"),
];

pub fn accounts() -> Vec<Account> {
    ACCOUNTS.iter().enumerate().map(|(i, (name, email))| Account {
        name: name.to_string(),
        email: email.to_string(),
        id: format!("demo{i}"),
        scope: format!("https://demo.example.invalid\n{email}\ndemo{i}"),
    }).collect()
}

/// One folder of the made-up tree: (key, name, parent key, role, messages).
type Spec = (&'static str, &'static str, &'static str, &'static str, usize);

const TREE: [Spec; 20] = [
    ("inbox", "Inbox", "", "inbox", 1800),
    ("team", "Team", "inbox", "", 140),
    ("drafts", "Drafts", "", "drafts", 6),
    ("sent", "Sent", "", "sent", 420),
    ("archive", "Archive", "", "archive", 1200),
    ("junk", "Junk", "", "junk", 35),
    ("trash", "Trash", "", "trash", 60),
    ("projects", "Projects", "", "", 90),
    ("q3", "Q3 report", "projects", "", 48),
    ("offsite", "Offsite", "projects", "", 22),
    ("venue", "Venue", "offsite", "", 9),
    ("receipts", "Receipts", "", "", 130),
    ("travel", "Travel", "", "", 44),
    ("clients", "Clients", "", "", 12),
    ("acme", "Acme", "clients", "", 75),
    ("globex", "Globex", "clients", "", 60),
    ("invoices", "Invoices", "globex", "", 33),
    ("newsletters", "Newsletters", "", "", 300),
    ("books", "Book club", "", "", 18),
    ("archive2025", "2025", "archive", "", 210),
];

/// The second and third accounts get smaller trees: the first few folders, fewer messages.
fn tree_of(account: usize) -> Vec<Spec> {
    match account {
        0 => TREE.to_vec(),
        _ => TREE.iter().filter(|s| s.3 != "" || ["projects", "receipts", "q3"].contains(&s.0))
            .map(|&(k, n, p, r, c)| (k, n, p, r, c / (account * 3))).collect(),
    }
}

fn mailbox_id(account: usize, key: &str) -> String { format!("a{account}-{key}") }

/// The account's folders as Mailbox/get returns them (with the counts of the generated mail).
pub fn mailboxes(account: usize) -> Vec<Value> {
    tree_of(account).iter().enumerate().map(|(i, &(key, name, parent, role, n))| {
        let id = mailbox_id(account, key);
        let unread = (0..n).filter(|&k| !seen(account, &id, k, role)).count();
        json!({
            "id": id,
            "name": name,
            "parentId": if parent.is_empty() { Value::Null } else { json!(mailbox_id(account, parent)) },
            "role": if role.is_empty() { Value::Null } else { json!(role) },
            "sortOrder": i,
            "totalEmails": n,
            "unreadEmails": unread,
            "totalThreads": n,
            "unreadThreads": unread,
            "isSubscribed": true,
            "myRights": {"mayReadItems": true, "mayAddItems": true, "mayRemoveItems": true, "maySetSeen": true,
                "maySetKeywords": true, "mayCreateChild": true, "mayRename": true, "mayDelete": role.is_empty(), "maySubmit": true},
        })
    }).collect()
}

/// How many messages a folder holds.
pub fn total(account: usize, mailbox: &str) -> usize {
    tree_of(account).iter().find(|s| mailbox_id(account, s.0) == mailbox).map(|s| s.4).unwrap_or(0)
}

fn role_of(account: usize, mailbox: &str) -> &'static str {
    tree_of(account).iter().find(|s| mailbox_id(account, s.0) == mailbox).map(|s| s.3).unwrap_or("")
}

/// splitmix64: a well-mixed number from a seed.
fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn seed(account: usize, mailbox: &str, k: usize, salt: u64) -> u64 {
    let h = mailbox.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    mix(h ^ mix(account as u64 + 1) ^ mix(k as u64 ^ (salt << 40)))
}

fn pick<'a>(list: &[&'a str], n: u64) -> &'a str { list[(n % list.len() as u64) as usize] }

/// Whether message `k` is read: some of the newest are unread, older mail in the Inbox is
/// nearly all read and elsewhere all read; what the user wrote (Sent, Drafts) is always read.
fn seen(account: usize, mailbox: &str, k: usize, role: &str) -> bool {
    if matches!(role, "sent" | "drafts" | "trash") { return true; }
    let r = seed(account, mailbox, k, 1) % 100;
    let inbox = role == "inbox";
    match k {
        0..=11 => r < 40,
        12..=59 => r < if inbox { 85 } else { 90 },
        _ if inbox => r < 99,
        _ => true,
    }
}

const PEOPLE: [&str; 16] = [
    "Ada Fernwood", "Delia Marsh", "Elio Brandt", "Hana Ito", "Gus Halloran", "Lena Sorrel", "Ivo Petrak", "Juno Ashby",
    "Kit Morrow", "Basil Quarry", "Mira Okafor", "Tomas Reyes", "Noor Haddad", "Pia Lindqvist", "Ravi Menon", "Sol Abernathy",
];
const SERVICES: [(&str, &str); 6] = [
    ("The Example Digest", "digest@news.example.net"), ("Example Billing", "billing@example.net"),
    ("Example Rail", "tickets@rail.example.net"), ("Example Parcels", "track@parcels.example.net"),
    ("Example Cloud", "noreply@cloud.example.net"), ("Example Bank", "alerts@bank.example.net"),
];
const SUBJECTS: [&str; 20] = [
    "Q3 planning: draft agenda for Thursday", "Re: Venue for the team offsite", "This week: twelve small tools worth a look",
    "Your invoice for November is ready", "Photos from Saturday", "Contract review: two questions", "Your tickets: Wed 2 Dec, 07:48",
    "Book club, December pick", "Re: Server move checklist", "Lunch on Wednesday?", "Slides for the workshop", "Your parcel is on its way",
    "Notes from the design review", "Re: Hiring plan for Q1", "Budget sheet, second pass", "Weekly status", "Re: Re: Room booking",
    "Your statement is available", "Welcome to the team", "Reminder: expenses due Friday",
];
const PREVIEWS: [&str; 10] = [
    "Here is the draft agenda. I moved the budget review to the start so we can finish by 11.",
    "The lake house has room for twelve and a kitchen. They hold the date until Friday.",
    "A calendar that fits in a terminal, a font viewer and a tiny image tool.",
    "Invoice INV-20481 for 14.00 EUR is attached. No action is needed.",
    "Uploaded the good ones. The one by the bridge came out better than I thought.",
    "Clause 4.2 still says thirty days. Was that on purpose, or did the edit get lost?",
    "Coach 5, seat 41. Show this code at the gate. Changes are free until 06:00.",
    "Three votes for the lighthouse one. If nobody objects by Sunday that's it.",
    "Done with steps 1 to 6. DNS is the last one, I'll do it tonight after ten.",
    "There's a new place by the station. They do soup and bread and not much else.",
];

/// How far apart a folder's messages are, on average, in seconds: its mail spans about two
/// years, so the dates fall in today, yesterday, this week, earlier months and last year.
fn gap_secs(n: usize) -> i64 { (2 * 365 * 24 * 3600 / n.max(1) as i64).clamp(600, 30 * 24 * 3600) }

/// Message `k` (0 is the newest) of a folder, as Email/get returns it, received relative to
/// `now` (seconds since the epoch).
pub fn message(account: usize, mailbox: &str, k: usize, now: i64) -> Value {
    let role = role_of(account, mailbox);
    let n = total(account, mailbox);
    let gap = gap_secs(n);
    // newest first: message k is at least k gaps old, never older than the next one
    let age = k as i64 * gap + (seed(account, mailbox, k, 2) % (gap as u64 * 9 / 10).max(1)) as i64 + 120;
    let at = chrono::DateTime::from_timestamp(now - age, 0).unwrap_or_default();
    let me = ACCOUNTS[account.min(ACCOUNTS.len() - 1)];
    let r = seed(account, mailbox, k, 3);
    let (from_name, from_email) = if role == "sent" || role == "drafts" {
        (me.0.to_string(), me.1.to_string())
    } else if r % 4 == 0 {
        let (n, e) = SERVICES[(r / 4 % SERVICES.len() as u64) as usize];
        (n.to_string(), e.to_string())
    } else {
        let name = pick(&PEOPLE, r / 4);
        let first = name.split(' ').next().unwrap_or(name).to_lowercase();
        let domain = ["example.com", "example.org", "example.net"][(r % 3) as usize];
        (name.to_string(), format!("{first}@{domain}"))
    };
    let to = if role == "sent" || role == "drafts" {
        let name = pick(&PEOPLE, r / 7);
        json!([{"name": name, "email": format!("{}@example.com", name.split(' ').next().unwrap_or("x").to_lowercase())}])
    } else {
        json!([{"name": me.0, "email": me.1}])
    };
    let id = format!("{mailbox}-m{k}");
    let mut keywords = serde_json::Map::new();
    if seen(account, mailbox, k, role) { keywords.insert("$seen".into(), json!(true)); }
    if r % 17 == 0 { keywords.insert("$flagged".into(), json!(true)); }
    if r % 11 == 0 && role != "sent" { keywords.insert("$answered".into(), json!(true)); }
    if role == "drafts" { keywords.insert("$draft".into(), json!(true)); }
    let attach = r % 5 == 0;
    let subject = pick(&SUBJECTS, r / 13);
    json!({
        "id": id,
        // two or three messages to a conversation now and then
        "threadId": format!("{mailbox}-t{}", if r % 3 == 0 { k / 2 } else { k + 100_000 }),
        "mailboxIds": {mailbox: true},
        "keywords": keywords,
        "from": [{"name": from_name, "email": from_email}],
        "to": to,
        "subject": if role == "drafts" && k == 0 { String::new() } else { subject.to_string() },
        "preview": pick(&PREVIEWS, r / 29),
        "receivedAt": at.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        "sentAt": at.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        "size": 2_000 + r % 180_000,
        "hasAttachment": attach,
        "attachments": if attach { json!([{"name": "Budget-2026.xlsx", "type": "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "size": 64_000, "disposition": "attachment"}]) } else { json!([]) },
    })
}

/// A page of a folder's list, newest first, as the server path's first page arrives
/// (`mail::fetch_list`): `n` messages from `pos`, the folder's total, and each conversation's
/// size among them.
pub fn page(account: usize, mailbox: &str, pos: usize, n: usize, now: i64) -> ListPage {
    let total = total(account, mailbox);
    let emails: Vec<Value> = (pos..(pos + n).min(total)).map(|k| message(account, mailbox, k, now)).collect();
    let mut threads: HashMap<String, usize> = HashMap::new();
    for m in &emails {
        *threads.entry(m["threadId"].as_str().unwrap_or("").to_string()).or_default() += 1;
    }
    ListPage { emails, total, threads, query_state: None, email_state: None, thread_state: None, can_calculate_changes: false }
}

/// The account's Inbox id.
pub fn inbox(account: usize) -> String { mailbox_id(account, "inbox") }

/// Unread mail in the account's Inbox (the account switcher's count).
pub fn inbox_unread(account: usize) -> i64 {
    mailboxes(account).iter().find(|m| m["role"] == "inbox").and_then(|m| m["unreadEmails"].as_i64()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_000_000;

    #[test]
    fn only_an_automation_run_on_a_throwaway_profile_may_use_it() {
        assert!(allowed(true, true, "auto-8792"));
        assert!(!allowed(true, false, "auto-8792"), "not without the automation channel");
        assert!(!allowed(true, true, "default"), "never the user's own profile");
        assert!(!allowed(false, true, "auto-8792"));
    }

    #[test]
    fn the_tree_is_nested_and_its_counts_add_up() {
        let boxes = mailboxes(0);
        let ids: Vec<&str> = boxes.iter().filter_map(|m| m["id"].as_str()).collect();
        // every parent exists, and some folders are three deep
        for m in &boxes {
            if let Some(p) = m["parentId"].as_str() { assert!(ids.contains(&p), "{p}"); }
        }
        let depth = |id: &str| { let mut d = 0; let mut cur = id.to_string();
            while let Some(p) = boxes.iter().find(|m| m["id"] == cur.as_str()).and_then(|m| m["parentId"].as_str()) { d += 1; cur = p.into(); } d };
        assert_eq!(depth("a0-venue"), 2);
        assert_eq!(depth("a0-invoices"), 2);
        let total: i64 = boxes.iter().map(|m| m["totalEmails"].as_i64().unwrap()).sum();
        assert!(total > 3000, "a few thousand messages: {total}");
        for m in &boxes {
            let id = m["id"].as_str().unwrap();
            let n = m["totalEmails"].as_u64().unwrap() as usize;
            let unread = (0..n).filter(|&k| message(0, id, k, NOW)["keywords"]["$seen"] != true).count();
            assert_eq!(m["unreadEmails"].as_u64().unwrap() as usize, unread, "{id}");
        }
        assert!(inbox_unread(0) > 0);
        assert_eq!(mailboxes(0).iter().filter(|m| m["role"] == "inbox").count(), 1);
        // the other accounts have smaller trees of their own
        assert!(mailboxes(1).len() < boxes.len());
        assert!(mailboxes(1).iter().all(|m| m["id"].as_str().unwrap().starts_with("a1-")));
    }

    #[test]
    fn messages_are_newest_first_over_many_dates() {
        let inbox = inbox(0);
        let p = page(0, &inbox, 0, 1800, NOW);
        assert_eq!(p.emails.len(), 1800);
        assert_eq!(p.total, 1800);
        let times: Vec<i64> = p.emails.iter().map(|m| chrono::DateTime::parse_from_rfc3339(m["receivedAt"].as_str().unwrap()).unwrap().timestamp()).collect();
        assert!(times.windows(2).all(|w| w[0] > w[1]), "newest first, no two at one second");
        let days: std::collections::HashSet<i64> = times.iter().map(|t| (NOW - t) / 86_400).collect();
        assert!(days.contains(&0) && days.len() > 300, "today and many other days: {}", days.len());
        assert!((NOW - times.last().unwrap()) / 86_400 > 365, "the oldest is over a year old");
        // the same message every time it is asked for
        assert_eq!(message(0, &inbox, 7, NOW), p.emails[7]);
        assert_eq!(page(0, &inbox, 50, 50, NOW).emails[0], p.emails[50]);
        // a page past the end is short
        assert_eq!(page(0, &inbox, 1790, 50, NOW).emails.len(), 10);
    }

    #[test]
    fn messages_have_what_the_list_reads() {
        let m = message(0, &inbox(0), 3, NOW);
        for k in ["id", "threadId", "subject", "preview", "receivedAt"] { assert!(m[k].is_string(), "{k}"); }
        assert!(m["from"][0]["email"].as_str().unwrap().contains("example."));
        assert!(m["keywords"].is_object() && m["hasAttachment"].is_boolean());
        let sent = message(0, "a0-sent", 0, NOW);
        assert_eq!(sent["from"][0]["email"], "robin@example.com");
        assert_eq!(sent["keywords"]["$seen"], true);
        // everything is made up
        for k in 0..400 {
            let m = message(0, &inbox(0), k, NOW);
            let e = m["from"][0]["email"].as_str().unwrap();
            assert!(e.ends_with("example.com") || e.ends_with("example.org") || e.ends_with("example.net"), "{e}");
        }
    }
}
