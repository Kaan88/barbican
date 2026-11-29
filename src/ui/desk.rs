//! What of the desktop is not drawn in the window (U5): the tray icon, the taskbar button's
//! overlay badge, and what a notification asks for. The decisions are plain functions with
//! tests; [`Desk`] holds the state; `window::system` runs them.
//!
//! In automation mode ([`Desk::inert`]) nothing of this reaches the owner's desktop: no tray
//! icon, no overlay, no toast (`notify::show` records them), only the log the probe reads.
use crate::reminders::{self, Due};
use crate::{desktop, icon, notify};
use mdshared_text::image::Image;
use mdshared_ui::menu::Item;
use mdshared_ui::tray::{Event, Identity, Tray};
use std::time::{Duration, Instant};

pub const OPEN: u32 = 1;
pub const NEW: u32 = 2;
pub const CHECK: u32 = 3;
pub const QUIT: u32 = 4;

/// How long the start waits for the shell to take the tray icon (a hung Explorer).
const TRAY_WAIT: Duration = Duration::from_secs(3);
const LOG_MAX: usize = 100;

/// The tray icon's menu (the old tray's).
pub fn menu() -> Vec<Item<u32>> {
    vec![Item::new(OPEN, "Open Barbican"), Item::new(NEW, "New message"), Item::new(CHECK, "Check mail"), Item::new(QUIT, "Quit").sep()]
}

/// The badge's number: the unread Inbox mail of the account shown and, with
/// unreadBadgeAllAccounts, of the other signed-in accounts.
pub fn badge_count(own: i64, others: i64, all_accounts: bool) -> i64 {
    own.max(0).saturating_add(if all_accounts { others.max(0) } else { 0 })
}

/// Closing the window keeps Barbican running: only with the setting, and only with a tray icon
/// to come back from.
pub fn hides_on_close(setting: bool, tray: bool) -> bool { setting && tray }

/// What a notification's click or button asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum ToastDo {
    /// A calendar reminder (its `Due::key`): opened, or put off by minutes.
    Reminder { key: String, snooze: Option<i64> },
    /// The window comes up on the message (an empty id: on that login's Inbox).
    Open(notify::MailRef),
    /// A button on one message: "archive", "mark-read" or "delete". The window stays as it is.
    Mail { r: notify::MailRef, action: &'static str },
    /// Nothing known: the window comes up.
    Show,
}

pub fn toast_do(a: &notify::Activation) -> ToastDo {
    if let Some(key) = a.context.strip_prefix("event:") {
        let snooze = a.action.strip_prefix("snooze-").and_then(|m| m.parse().ok()).filter(|m| (1..=24 * 60).contains(m));
        return ToastDo::Reminder { key: key.to_string(), snooze };
    }
    if let Some(r) = notify::parse_inbox_context(&a.context) { return ToastDo::Open(r); }
    let Some(r) = notify::parse_mail_context(&a.context) else { return ToastDo::Show };
    match ["archive", "mark-read", "delete"].into_iter().find(|x| *x == a.action) {
        Some(action) => ToastDo::Mail { r, action },
        None => ToastDo::Open(r),
    }
}

/// The list action behind a toast's button: "mark-read" marks read (never back to unread).
pub fn list_action(button: &str) -> &str { if matches!(button, "mark-read" | "read") { "read!" } else { button } }

/// A due reminder's notification; None under Do not disturb. Its context is "event:<key>".
pub fn reminder_note(d: &Due, dnd: bool, sound: bool, tone: notify::Tone, now_ms: i64) -> Option<notify::Note> {
    if dnd { return None; }
    let when = reminders::when_label(d, now_ms);
    let body = if d.calendar.is_empty() { when } else { format!("{when} \u{b7} {}", d.calendar) };
    let mut n = notify::reminder_note(&d.key, d.fire_ms, &d.title, &body, sound);
    n.tone = tone;
    Some(n)
}

/// One notification for the reminders that came due while Barbican was closed.
pub fn missed_note(missed: &[Due], dnd: bool) -> Option<notify::Note> {
    if dnd || missed.is_empty() { return None; }
    Some(notify::Note {
        id: "reminder:missed".into(),
        group: "reminders".into(),
        title: missed_title(missed.len()),
        body: missed.iter().take(2).map(|d| reminders::missed_row(d).0).collect::<Vec<_>>().join("\n"),
        context: String::new(),
        actions: vec![],
        sound: false,
        tone: notify::Tone::default(),
    })
}

pub fn missed_title(n: usize) -> String {
    if n == 1 { "1 missed reminder".into() } else { format!("{n} missed reminders") }
}

fn image(unread: i64) -> Option<Image> {
    let n = u32::try_from(unread.max(0)).unwrap_or(u32::MAX);
    Image::new(32, 32, icon::render(&icon::app_svg(n), 32)?)
}

/// The tray icon and badge, and what the window knows about being closed to the tray.
#[derive(Default)]
pub struct Desk {
    /// Automation: nothing reaches the desktop.
    pub inert: bool,
    tray: Option<Tray>,
    /// The number the badge shows now (None: not drawn yet, or to be drawn again).
    pub count: Option<i64>,
    pub tooltip: String,
    /// The window was closed to the tray.
    pub hidden: bool,
    /// Close to tray as the automation channel set it (else the setting).
    pub close_override: Option<bool>,
    /// What happened, newest last (the automation probe).
    pub log: Vec<String>,
    /// A notification's message waiting for its folder's list.
    pub open_when_listed: Option<String>,
    /// When the reminders were last read from the server.
    pub fetched_at: Option<Instant>,
    /// The status line as the notices tick last saw it, and since when.
    pub status_seen: Option<(String, Instant)>,
    /// The server notice on the status line, and since when.
    pub notice: Option<(crate::notices::QItem, String, Instant)>,
}

impl Desk {
    pub fn new(inert: bool) -> Desk { Desk { inert, ..Default::default() } }

    pub fn note(&mut self, line: impl Into<String>) {
        self.log.push(line.into());
        let len = self.log.len();
        if len > LOG_MAX { self.log.drain(..len - LOG_MAX); }
    }

    /// Puts the icon in the tray. `wake` is called on a system thread when an event waits.
    /// A desktop without a tray only logs it: closing the window then quits.
    pub fn start(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        if self.inert { self.note("tray: inert (automation)"); return; }
        let Some(img) = image(0) else { return };
        match Tray::new_within(&Identity { name: "Barbican", id: "barbican" }, &img, wake, TRAY_WAIT) {
            Ok(mut t) => {
                if let Err(e) = t.set_menu(&menu()) { self.note(format!("tray menu: {e}")); }
                self.tray = Some(t);
                self.count = None;
            }
            Err(e) => { eprintln!("no tray icon: {e}"); self.note(format!("tray: {e}")); }
        }
    }

    /// Whether there is a tray icon to come back from (automation: as if there were).
    pub fn available(&self) -> bool { self.inert || self.tray.as_ref().is_some_and(|t| t.is_shown()) }

    pub fn events(&self) -> Vec<Event> { self.tray.as_ref().map(|t| t.events()).unwrap_or_default() }

    /// The unread count on the tray icon, its tooltip and the taskbar button `hwnd`.
    pub fn set_count(&mut self, n: i64, hwnd: Option<isize>) {
        if self.count == Some(n) { return; }
        self.count = Some(n);
        self.tooltip = desktop::tooltip(n);
        self.note(format!("badge {n}"));
        if self.inert { return; }
        if let Some(t) = self.tray.as_mut() {
            if let Some(img) = image(n) { let _ = t.set_icon(&img); }
            let _ = t.set_tooltip(&self.tooltip);
        }
        #[cfg(windows)]
        if let Some(hwnd) = hwnd {
            let px = (n > 0).then(|| icon::render(&icon::overlay_svg(u32::try_from(n).unwrap_or(u32::MAX)), 32)).flatten();
            crate::platform::win::set_overlay(hwnd, px.as_deref().map(|p| (p, 32)), &self.tooltip);
        }
        #[cfg(not(windows))]
        let _ = hwnd;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::{Activation, MailRef};

    fn act(action: &str, context: &str) -> ToastDo { toast_do(&Activation { action: action.into(), context: context.into() }) }

    #[test]
    fn the_badge_counts_other_accounts_only_when_asked() {
        assert_eq!(badge_count(3, 5, true), 8);
        assert_eq!(badge_count(3, 5, false), 3);
        assert_eq!(badge_count(0, 0, true), 0);
        assert_eq!(badge_count(-1, 2, true), 2, "a count that went below zero is none");
        let mut d = Desk::new(true);
        d.set_count(8, None);
        d.set_count(8, None);
        assert_eq!((d.count, d.tooltip.as_str()), (Some(8), "Barbican: 8 unread messages"));
        assert_eq!(d.log, ["badge 8"], "an unchanged count is not drawn again");
    }

    #[test]
    fn toast_buttons_map_to_actions() {
        let one = notify::mail_context("e1", "inbox", "me@example.org");
        let r = MailRef { id: "e1".into(), mailbox: Some("inbox".into()), account: Some("me@example.org".into()) };
        for (button, list) in [("archive", "archive"), ("mark-read", "read!"), ("delete", "delete")] {
            assert_eq!(act(button, &one), ToastDo::Mail { r: r.clone(), action: button });
            assert_eq!(list_action(button), list);
        }
        assert_eq!(act("open", &one), ToastDo::Open(r.clone()));
        assert_eq!(act("something-new", &one), ToastDo::Open(r));
        // several messages: the Inbox, whatever was pressed
        let ToastDo::Open(inbox) = act("delete", &notify::inbox_context("me@example.org")) else { panic!() };
        assert_eq!(inbox.id, "");
        assert_eq!(act("open", "event:ev:a:123"), ToastDo::Reminder { key: "ev:a:123".into(), snooze: None });
        assert_eq!(act("snooze-10", "event:ev:a:123"), ToastDo::Reminder { key: "ev:a:123".into(), snooze: Some(10) });
        assert_eq!(act("snooze-x", "event:k"), ToastDo::Reminder { key: "k".into(), snooze: None });
        assert_eq!(act("delete", ""), ToastDo::Show);
        assert_eq!(act("delete", "mail:"), ToastDo::Show);
    }

    #[test]
    fn do_not_disturb_keeps_reminders_quiet() {
        let d = Due { key: "ev:a:1".into(), event: "ev".into(), alert: "a".into(), fire_ms: 1, start_ms: Some(60_000), title: "Team call".into(), calendar: "Work".into(), task: false };
        assert!(reminder_note(&d, true, true, notify::Tone::default(), 0).is_none());
        let n = reminder_note(&d, false, true, notify::Tone::Relax, 0).unwrap();
        assert_eq!((n.title.as_str(), n.body.as_str(), n.context.as_str()), ("Team call", "In 1 minute \u{b7} Work", "event:ev:a:1"));
        assert_eq!(n.tone, notify::Tone::Relax);
        assert!(missed_note(std::slice::from_ref(&d), true).is_none());
        assert_eq!(missed_note(&[d], false).unwrap().title, "1 missed reminder");
    }

    #[test]
    fn closing_hides_only_with_a_tray() {
        assert!(hides_on_close(true, true));
        assert!(!hides_on_close(true, false));
        assert!(!hides_on_close(false, true));
        assert_eq!(menu().iter().map(|i| i.id).collect::<Vec<_>>(), [OPEN, NEW, CHECK, QUIT]);
    }
}
