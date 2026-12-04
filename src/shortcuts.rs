//! Keyboard shortcuts in every app and the `?` help sheet.
//!
//! Bulwark: lib/keyboard-shortcuts/{mail,calendar,contacts,files}.ts (what the help lists),
//! hooks/use-keyboard-shortcuts.ts (mail keys, the `g` sequences), lib/calendar-shortcuts.ts,
//! components/contacts/contact-list.tsx and components/files/file-browser.tsx (their list keys),
//! components/command-palette/command-palette.tsx (`?` and Ctrl+K in every app),
//! components/keyboard-shortcuts-modal.tsx (the help sheet).
//!
//! `resolve` turns a key press into an [`Action`] without touching the UI (unit tested); the UI
//! runs the action. Keys this does not claim (`Action::Pass`) fall through to the UI's own handling.

use std::time::Duration;

// Key texts of the non-printing keys (private-use code points, as the window reports them)
pub const UP: &str = "\u{F700}";
pub const DOWN: &str = "\u{F701}";
pub const LEFT: &str = "\u{F702}";
pub const RIGHT: &str = "\u{F703}";
pub const HOME: &str = "\u{F729}";
pub const END: &str = "\u{F72B}";
pub const ESC: &str = "\u{1b}";
pub const DEL: &str = "\u{7f}";
pub const BACKSPACE: &str = "\u{8}";
pub const F2: &str = "\u{F705}";
pub const F5: &str = "\u{F708}";
pub const F9: &str = "\u{F70C}";
pub const F10: &str = "\u{F70D}";

fn is_enter(t: &str) -> bool { t == "\n" || t == "\r" }

/// How long a pending `g` waits for its second key (Bulwark GO_TO_SEQUENCE_MS).
pub const GO_TO_SEQUENCE: Duration = Duration::from_millis(1500);

/// Where the key was pressed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place { Mail, Calendar, Contacts, Files, Settings, Admin, Composer }

/// What the UI looks like right now, as far as the keys care.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ctx {
    /// A message is open (mdmail's selection).
    pub has_mail: bool,
    /// The calendar's event editor is open.
    pub editor_open: bool,
    /// Settings > Calendar > Tasks.
    pub tasks_enabled: bool,
    /// A contact is selected.
    pub has_contact: bool,
    /// A file row is highlighted.
    pub has_file: bool,
    /// Settings > Accessibility > Single-key shortcuts.
    pub single_keys: bool,
    /// A `g` was pressed less than GO_TO_SEQUENCE ago.
    pub g_pending: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Not ours: let the older handler have it.
    Pass,
    /// Ours, and nothing to do (e.g. the first half of a `g` sequence).
    Swallow,
    Palette,
    Help,
    /// Ctrl+1..4: the app at that place of the rail (Mail, Calendar, Contacts, Files).
    GoApp(usize),
    A11y,
    Refresh,
    Compose,
    FocusSearch,
    // mail
    SearchFilters,
    GoTo(&'static str),
    ArmGo,
    Open,
    ToggleSelect,
    Extend(i32),
    Mail(&'static str),
    Undo,
    // composer
    ShowCc,
    ShowBcc,
    // calendar
    Cal(&'static str),
    CalView(i32),
    NewEvent,
    EditEvent,
    SaveEvent,
    CloseEditor,
    // contacts and files lists
    Move(i32),
    First,
    Last,
    OpenItem,
    Delete,
    Clear,
    Menu,
    Rename,
    Copy,
    Cut,
    Paste,
    Up,
}

/// A printable key that only counts as a "single-key shortcut" (WCAG 2.1.4), which Settings >
/// Accessibility can turn off. Enter, Escape, Delete, the arrows and F-keys always work.
pub fn is_single_key(t: &str) -> bool {
    let mut it = t.chars();
    matches!((it.next(), it.next()), (Some(c), None) if c.is_ascii_graphic())
}

/// Ctrl+1..4's place on the rail for key text `l` ("1" is 0).
fn go_digit(l: &str) -> Option<usize> {
    l.chars().next().and_then(|c| c.to_digit(10)).filter(|n| (1..=4).contains(n) && l.len() == 1).map(|n| n as usize - 1)
}

/// Turn a key press into an action. `t` is the key text, already with shift applied.
pub fn resolve(place: Place, ctx: Ctx, t: &str, shift: bool, ctrl: bool, alt: bool) -> Action {
    use Action::*;
    let lower = t.to_lowercase();
    let l = lower.as_str();
    // ---- composer (Bulwark email-composer.tsx capture handler) ----
    if place == Place::Composer {
        if ctrl && shift && !alt && l == "c" { return ShowCc; }
        if ctrl && shift && !alt && l == "b" { return ShowBcc; }
        // the app keeps going around a draft: the palette and Ctrl+1..4 work from the composer too
        // (the plain-text composer has no link to insert, so Ctrl+K is free)
        if ctrl && !shift && !alt && l == "k" { return Palette; }
        if ctrl && !shift && !alt { if let Some(n) = go_digit(l) { return GoApp(n); } }
        // a new message beside the one being written (that one is parked, not lost)
        if ctrl && !alt && ((!shift && l == "n") || (shift && l == "m")) { return Compose; }
        return Pass;
    }
    // ---- every app ----
    if ctrl && !shift && !alt && l == "k" { return Palette; }
    if alt && shift && !ctrl && l == "a" { return A11y; }
    if !ctrl && !alt && (t == F5 || t == F9) { return Refresh; }
    if ctrl && shift && !alt && l == "m" { return Compose; }
    // Ctrl+N composes in Mail (Contacts' own Ctrl+N is a new contact)
    if ctrl && !shift && !alt && l == "n" && place == Place::Mail { return Compose; }
    if ctrl && !shift && !alt { if let Some(n) = go_digit(l) { return GoApp(n); } }
    let single = is_single_key(t) && !ctrl && !alt;
    if single && !ctx.single_keys { return Pass; }
    if single && t == "?" && !(place == Place::Calendar && ctx.editor_open) { return Help; }
    match place {
        Place::Mail => mail(ctx, t, l, shift, ctrl, alt),
        Place::Calendar => calendar(ctx, t, l, shift, ctrl, alt),
        Place::Contacts => contacts(ctx, t, l, shift, ctrl, alt),
        Place::Files => files(ctx, t, l, shift, ctrl, alt),
        _ => Pass,
    }
}

fn mail(ctx: Ctx, t: &str, l: &str, shift: bool, ctrl: bool, alt: bool) -> Action {
    use Action::*;
    if alt { return Pass; }
    if ctrl {
        return match (l, shift) {
            ("f", false) => FocusSearch,
            ("f", true) => SearchFilters,
            ("g", true) if ctx.has_mail => Mail("forward"),
            ("e", false) => FocusSearch,
            // Windows desktop key for Mark as read
            ("q", false) => if ctx.has_mail { Mail("read!") } else { Pass },
            ("u", false) => if ctx.has_mail { Mail("unread!") } else { Pass },
            ("r", false) => if ctx.has_mail { Mail("reply") } else { Pass },
            ("r", true) => if ctx.has_mail { Mail("reply-all") } else { Pass },
            ("z", false) => Undo,
            _ => Pass,
        };
    }
    // second half of a `g` sequence, before the single keys so s / t / a / d jump
    if ctx.g_pending {
        let target = match l { "i" => Some("inbox"), "s" => Some("starred"), "t" => Some("sent"), "d" => Some("drafts"), "a" => Some("all"), _ => None };
        if let Some(target) = target.filter(|_| !shift) { return GoTo(target); }
    }
    match t {
        _ if shift && (t == DOWN || t == "J") => Extend(1),
        _ if shift && (t == UP || t == "K") => Extend(-1),
        _ if is_enter(t) || t == "o" => Open,
        "g" => ArmGo,
        "x" => if ctx.has_mail { ToggleSelect } else { Pass },
        "c" => Compose,
        "j" => Move(1),
        "k" => Move(-1),
        // Bulwark's unadvertised alias of Shift+R
        "a" => if ctx.has_mail { Mail("reply-all") } else { Pass },
        _ => Pass,
    }
}

/// Single-key mail actions on an open message (the palette shows these as hints).
pub fn mail_key_action(t: &str) -> Option<&'static str> {
    Some(match t {
        "r" => "reply", "R" | "a" => "reply-all", "f" => "forward", "s" => "star", "e" => "archive",
        "#" | "\u{7f}" => "delete", "u" => "unread!", "I" => "read!", "!" => "spam",
        // the mockups' shortcut sheet: l tags, v moves (menus, not mail actions)
        "l" => "tag-menu", "v" => "move-menu",
        // Bulwark's z: undo the last action (as Ctrl+Z)
        "z" => "undo",
        _ => return None,
    })
}

fn calendar(ctx: Ctx, t: &str, l: &str, shift: bool, ctrl: bool, alt: bool) -> Action {
    use Action::*;
    if ctx.editor_open {
        // the event editor (event-modal.tsx): Mod+Enter saves, Esc closes
        if ctrl && is_enter(t) { return SaveEvent; }
        if t == ESC { return CloseEditor; }
        return Pass;
    }
    if ctrl && !shift && !alt && l == "r" { return Refresh; }
    if ctrl && !shift && !alt && l == "n" { return NewEvent; }
    if ctrl || alt { return Pass; }
    match t {
        _ if t == LEFT => Cal("prev"),
        _ if t == RIGHT => Cal("next"),
        // the page's own keys (calendar_page.rs Page::key): j / n next, k / p previous
        "j" | "n" => Cal("next"),
        "k" | "p" => Cal("prev"),
        "t" => Cal("today"),
        "d" => CalView(0),
        "w" => CalView(1),
        "m" => CalView(2),
        "a" => CalView(3),
        "l" if ctx.tasks_enabled => CalView(4),
        "c" => NewEvent,
        _ => { let _ = shift; Pass }
    }
}

fn contacts(ctx: Ctx, t: &str, l: &str, shift: bool, ctrl: bool, alt: bool) -> Action {
    use Action::*;
    let _ = l;
    if ctrl || alt { return Pass; }
    match t {
        _ if t == DOWN => Move(1),
        _ if t == UP => Move(-1),
        _ if t == HOME => First,
        _ if t == END => Last,
        _ if is_enter(t) => if ctx.has_contact { OpenItem } else { Pass },
        _ if t == DEL || t == BACKSPACE => if ctx.has_contact { Delete } else { Pass },
        _ if t == ESC => Clear,
        _ if t == F10 && shift => if ctx.has_contact { Menu } else { Pass },
        "/" => FocusSearch,
        _ => Pass,
    }
}

fn files(ctx: Ctx, t: &str, l: &str, shift: bool, ctrl: bool, alt: bool) -> Action {
    use Action::*;
    if alt && !ctrl && t == UP { return Up; }
    if alt { return Pass; }
    if ctrl && !shift {
        return match l {
            "c" => if ctx.has_file { Copy } else { Pass },
            "x" => if ctx.has_file { Cut } else { Pass },
            "v" => Paste,
            _ => Pass,
        };
    }
    if ctrl { return Pass; }
    match t {
        _ if t == DOWN => Move(1),
        _ if t == UP => Move(-1),
        _ if t == HOME => First,
        _ if t == END => Last,
        _ if is_enter(t) => if ctx.has_file { OpenItem } else { Pass },
        _ if t == F2 => if ctx.has_file { Rename } else { Pass },
        _ if t == DEL || t == BACKSPACE => if ctx.has_file { Delete } else { Pass },
        _ if t == ESC => Clear,
        _ if t == F10 && shift => if ctx.has_file { Menu } else { Pass },
        _ => Pass,
    }
}

// ---------------- the help sheet (keyboard-shortcuts-modal.tsx) ----------------

/// One help row: keys in Bulwark's notation ("Ctrl + R / r", alternatives split by " / ").
pub struct Entry(pub &'static str, pub &'static str);
pub struct Section(pub &'static str, pub &'static [Entry]);

/// The keys mdmail handles, per app, in Bulwark's sections and words. The Windows desktop
/// key comes first, then the page key (lib/keyboard-shortcuts shortcutKeyFor, host "windows").
/// Only keys the window really acts on are listed (`tests::every_help_key_is_a_real_binding`
/// holds the single keys and chords to `resolve`); rows mdmail has no feature for (schedule
/// send, agenda, task list, proofreading, next unread) are left out.
pub const MAIL_HELP: &[Section] = &[
    Section("Navigation", &[
        Entry("j / \u{2193}", "Next email"),
        Entry("k / \u{2191}", "Previous email"),
        Entry("Enter / o", "Open email"),
        Entry("Esc", "Close / Deselect"),
        Entry("g \u{2192} i", "Go to Inbox"),
        Entry("g \u{2192} s", "Go to Starred"),
        Entry("g \u{2192} t", "Go to Sent"),
        Entry("g \u{2192} d", "Go to Drafts"),
        Entry("g \u{2192} a", "Go to Archive"),
    ]),
    // the reader's own keys while it shows a conversation (`window/thread_web.rs`)
    Section("Conversation", &[
        Entry("n", "Next message"),
        Entry("p", "Previous message"),
        Entry("Enter / o", "Expand or collapse"),
        Entry(";", "Expand all"),
        Entry(":", "Collapse all"),
    ]),
    Section("Email Actions", &[
        Entry("Ctrl + R / r", "Reply"),
        Entry("Ctrl + Shift + R / Shift + R", "Reply all"),
        Entry("Ctrl + Shift + G / f", "Forward"),
        Entry("s", "Star / Unstar"),
        Entry("e", "Archive"),
        Entry("Del / #", "Delete"),
        Entry("Ctrl + U / u", "Mark as unread"),
        Entry("Ctrl + Q / Shift + I", "Mark as read"),
        Entry("!", "Report spam / Not spam"),
        Entry("v", "Move to"),
        Entry("l", "Tag"),
        Entry("Ctrl + Z / z", "Undo"),
    ]),
    Section("Global", &[
        Entry("Ctrl + N / Ctrl + Shift + M / c", "Compose new email"),
        Entry("Ctrl + F / Ctrl + E / /", "Focus search"),
        Entry("Ctrl + Shift + F", "Search filters"),
        Entry("F9 / F5", "Refresh emails"),
        Entry("Ctrl + 1 / Ctrl + 2 / Ctrl + 3 / Ctrl + 4", "Go to Mail, Calendar, Contacts or Files"),
        Entry("Ctrl + A", "Select all"),
        Entry("x / Space", "Select (check) email"),
        Entry("Shift + \u{2193} / Shift + \u{2191}", "Extend selection down / up"),
    ]),
    Section("Composer", &[
        Entry("Ctrl + Enter", "Send email"),
        Entry("Ctrl + F", "Find in the message"),
        Entry("Esc", "Close the composer"),
    ]),
];

/// The keys `ui::calendar_page::Page::key` handles (`calendar` below resolves the same single keys).
pub const CALENDAR_HELP: &[Section] = &[
    Section("Navigation", &[
        Entry("t", "Go to today"),
        Entry("j / n / \u{2192} / PageDown", "Next period"),
        Entry("k / p / \u{2190} / PageUp", "Previous period"),
        Entry("d / w / m / a", "Day, week, month or agenda view"),
        Entry("l", "Tasks view"),
        Entry("Esc", "Deselect"),
    ]),
    Section("Events", &[
        Entry("Ctrl + N / c", "New event"),
        Entry("Enter", "Edit the selected event"),
        Entry("Del", "Delete the selected event"),
        Entry("F5", "Refresh"),
    ]),
];

pub const CONTACTS_HELP: &[Section] = &[
    Section("List", &[
        Entry("\u{2193} / \u{2191}", "Next or previous contact"),
        Entry("Home / End", "First or last"),
        Entry("Enter", "Edit the contact"),
        Entry("Esc", "Clear the search"),
    ]),
    Section("Actions", &[
        Entry("Ctrl + N", "New contact"),
        Entry("Del", "Delete"),
        Entry("F5", "Refresh"),
    ]),
    Section("Global", &[
        Entry("Ctrl + F / /", "Search"),
    ]),
];

pub const FILES_HELP: &[Section] = &[
    Section("List", &[
        Entry("\u{2193} / \u{2191}", "Next or previous item"),
        Entry("\u{2190} / \u{2192}", "Previous or next item (grid)"),
        Entry("Home / End", "First or last"),
        Entry("Enter", "Open"),
        Entry("Alt + \u{2191} / Backspace", "Up a folder"),
    ]),
    Section("Actions", &[
        Entry("F2", "Rename"),
        Entry("Del", "Delete"),
        Entry("F5", "Refresh"),
    ]),
];

/// Keys every app shares (Bulwark GENERAL_SHORTCUTS), added to each app's "Global" section.
pub const GENERAL_HELP: &[Entry] = &[
    Entry("Ctrl + K", "Open the command palette"),
    Entry("?", "Show shortcuts"),
    Entry("Alt + Shift + A", "Open the accessibility options"),
];

pub const TABS: [&str; 4] = ["Mail", "Calendar", "Contacts", "Files"];

fn sections(tab: usize) -> &'static [Section] {
    match tab { 1 => CALENDAR_HELP, 2 => CONTACTS_HELP, 3 => FILES_HELP, _ => MAIL_HELP }
}

/// The keys of a row: alternatives ("j / ↓") split apart. A lone "/" is a key, not a separator.
pub fn alternatives(keys: &str) -> Vec<String> {
    if keys.trim() == "/" { return vec!["/".into()]; }
    let mut out: Vec<String> = vec![];
    for part in keys.split(" / ") {
        let p = part.trim();
        if p.is_empty() { continue; }
        out.push(p.to_string());
    }
    out
}

/// Flattened rows of one tab: a header row per section, then its entries; the general keys
/// go into the "Global" section (or one of their own), and single keys are marked so the sheet
/// can grey them out while single-key shortcuts are off.
pub fn help_rows(tab: usize, tasks_enabled: bool) -> Vec<(String, String, Vec<String>)> {
    let mut out = vec![];
    let secs = sections(tab);
    let mut had_global = false;
    for s in secs {
        out.push((s.0.to_string(), String::new(), vec![]));
        for e in s.1 {
            if tab == 1 && e.1 == "Tasks view" && !tasks_enabled { continue; }
            out.push((String::new(), e.1.to_string(), alternatives(e.0)));
        }
        if s.0 == "Global" {
            had_global = true;
            for e in GENERAL_HELP { out.push((String::new(), e.1.to_string(), alternatives(e.0))); }
        }
    }
    if !had_global {
        out.push(("Global".to_string(), String::new(), vec![]));
        for e in GENERAL_HELP { out.push((String::new(), e.1.to_string(), alternatives(e.0))); }
    }
    out
}

/// Index of `id` in a list of ids, moved by an action (Move / First / Last), clamped.
/// The keys of the sheet's row `label` on tab `tab` (its sections, then the keys every app
/// shares), as the sheet writes them. Tooltips read their keys here, so a tooltip and the sheet
/// cannot disagree.
pub fn sheet_keys(tab: usize, label: &str) -> Option<&'static str> {
    sections(tab).iter().flat_map(|s| s.1.iter()).chain(GENERAL_HELP.iter()).find(|e| e.1 == label).map(|e| e.0)
}

/// One alternative as a tooltip writes it: "Ctrl + R" as "Ctrl+R", a letter as on its keycap
/// ("e" as "E"; the sheet always spells out Shift, so the capital is never ambiguous), and a
/// `g` sequence as "G then I".
pub fn keycap(alt: &str) -> String {
    let cap = |k: &str| { let k = k.trim(); if k.chars().count() == 1 { k.to_uppercase() } else { k.to_string() } };
    if alt.contains('\u{2192}') { return alt.split('\u{2192}').map(cap).collect::<Vec<_>>().join(" then "); }
    if alt.trim() == "+" { return "+".into(); }
    alt.split(" + ").map(cap).collect::<Vec<_>>().join("+")
}

/// The key a tooltip names for the sheet's row `label` on tab `tab`: alternative `nth` when
/// given (Ctrl+1..4 share one row), else the first, which the sheet lists as the Windows desktop
/// key. A single key is skipped while single-key shortcuts are off (Settings > Accessibility),
/// as the palette leaves out their hints. None: the row is not on the sheet, or has no key left.
pub fn tip_key(tab: usize, label: &str, nth: Option<usize>, single_keys: bool) -> Option<String> {
    let alts = alternatives(sheet_keys(tab, label)?);
    let usable = |a: &&String| single_keys || !is_single_key(a);
    let pick = match nth { Some(i) => alts.get(i).filter(usable), None => alts.iter().find(usable) };
    pick.map(|a| keycap(a))
}

/// Index of `id` in a list of ids, moved by an action (Move / First / Last), clamped.
pub fn step(ids: &[String], cur: &str, action: &Action) -> Option<usize> {
    if ids.is_empty() { return None; }
    let last = ids.len() - 1;
    let at = ids.iter().position(|x| x == cur);
    Some(match action {
        Action::First => 0,
        Action::Last => last,
        Action::Move(d) => match at {
            None => if *d > 0 { 0 } else { last },
            Some(i) => (i as i64 + *d as i64).clamp(0, last as i64) as usize,
        },
        _ => return at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Ctx { Ctx { single_keys: true, has_mail: true, ..Default::default() } }

    #[test]
    fn mail_keys_never_flip_and_backspace_does_not_delete() {
        assert_eq!(resolve(Place::Mail, ctx(), BACKSPACE, false, false, false), Action::Pass);
        assert_eq!(mail_key_action("I"), Some("read!"));
        assert_eq!(mail_key_action("u"), Some("unread!"));
        // the shortcut sheet's l (tag) and v (move) open their menus
        assert_eq!((mail_key_action("l"), mail_key_action("v")), (Some("tag-menu"), Some("move-menu")));
        // every single-key hint the palette shows for mail resolves to that command
        for (k, a) in [("r", "reply"), ("a", "reply-all"), ("f", "forward"), ("e", "archive"), ("#", "delete"), ("s", "star"), ("!", "spam")] {
            let via_table = match resolve(Place::Mail, ctx(), k, false, false, false) { Action::Mail(x) => Some(x), _ => mail_key_action(k) };
            assert_eq!(via_table, Some(a), "{k}");
        }
    }

    #[test]
    fn palette_and_help_everywhere() {
        for p in [Place::Mail, Place::Calendar, Place::Contacts, Place::Files, Place::Settings] {
            assert_eq!(resolve(p, ctx(), "k", false, true, false), Action::Palette);
            assert_eq!(resolve(p, ctx(), "?", true, false, false), Action::Help);
            assert_eq!(resolve(p, ctx(), F5, false, false, false), Action::Refresh);
            assert_eq!(resolve(p, ctx(), "A", true, false, true), Action::A11y);
        }
        // the composer opens the palette too (it has no link to insert) and types "?"
        assert_eq!(resolve(Place::Composer, ctx(), "k", false, true, false), Action::Palette);
        assert_eq!(resolve(Place::Composer, ctx(), "?", true, false, false), Action::Pass);
    }

    #[test]
    fn single_keys_off_leaves_named_keys() {
        let c = Ctx { single_keys: false, ..ctx() };
        assert_eq!(resolve(Place::Mail, c, "?", true, false, false), Action::Pass);
        assert_eq!(resolve(Place::Mail, c, "x", false, false, false), Action::Pass);
        assert_eq!(resolve(Place::Mail, c, "\n", false, false, false), Action::Open);
        assert_eq!(resolve(Place::Mail, c, "k", false, true, false), Action::Palette);
        assert_eq!(resolve(Place::Calendar, c, LEFT, false, false, false), Action::Cal("prev"));
    }

    #[test]
    fn g_sequences() {
        assert_eq!(resolve(Place::Mail, ctx(), "g", false, false, false), Action::ArmGo);
        let armed = Ctx { g_pending: true, ..ctx() };
        assert_eq!(resolve(Place::Mail, armed, "i", false, false, false), Action::GoTo("inbox"));
        assert_eq!(resolve(Place::Mail, armed, "s", false, false, false), Action::GoTo("starred"));
        assert_eq!(resolve(Place::Mail, armed, "t", false, false, false), Action::GoTo("sent"));
        assert_eq!(resolve(Place::Mail, armed, "d", false, false, false), Action::GoTo("drafts"));
        assert_eq!(resolve(Place::Mail, armed, "a", false, false, false), Action::GoTo("all"));
        // without the `g`, s and a are star and reply-all again
        assert_eq!(resolve(Place::Mail, ctx(), "s", false, false, false), Action::Pass);
        assert_eq!(resolve(Place::Mail, ctx(), "a", false, false, false), Action::Mail("reply-all"));
        // Shift+G stays refresh (older handler)
        assert_eq!(resolve(Place::Mail, armed, "G", true, false, false), Action::Pass);
    }

    #[test]
    fn mail_keys() {
        assert_eq!(resolve(Place::Mail, ctx(), DOWN, true, false, false), Action::Extend(1));
        assert_eq!(resolve(Place::Mail, ctx(), "K", true, false, false), Action::Extend(-1));
        assert_eq!(resolve(Place::Mail, ctx(), DOWN, false, false, false), Action::Pass);
        assert_eq!(resolve(Place::Mail, ctx(), "o", false, false, false), Action::Open);
        assert_eq!(resolve(Place::Mail, ctx(), "x", false, false, false), Action::ToggleSelect);
        assert_eq!(resolve(Place::Mail, ctx(), "f", false, true, false), Action::FocusSearch);
        assert_eq!(resolve(Place::Mail, ctx(), "F", true, true, false), Action::SearchFilters);
        let none = Ctx { has_mail: false, ..ctx() };
        assert_eq!(resolve(Place::Mail, none, "f", false, true, false), Action::FocusSearch);
        assert_eq!(resolve(Place::Mail, none, "x", false, false, false), Action::Pass);
        assert_eq!(resolve(Place::Mail, ctx(), "q", false, true, false), Action::Mail("read!"));
        assert_eq!(resolve(Place::Mail, ctx(), "z", false, true, false), Action::Undo);
        assert_eq!(resolve(Place::Mail, ctx(), F9, false, false, false), Action::Refresh);
        assert_eq!(resolve(Place::Mail, ctx(), "M", true, true, false), Action::Compose);
    }

    #[test]
    fn composer_keys() {
        assert_eq!(resolve(Place::Composer, ctx(), "C", true, true, false), Action::ShowCc);
        assert_eq!(resolve(Place::Composer, ctx(), "B", true, true, false), Action::ShowBcc);
        assert_eq!(resolve(Place::Composer, ctx(), "b", false, true, false), Action::Pass);
        // Ctrl+1..4 leave the composer for another app (the draft stays); typed digits stay text
        assert_eq!(resolve(Place::Composer, ctx(), "2", false, true, false), Action::GoApp(1));
        assert_eq!(resolve(Place::Composer, ctx(), "4", false, true, false), Action::GoApp(3));
        assert_eq!(resolve(Place::Composer, ctx(), "2", false, false, false), Action::Pass);
        assert_eq!(resolve(Place::Composer, ctx(), "5", false, true, false), Action::Pass);
        assert_eq!(resolve(Place::Composer, ctx(), "n", false, true, false), Action::Compose);
        assert_eq!(resolve(Place::Composer, ctx(), "M", true, true, false), Action::Compose);
        assert_eq!(resolve(Place::Composer, ctx(), "n", false, false, false), Action::Pass);
    }

    #[test]
    fn tooltips_read_their_keys_from_the_sheet() {
        assert_eq!(tip_key(0, "Archive", None, true).as_deref(), Some("E"));
        assert_eq!(tip_key(0, "Reply", None, true).as_deref(), Some("Ctrl+R"));
        assert_eq!(tip_key(0, "Reply all", None, true).as_deref(), Some("Ctrl+Shift+R"));
        assert_eq!(tip_key(0, "Delete", None, true).as_deref(), Some("Del"));
        assert_eq!(tip_key(0, "Star / Unstar", None, true).as_deref(), Some("S"));
        // single keys off: the next alternative that is not one, or none
        assert_eq!(tip_key(0, "Archive", None, false), None);
        assert_eq!(tip_key(0, "Mark as unread", None, false).as_deref(), Some("Ctrl+U"));
        // one row, four keys: the rail's buttons pick theirs
        let row = "Go to Mail, Calendar, Contacts or Files";
        assert_eq!(tip_key(0, row, Some(2), true).as_deref(), Some("Ctrl+3"));
        // the keys every app shares are found from any tab
        assert_eq!(tip_key(3, "Open the command palette", None, true).as_deref(), Some("Ctrl+K"));
        assert_eq!(tip_key(1, "Go to today", None, true).as_deref(), Some("T"));
        assert_eq!(tip_key(0, "No such row", None, true), None);
        assert_eq!(keycap("g \u{2192} i"), "G then I");
        assert_eq!(keycap("Shift + \u{2193}"), "Shift+\u{2193}");
    }

    #[test]
    fn calendar_keys() {
        let c = ctx();
        assert_eq!(resolve(Place::Calendar, c, RIGHT, false, false, false), Action::Cal("next"));
        assert_eq!(resolve(Place::Calendar, c, "t", false, false, false), Action::Cal("today"));
        assert_eq!(resolve(Place::Calendar, c, "w", false, false, false), Action::CalView(1));
        assert_eq!(resolve(Place::Calendar, c, "n", false, false, false), Action::Cal("next"));
        assert_eq!(resolve(Place::Calendar, c, "p", false, false, false), Action::Cal("prev"));
        assert_eq!(resolve(Place::Calendar, c, "a", false, false, false), Action::CalView(3));
        assert_eq!(resolve(Place::Calendar, c, "c", false, false, false), Action::NewEvent);
        assert_eq!(resolve(Place::Calendar, Ctx { single_keys: false, ..c }, "n", false, true, false), Action::NewEvent);
        assert_eq!(resolve(Place::Calendar, c, "/", false, false, false), Action::Pass);
        assert_eq!(resolve(Place::Calendar, c, "r", false, true, false), Action::Refresh);
        let open = Ctx { editor_open: true, ..c };
        assert_eq!(resolve(Place::Calendar, open, "\n", false, true, false), Action::SaveEvent);
        assert_eq!(resolve(Place::Calendar, open, ESC, false, false, false), Action::CloseEditor);
        assert_eq!(resolve(Place::Calendar, open, "t", false, false, false), Action::Pass);
        assert_eq!(resolve(Place::Calendar, open, "?", true, false, false), Action::Pass);
    }

    #[test]
    fn tasks_shortcut_and_help_follow_the_setting() {
        for tasks_enabled in [false, true] {
            let c = Ctx { tasks_enabled, ..ctx() };
            assert_eq!(resolve(Place::Calendar, c, "l", false, false, false) == Action::CalView(4), tasks_enabled);
            assert_eq!(help_rows(1, tasks_enabled).iter().any(|row| row.1 == "Tasks view"), tasks_enabled);
        }
    }

    #[test]
    fn list_keys() {
        let c = Ctx { has_contact: true, has_file: true, ..ctx() };
        assert_eq!(resolve(Place::Contacts, c, DOWN, false, false, false), Action::Move(1));
        assert_eq!(resolve(Place::Contacts, c, HOME, false, false, false), Action::First);
        assert_eq!(resolve(Place::Contacts, c, DEL, false, false, false), Action::Delete);
        assert_eq!(resolve(Place::Contacts, c, F10, true, false, false), Action::Menu);
        assert_eq!(resolve(Place::Files, c, UP, false, false, true), Action::Up);
        assert_eq!(resolve(Place::Files, c, F2, false, false, false), Action::Rename);
        assert_eq!(resolve(Place::Files, c, "x", false, true, false), Action::Cut);
        assert_eq!(resolve(Place::Files, c, "v", false, true, false), Action::Paste);
        let none = Ctx { has_file: false, has_contact: false, ..ctx() };
        assert_eq!(resolve(Place::Files, none, DEL, false, false, false), Action::Pass);
        assert_eq!(resolve(Place::Contacts, none, "\n", false, false, false), Action::Pass);
    }

    #[test]
    fn stepping_through_a_list() {
        let ids: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(step(&ids, "", &Action::Move(1)), Some(0));
        assert_eq!(step(&ids, "", &Action::Move(-1)), Some(2));
        assert_eq!(step(&ids, "b", &Action::Move(1)), Some(2));
        assert_eq!(step(&ids, "c", &Action::Move(1)), Some(2));
        assert_eq!(step(&ids, "a", &Action::Move(-1)), Some(0));
        assert_eq!(step(&ids, "b", &Action::Last), Some(2));
        assert_eq!(step(&[], "b", &Action::Last), None);
    }

    #[test]
    fn help_rows_split_keys() {
        assert_eq!(alternatives("j / ↓"), vec!["j", "↓"]);
        assert_eq!(alternatives("/"), vec!["/"]);
        assert_eq!(alternatives("Ctrl + E / /"), vec!["Ctrl + E", "/"]);
        assert_eq!(alternatives("Ctrl + 1 / Ctrl + 2"), vec!["Ctrl + 1", "Ctrl + 2"]);
        let rows = help_rows(0, true);
        assert_eq!(rows[0].0, "Navigation");
        assert!(rows.iter().any(|r| r.1 == "Show shortcuts" && r.2 == vec!["?"]));
        // apps without a Global section get one with the general keys
        let files = help_rows(3, true);
        assert!(files.iter().any(|r| r.0 == "Global"));
        assert!(files.iter().any(|r| r.1 == "Open the command palette"));
        // general keys are listed once per tab
        assert_eq!(help_rows(1, true).iter().filter(|r| r.1 == "Show shortcuts").count(), 1);
    }

    /// A help row's key as `resolve` takes it: (text, shift, ctrl, alt).
    fn parse_key(alt: &str) -> Option<(String, bool, bool, bool)> {
        let (mut shift, mut ctrl, mut al) = (false, false, false);
        let mut key = String::new();
        for part in alt.split(" + ") {
            match part.trim() {
                "Ctrl" => ctrl = true,
                "Shift" => shift = true,
                "Alt" => al = true,
                k => key = k.to_string(),
            }
        }
        let text = match key.as_str() {
            "Enter" => "\n".to_string(), "Esc" => ESC.into(), "Del" => DEL.into(), "Backspace" => BACKSPACE.into(),
            "\u{2193}" => DOWN.into(), "\u{2191}" => UP.into(), "\u{2190}" => LEFT.into(), "\u{2192}" => RIGHT.into(),
            "Home" => HOME.into(), "End" => END.into(), "F2" => F2.into(), "F5" => F5.into(), "F9" => F9.into(),
            k if k.chars().count() == 1 => {
                let c = k.chars().next()?;
                // Shift + letter is the capital the key types
                if shift && c.is_ascii_lowercase() { shift = false; c.to_ascii_uppercase().to_string() } else { k.to_string() }
            }
            _ => return None,
        };
        Some((text, shift, ctrl, al))
    }

    /// The help sheet lists real bindings: every key it shows for Mail is one `resolve` or the mail
    /// keys answer, or one the window handles with the key itself (named below).
    #[test]
    fn every_help_key_is_a_real_binding() {
        // handled by the list, the reader or the composer with the key itself, not by `resolve`
        // (n, p, ; and : are the reader's own while it shows a conversation)
        let elsewhere = ["n", "p", ";", ":", "\u{2193}", "\u{2191}", "Esc", "Ctrl + A", "Shift + \u{2193}", "Shift + \u{2191}", "Ctrl + Enter", "Ctrl + F", "Del", "Enter", "Backspace", "\u{2190}", "\u{2192}", "Ctrl + N", "/", "F2", "PageDown", "PageUp", "Space"];
        let c = Ctx { single_keys: true, has_mail: true, tasks_enabled: true, ..Default::default() };
        for (tab, place) in [(0, Place::Mail), (1, Place::Calendar), (2, Place::Contacts), (3, Place::Files)] {
            for (head, _label, alts) in help_rows(tab, true) {
                if !head.is_empty() { continue; }
                for alt in alts {
                    if alt.contains('\u{2192}') && alt.starts_with("g ") {
                        // the go-to keys: `g`, then the letter
                        let letter = alt.rsplit(' ').next().unwrap_or("");
                        let armed = Ctx { g_pending: true, ..c };
                        assert!(matches!(resolve(place, armed, letter, false, false, false), Action::GoTo(_)), "{alt}");
                        continue;
                    }
                    if elsewhere.contains(&alt.as_str()) { continue; }
                    let Some((text, shift, ctrl, al)) = parse_key(&alt) else { panic!("{alt}: not a key") };
                    let got = resolve(place, c, &text, shift, ctrl, al);
                    let real = got != Action::Pass || mail_key_action(&text).is_some();
                    assert!(real, "{tab} {alt}: resolve says {got:?}");
                }
            }
        }
    }

    #[test]
    fn forward_has_a_chord_without_single_keys_or_altgr() {
        let c = Ctx { has_mail: true, single_keys: false, ..Default::default() };
        assert_eq!(resolve(Place::Mail, c, "G", true, true, false), Action::Mail("forward"));
        assert_eq!(resolve(Place::Mail, c, "G", true, true, true), Action::Pass);
        assert_eq!(resolve(Place::Mail, Ctx { has_mail: false, ..c }, "G", true, true, false), Action::Pass);
        assert_eq!(resolve(Place::Mail, c, "f", false, true, false), Action::FocusSearch);
        assert_eq!(resolve(Place::Mail, c, "F", true, true, false), Action::SearchFilters);
        assert_eq!(tip_key(0, "Forward", None, false).as_deref(), Some("Ctrl+Shift+G"));
    }

    #[test]
    fn ctrl_digits_and_n_go_where_they_say() {
        assert_eq!(resolve(Place::Mail, ctx(), "1", false, true, false), Action::GoApp(0));
        assert_eq!(resolve(Place::Files, ctx(), "4", false, true, false), Action::GoApp(3));
        assert_eq!(resolve(Place::Mail, ctx(), "5", false, true, false), Action::Pass);
        assert_eq!(resolve(Place::Mail, ctx(), "n", false, true, false), Action::Compose);
        // in Contacts Ctrl+N is the page's new contact
        assert_eq!(resolve(Place::Contacts, ctx(), "n", false, true, false), Action::Pass);
        assert_eq!(resolve(Place::Mail, ctx(), "R", true, true, false), Action::Mail("reply-all"));
        assert_eq!(resolve(Place::Mail, ctx(), "j", false, false, false), Action::Move(1));
    }

    #[test]
    fn single_key_detection() {
        assert!(is_single_key("x"));
        assert!(is_single_key("?"));
        assert!(!is_single_key("\n"));
        assert!(!is_single_key(DOWN));
        assert!(!is_single_key("Ctrl + K"));
    }
}
