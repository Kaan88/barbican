//! The settings view (U8): the page list at the left of the content area, the page's rows at the
//! right in the toolkit's settings form (`mdshared_ui::settings::Form`, one page, no backdrop).
//! The pages and their rows are `settings::Settings::rows`, as the old app had them
//! (`docs/mockups/settings-shell.html`); a change is applied and saved at once through
//! `Settings::set`, as Bulwark does.
//!
//! What waits: multi-line rows (trusted senders, the AI instructions) and most buttons say so
//! instead of acting; the page search; the AI and admin pages outside a live session (they read
//! and write the keystore, which the demo and the automation never touch).

use crate::settings::{self, Settings};
use crate::ui_types::{SettingRow, SettingTab};
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::controls::button;
use mdshared_ui::textarea::{Area, AreaColors, TabKey, TextArea};
use mdshared_ui::textfield::FieldInput;
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::settings::{Form, Outcome, Row, Style, Value as FormValue};
use mdshared_ui::theme::Palette;
use serde_json::{json, Value};

/// The page list's width and its rows' height.
pub const NAV_W: f32 = 200.0;
const NAV_ROW: f32 = 34.0;
/// A group label's block (kit `.pane-label`: padding 12 above and 4 below an 11 px line of 14).
const NAV_HEAD: f32 = 30.0;
/// The page's title row, its side margin and the rows' column width at most.
const TITLE_H: f32 = 64.0;
const PAGE_PAD: f32 = 32.0;
/// (The toolkit's single-page form is 600 px wide at most: the mockups' 820 is a toolkit ask.)
const COLUMN_W: f32 = 600.0;
/// The page title's size (tokens.css --text-display).
const TITLE_PX: f32 = 28.0;

/// What a change or a press asks of the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    None,
    Redraw,
    /// Back to the mail (Close, Escape).
    Close,
    /// A row's button, by its settings key ("signout", "cache.refresh"…).
    Button(String),
    /// A line for the status: what was refused or is not built yet.
    Say(String),
    /// A setting was saved: the window applies what it read at start (the theme, the density).
    Applied(String),
    /// A key the page does not use: the window's shortcuts may have it.
    Unused,
    /// A change on a server-backed page (`server_settings::edit`): the window writes it.
    Server(String, Value),
}

/// Said when a server row is changed before the page has read the server.
pub const SERVER_WAIT: &str = "Still reading this page from the server: try again in a moment.";

/// The pages whose rows come from the server, in part or whole (`server_settings::rows`).
pub fn server_tab(id: &str) -> bool {
    matches!(id, "account" | "security" | "composing" | "organize" | "filters" | "vacation" | "recover" | "calendars" | "addressbooks")
}

/// A multi-line row being edited: the text in a text area, with Save and Cancel under it.
pub struct Lines {
    /// The row's settings key and its page: a rebuilt page finds the row by them.
    pub key: String,
    pub tab: String,
    pub label: String,
    pub desc: String,
    pub area: TextArea,
    /// Where the text (inside its frame) and the buttons were drawn.
    pub rect: Rect,
    pub save: Rect,
    pub cancel: Rect,
    pub hover: Option<bool>,
}

/// Keys whose value lives in the assistant's file or the keystore (`Settings::set` saves
/// `ai::Config` for them): never changed from a page built without the keystore.
pub fn needs_store(key: &str) -> bool {
    key.starts_with("ai.") || matches!(key, "admin.key" | "spam.showClean" | "desktop.renderMode")
}

/// Keys whose change reaches Windows (`desktop::setting_changed`).
pub fn needs_system(key: &str) -> bool { key == "desktop.startAtLogin" }

/// The pages shown: Troubleshooting only with advanced settings, the AI and admin pages only
/// with the keystore.
pub fn shown_tabs(all: Vec<SettingTab>, store: bool) -> Vec<SettingTab> {
    all.into_iter().filter(|t| store || !matches!(t.id.as_str(), "ai" | "admin")).collect()
}

/// A settings row as the form's row; `id` is its index in the page.
pub fn form_row(id: u32, r: &SettingRow) -> Option<Row> {
    Some(match r.kind.as_str() {
        "section" => Row::header(r.label.clone()),
        "toggle" => Row::toggle(id, r.label.clone(), r.on).help(r.desc.clone()),
        "select" if !r.options.is_empty() => {
            let opts: Vec<&str> = r.options.iter().map(|o| o.as_str()).collect();
            Row::choice(id, r.label.clone(), &opts, (r.index.max(0) as usize).min(opts.len() - 1)).help(r.desc.clone())
        }
        "text" => Row::text(id, r.label.clone(), r.text.clone()).help(r.desc.clone()),
        "password" => Row::text(id, r.label.clone(), r.text.clone()).help(r.desc.clone()).secret(),
        // a multi-line box comes later: the row says what it holds and opens nothing
        "textarea" => Row::action(id, r.label.clone(), "Edit\u{2026}").help(lines_preview(&r.text, &r.desc)),
        // a filter rule: on or off (its other parts are edited in the rule editor)
        "rule" => Row::toggle(id, r.label.clone(), r.on).help(r.desc.clone()),
        "button" => Row::action(id, r.label.clone(), if r.text.is_empty() { "Open" } else { r.text.as_str() }),
        // a read-only value (the account's address): its text on the button, which does nothing
        "value" if !r.text.is_empty() => Row::action(id, r.label.clone(), r.text.clone()).help(r.desc.clone()),
        "value" => Row::header(r.label.clone()),
        _ => return None,
    })
}

/// A multi-line row's help: its first line and how many more, or its own help when empty.
fn lines_preview(text: &str, desc: &str) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    match lines.len() {
        0 => if desc.is_empty() { "Empty".into() } else { desc.to_string() },
        1 => lines[0].trim().to_string(),
        n => format!("{} (+{} more lines)", lines[0].trim(), n - 1),
    }
}

/// The line under a page's title (`docs/mockups/settings-*.html`).
pub fn subtitle(id: &str) -> &'static str {
    match id {
        "account" => "The accounts signed in on this device, and the one you are looking at.",
        "security" => "Manage your password, two-step sign-in, app passwords and your sessions.",
        "notifications" => "New mail, reminders and the sound they make.",
        "general" => "Start page, times and how the app behaves.",
        "appearance" => "Customize the look and feel of Barbican.",
        _ => "",
    }
}

/// A page's icon in the list (the mockups' `set-item` icons, where the shell has one).
pub fn tab_icon(id: &str) -> &'static str {
    use crate::ui::icons as i;
    match id {
        "account" => i::USER,
        "security" => i::SHIELD,
        "privacy" => i::EYE_OFF,
        "notifications" => i::BELL,
        "desktop" => i::SIDEBAR,
        "accessibility" => i::EYE,
        "message_list" => i::INBOX,
        "reading" => i::MAIL,
        "composing" => i::EDIT,
        "organize" | "files" => i::FOLDER,
        "filters" => i::TAG,
        "vacation" => i::CLOCK,
        "recover" => i::RELOAD,
        "calendar" | "calendars" => i::CALENDAR,
        "contacts" | "addressbooks" => i::CONTACTS,
        "spam" => i::SPAM,
        "backup" => i::ARCHIVE,
        "appearance" => i::PALETTE,
        "about" => i::INFO,
        "ai" => i::STAR,
        "admin" => i::BUILDING,
        _ => i::GEAR,
    }
}

/// The rows of a page that match `q` (lower case), each with the section it is in; all of
/// them when `q` is empty or the page's own name matches.
pub fn filter_rows(rows: Vec<SettingRow>, q: &str, page: &str) -> Vec<SettingRow> {
    if q.is_empty() || page.to_lowercase().contains(q) { return rows; }
    // a button's or a value's own text too ("Export", "Sign out")
    let hit = |r: &SettingRow| [&r.label, &r.desc].into_iter().chain(r.options.iter())
        .chain(matches!(r.kind.as_str(), "button" | "value").then_some(&r.text)).any(|t| t.to_lowercase().contains(q));
    let mut out: Vec<SettingRow> = vec![];
    let mut section: Option<SettingRow> = None;
    for r in rows {
        if r.kind == "section" { section = Some(r); continue; }
        if hit(&r) {
            if let Some(h) = section.take() { out.push(h); }
            out.push(r);
        }
    }
    out
}

/// The value `Settings::set` takes for a form change of `r`.
pub fn stored_value(s: &Settings, r: &SettingRow, v: &FormValue) -> Value {
    match v {
        FormValue::Bool(on) => json!(if s.is_inverted(&r.key) { !on } else { *on }),
        FormValue::Choice(i) if r.key.starts_with("files:") => {
            crate::files_view::row_options(&r.key).and_then(|o| o.get(*i).map(|x| x.0.clone())).unwrap_or(Value::Null)
        }
        FormValue::Choice(i) => s.select_value(&r.key, *i as i32),
        FormValue::Number(n) => json!(n),
        FormValue::Text(t) => json!(t),
    }
}

/// A text row typed into and not yet applied: the form's id while the page is unchanged, and the
/// row's key and page, by which it is applied (a rebuilt page may have moved or dropped it).
#[derive(Clone, Debug)]
pub struct Typed {
    pub id: u32,
    pub key: String,
    pub tab: String,
    pub text: String,
}

/// The settings view's state.
pub struct Page {
    pub tabs: Vec<SettingTab>,
    pub tab: usize,
    pub form: Form,
    /// The page's rows, by the form's id.
    pub rows: Vec<SettingRow>,
    /// The keystore may be read and written (a live session outside the automation).
    pub store: bool,
    /// The account page's lines.
    account: settings::Account,
    /// The pointer is over this page in the list.
    pub hover: Option<usize>,
    /// A text row typed into and not yet applied: (id, text). Applied when the keyboard leaves
    /// it, on Enter and when the page or the view changes, not at each key.
    pending: Option<Typed>,
    nav: Vec<(usize, Rect)>,
    /// The list's scroll and its height when drawn.
    nav_scroll: f32,
    nav_area: Rect,
    nav_content: f32,
    /// A dropdown's menu is open (as far as the presses and keys tell): drawn on the popup
    /// colour, not the card fill.
    menu_open: bool,
    /// The chosen page's row is scrolled into view at the next draw.
    nav_reveal: bool,
    /// The page's title, drawn at the top left.
    pub title: String,
    /// "Search settings" above the list, and whether the keyboard is in it.
    pub find: FramedField,
    pub find_input: FieldInput,
    pub find_focus: bool,
    /// Where the search field was drawn.
    pub find_rect: Rect,
    /// The search as last applied: the pages shown in the list (indexes into `tabs`).
    query: String,
    shown: Vec<usize>,
    /// The server-backed rows' cache (a live session only; None in the demo and tests).
    pub srv: Option<crate::server_settings::Shared>,
    /// A multi-line row open for editing.
    pub lines: Option<Lines>,
    /// A button that asks to be pressed again to act (Reset), and until when.
    armed: Option<(String, std::time::Instant)>,
    /// The page's server data has been read since it was shown: until then a server row's
    /// change is refused (it would be written over data the page has not seen).
    pub server_ready: bool,
    deferred: Vec<Act>,
}

impl Page {
    pub fn new(store: bool, account: settings::Account) -> Page {
        let s = Settings::load();
        let tabs = shown_tabs(s.tab_models(s.bool("showAdvancedSettings", false)), store);
        let mut p = Page { tabs, tab: 0, form: Form::new("", vec![]), rows: vec![], store, account, hover: None, pending: None, nav: vec![], nav_scroll: 0.0, nav_area: Rect::default(), nav_content: 0.0, menu_open: false, nav_reveal: true, title: String::new(),
            find: FramedField::new().with_icon(crate::ui::icons::SEARCH).with_placeholder("Search settings"), find_input: FieldInput::new(),
            find_focus: false, find_rect: Rect::default(), query: String::new(), shown: vec![], srv: None, lines: None, armed: None, server_ready: false, deferred: vec![] };
        p.find.set_escape_clears(true);
        p.shown = (0..p.tabs.len()).collect();
        p.load();
        p
    }

    fn title_of(&self, id: &str) -> String { self.tabs.iter().find(|t| t.id == id).map(|t| t.label.clone()).unwrap_or_default() }

    /// The search field's text changed: the list keeps the pages with a match (in the page's
    /// name, or a row's label, help or choices), the page shows its matching rows, and the
    /// first page with a match opens when the one shown has none.
    pub fn search(&mut self, q: &str) {
        let q = q.trim().to_lowercase();
        if q == self.query { return; }
        self.flush_deferred();
        // the editor's row may leave the page: it closes
        self.lines = None;
        let was = self.tab;
        self.query = q;
        let s = Settings::load();
        // the AI page's rows read the assistant's file only, never the keystore, to match
        let cfg = crate::ai::Config::load_local();
        self.shown = (0..self.tabs.len()).filter(|&i| {
            let t = &self.tabs[i];
            self.query.is_empty() || !filter_rows(s.rows(&t.id, &cfg, &self.account), &self.query, &t.label).is_empty()
        }).collect();
        if !self.shown.contains(&self.tab) {
            if let Some(&i) = self.shown.first() { self.tab = i; }
        }
        if self.tab != was { self.server_ready = false; }
        self.form = Form::new("", vec![]);
        self.load();
    }

    /// The pages the list shows (all, or those the search matched).
    pub fn shown(&self) -> &[usize] { &self.shown }

    /// The page shown now.
    pub fn tab_id(&self) -> &str { self.tabs.get(self.tab).map(|t| t.id.as_str()).unwrap_or("") }

    fn config(&self) -> crate::ai::Config {
        if self.store { crate::ai::Config::load() } else { crate::ai::Config::load_local() }
    }

    /// (Re)reads the page's rows from the settings, keeping the form's scroll and focus when the
    /// page is the same.
    pub fn load(&mut self) {
        let s = Settings::load();
        let id = self.tab_id().to_string();
        let mut rows = s.rows(&id, &self.config(), &self.account);
        match &self.srv {
            Some(srv) => rows = crate::app::with_server_rows(&s, srv, &id, rows),
            None if matches!(id.as_str(), "filters" | "vacation" | "recover") || (server_tab(&id) && rows.iter().all(|r| r.kind == "section")) => {
                rows = vec![SettingRow { kind: "value".into(), label: "On the server".into(), desc: "This page reads and writes the server: sign in to an account to use it.".into(), text: "Not in the demo".into(), ..Default::default() }];
            }
            None => {}
        }
        self.rows = filter_rows(rows, &self.query, &self.title_of(&id));
        let rows: Vec<Row> = self.rows.iter().enumerate().filter_map(|(i, r)| form_row(i as u32, r)).collect();
        let mut style = Style::CLASSIC;
        style.backdrop = 0.0;
        style.caps_headings = false;
        // the mockups' grey pill (kit `.seg.neutral`), not the accent
        style.neutral_segments = true;
        self.title = s.title(&id);
        if self.form.rows().is_empty() {
            self.form = Form::new("", rows).single_page().style(style);
        } else {
            self.form.set_rows(rows);
        }
    }

    /// Shows page `i` of the list.
    pub fn open(&mut self, i: usize) -> bool {
        if i >= self.tabs.len() || !self.shown.contains(&i) { return false; }
        self.flush_deferred();
        self.lines = None;
        if i != self.tab { self.server_ready = false; }
        self.tab = i;
        self.form = Form::new("", vec![]);
        self.menu_open = false;
        self.load();
        // the list scrolls to it at the next draw, when its height is known
        self.nav_reveal = true;
        true
    }

    /// Shows the page with this id.
    pub fn open_id(&mut self, id: &str) -> bool {
        match self.tabs.iter().position(|t| t.id == id) { Some(i) => self.open(i), None => false }
    }

    /// Applies a text typed and not yet applied, to the row with its key on its page; dropped
    /// when that row is gone.
    pub fn flush(&mut self) -> Act {
        let Some(t) = self.pending.take() else { return Act::None };
        match self.row_by_key(&t.tab, &t.key) {
            Some(i) => self.apply(i as u32, FormValue::Text(t.text)),
            None => Act::None,
        }
    }

    /// Row `key`'s index on the page shown, when that page is `tab`.
    pub fn row_by_key(&self, tab: &str, key: &str) -> Option<usize> {
        if key.is_empty() || tab != self.tab_id() { return None; }
        self.rows.iter().position(|r| r.key == key)
    }

    /// [`flush`](Self::flush) where the window does not hear the answer at once: kept for it
    /// (`take_deferred`), so a server row's typed text still goes out.
    fn flush_deferred(&mut self) {
        let a = self.flush();
        if !matches!(a, Act::None | Act::Redraw) { self.deferred.push(a); }
    }

    /// What the page did that the window has not handled yet.
    pub fn take_deferred(&mut self) -> Vec<Act> { std::mem::take(&mut self.deferred) }

    /// Applies a change of the form's row `id`.
    pub fn apply(&mut self, id: u32, v: FormValue) -> Act {
        let Some(r) = self.rows.get(id as usize).cloned() else { return Act::None };
        if r.key.is_empty() { return Act::None; }
        // a server-backed row: the window writes it through server_settings
        let json_of = |v: &FormValue| match v {
            FormValue::Bool(b) => json!(b),
            FormValue::Choice(i) => json!(i),
            FormValue::Number(n) => json!(n),
            FormValue::Text(t) => json!(t),
        };
        let server = r.kind == "rule" || r.key.starts_with("server.");
        if server && self.waits_for_server() {
            self.load();
            return Act::Say(SERVER_WAIT.into());
        }
        if r.kind == "rule" { return Act::Server(format!("server.rule.toggle:{}", r.key), json_of(&v)); }
        if r.key.starts_with("server.") { return Act::Server(r.key.clone(), json_of(&v)); }
        if needs_store(&r.key) && !self.store {
            self.load();
            return Act::Say("Not in the demo: this setting is kept with the AI key.".into());
        }
        // registers with Windows: not from the demo or a test run
        if needs_system(&r.key) && !self.store {
            self.load();
            return Act::Say("Not in the demo: this would change what Windows starts.".into());
        }
        // Start with Windows: registered first, so a refusal leaves the setting as it was
        if needs_system(&r.key) {
            if let Err(e) = crate::desktop::setting_changed(&r.key, v == FormValue::Bool(true)) { self.load(); return Act::Say(e); }
        }
        let mut cfg = self.config();
        settings::with_live(|s| {
            let value = stored_value(s, &r, &v);
            s.set(&r.key, value, &mut cfg);
        });
        if r.key == "ai.base" { cfg.commit_base(); cfg.save(); }
        // Bulwark's desktop page: autostart is registered, a channel change checks again
        let said = if r.key.starts_with("desktop.") && !needs_system(&r.key) && self.store {
            let on = !matches!(v, FormValue::Bool(false));
            crate::desktop::setting_changed(&r.key, on).err()
        } else { None };
        if let Some(e) = said { self.load(); return Act::Say(e); }
        // a change can bring rows in or take them out (Start in the tray under Start with Windows)
        self.load();
        Act::Applied(r.key)
    }

    /// What the form said, as the window's act.
    fn outcome(&mut self, o: Outcome) -> Act {
        match o {
            Outcome::None => Act::None,
            Outcome::Unused => Act::Unused,
            Outcome::Redraw => Act::Redraw,
            Outcome::Changed { id, value: FormValue::Text(t) } => {
                if self.pending.as_ref().is_some_and(|p| p.id != id) { self.flush_deferred(); }
                let key = self.rows.get(id as usize).map(|r| r.key.clone()).unwrap_or_default();
                self.pending = Some(Typed { id, key, tab: self.tab_id().to_string(), text: t });
                Act::Redraw
            }
            Outcome::Changed { id, value } => { self.flush_deferred(); self.apply(id, value) }
            Outcome::Action(id) => {
                self.flush_deferred();
                let Some(r) = self.rows.get(id as usize) else { return Act::None };
                match r.kind.as_str() {
                    "textarea" => {
                        let mut area = TextArea::with_text(&r.text).tab_key(TabKey::MoveFocus);
                        area.set_caret(r.text.len());
                        self.lines = Some(Lines { key: r.key.clone(), tab: self.tab_id().to_string(), label: r.label.clone(), desc: r.desc.clone(), area, rect: Rect::default(), save: Rect::default(), cancel: Rect::default(), hover: None });
                        Act::Redraw
                    }
                    "button" => Act::Button(r.key.clone()),
                    _ => Act::None,
                }
            }
            Outcome::Closed => { self.flush_deferred(); Act::Close }
        }
    }

    /// A live page whose server data has not been read since it was shown.
    pub fn waits_for_server(&self) -> bool { self.srv.is_some() && !self.server_ready }

    /// Asks for a second press of button `key` within 5 seconds.
    pub fn arm(&mut self, key: &str) { self.armed = Some((key.to_string(), std::time::Instant::now() + std::time::Duration::from_secs(5))); }

    /// Whether `key` was pressed once in the last 5 seconds (and takes that press).
    pub fn armed(&self, key: &str) -> bool {
        self.armed.as_ref().is_some_and(|(k, until)| k == key && std::time::Instant::now() < *until)
    }

    /// Opens the editor of row `i` when it is a multi-line row (the automation's `lines N`).
    pub fn open_lines(&mut self, i: usize) -> Act {
        match self.rows.get(i) {
            Some(r) if r.kind == "textarea" => self.outcome(Outcome::Action(i as u32)),
            _ => Act::None,
        }
    }

    /// Save (`keep`) or cancel the multi-line editor.
    pub fn close_lines(&mut self, keep: bool) -> Act {
        let Some(l) = self.lines.take() else { return Act::None };
        if !keep { return Act::Redraw; }
        let t = l.area.text().to_string();
        let Some(i) = self.row_by_key(&l.tab, &l.key) else {
            return Act::Say(format!("{}: the row is no longer on this page, so nothing was saved.", l.label));
        };
        let a = self.apply(i as u32, FormValue::Text(t));
        // the form is laid out again with the new text
        self.load();
        a
    }

    /// A press while the editor is open: its buttons (the text area takes its own presses).
    pub fn lines_press(&mut self, x: f32, y: f32) -> Act {
        let Some(l) = self.lines.as_ref() else { return Act::None };
        if l.save.contains(x, y) { return self.close_lines(true); }
        if l.cancel.contains(x, y) { return self.close_lines(false); }
        Act::None
    }

    /// The editor's text area as the toolkit wants it.
    pub fn lines_area(&self, text: f32, scale: f32) -> Option<Area> {
        self.lines.as_ref().map(|l| Area::new(l.rect, Face::Ui, text, scale))
    }

    /// The keyboard left a text row: apply what was typed.
    fn after_focus(&mut self) -> Act {
        match (&self.pending, self.form.focus_id()) {
            (Some(p), f) if f != Some(p.id) => self.flush(),
            _ => Act::None,
        }
    }

    // ---------------- events ----------------

    pub fn key(&mut self, key: &KeyName, mods: Mods, typed: Option<&str>) -> Act {
        if self.lines.is_some() {
            return match key {
                KeyName::Escape => self.close_lines(false),
                KeyName::Enter if mods.ctrl => self.close_lines(true),
                _ => Act::Unused,
            };
        }
        // Ctrl+PageUp / PageDown: the page before or after
        if mods.ctrl && matches!(key, KeyName::PageUp | KeyName::PageDown) {
            let n = self.shown.len();
            if n == 0 { return Act::None; }
            let at = self.shown.iter().position(|&i| i == self.tab).unwrap_or(0);
            let j = if *key == KeyName::PageDown { (at + 1) % n } else { (at + n - 1) % n };
            self.open(self.shown[j]);
            return Act::Redraw;
        }
        // Escape in a text box puts back what was there before the typing
        if *key == KeyName::Escape && self.pending.is_some() && self.form.focus_id() == self.pending.as_ref().map(|p| p.id) {
            self.pending = None;
            self.load();
            return Act::Redraw;
        }
        let enter = *key == KeyName::Enter && self.pending.is_some();
        let opens = matches!(key, KeyName::Enter | KeyName::F(4)) || (*key == KeyName::Char(' ') && typed.is_none()) || (*key == KeyName::Down && mods.alt);
        let focused = self.form.focus_id().and_then(|id| self.form.rows().iter().position(|r| r.id() == Some(id)));
        self.menu_open = if self.menu_open { !matches!(key, KeyName::Enter | KeyName::Escape | KeyName::Tab) } else { opens && focused.is_some_and(|i| self.is_dropdown(i)) };
        let mut o = self.form.key(key, mods, typed);
        // the form's Close button is not shown: Tab goes past it
        if *key == KeyName::Tab && self.form.focus_on_close() { o = self.form.key(key, mods, typed); }
        // the page is not a dialog: Escape does not leave it
        if o == Outcome::Closed { o = Outcome::Unused; }
        let a = self.outcome(o);
        if enter { let f = self.flush(); if f != Act::None { return f; } }
        match self.after_focus() { Act::None => a, b => b }
    }

    pub fn press(&mut self, x: f32, y: f32, mods: Mods, clicks: u8) -> Act {
        if self.lines.is_some() && self.nav_at(x, y).is_none() { return self.lines_press(x, y); }
        if let Some(i) = self.nav_at(x, y) {
            if i != self.tab { self.open(i); }
            return Act::Redraw;
        }
        // a press beside the card closes an open dropdown, never the view: the card is the page
        let dropdown = !self.menu_open && (0..self.form.rows().len()).any(|i| self.is_dropdown(i) && self.form.control_rect(i).contains(x, y));
        let o = self.form.press(x, y, mods, clicks);
        self.menu_open = dropdown;
        let a = if o == Outcome::Closed { Act::Redraw } else { self.outcome(o) };
        match self.after_focus() { Act::None => a, b => b }
    }

    pub fn release(&mut self, x: f32, y: f32) -> Act {
        if self.lines.is_some() { return Act::None; }
        let o = self.form.release(x, y);
        self.outcome(o)
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        let h = self.nav_at(x, y);
        let changed = h != self.hover;
        self.hover = h;
        if let Some(l) = self.lines.as_mut() {
            let on = if l.save.contains(x, y) { Some(true) } else if l.cancel.contains(x, y) { Some(false) } else { None };
            let moved = on != l.hover;
            l.hover = on;
            return changed || moved;
        }
        self.form.pointer_move(x, y) || changed
    }

    /// `dy` positive towards the end.
    pub fn wheel(&mut self, x: f32, y: f32, dy: f32) -> bool {
        if self.nav_area.contains(x, y) {
            let max = (self.nav_content - self.nav_area.h).max(0.0);
            let to = (self.nav_scroll + dy).clamp(0.0, max).round();
            let moved = to != self.nav_scroll;
            self.nav_scroll = to;
            return moved;
        }
        self.form.wheel(x, y, dy)
    }

    fn nav_at(&self, x: f32, y: f32) -> Option<usize> {
        self.nav.iter().find(|(_, r)| r.contains(x, y)).map(|(i, _)| *i)
    }

    /// Form row `i` is a choice drawn as a dropdown (not segments).
    fn is_dropdown(&self, i: usize) -> bool {
        matches!(self.form.rows().get(i), Some(Row::Choice { .. })) && !self.form.is_segmented(i)
    }

    /// The space above page `i`'s row in the list: a group label or a separator.
    fn nav_gap(&self, i: usize, filtered: bool) -> f32 {
        let h = &self.tabs[i].header;
        if filtered || h.is_empty() { 0.0 } else if h == "-" { 13.0 } else { NAV_HEAD }
    }

    /// Scrolls the list so page `i`'s row is whole in view (after a draw has sized the list).
    pub fn reveal_nav(&mut self, i: usize) {
        if self.nav_area.h <= 0.0 || !self.query.is_empty() { return; }
        if self.tabs.get(i).is_some_and(|t| t.id == "backup") { return; }
        let mut y = 10.0;
        for &j in &self.shown {
            if self.tabs[j].id == "backup" { continue; }
            y += self.nav_gap(j, false);
            if j == i { break; }
            y += NAV_ROW;
        }
        let view = self.nav_area.h;
        // the group label stays with its first row
        let top = y - self.nav_gap(i, false);
        if top < self.nav_scroll { self.nav_scroll = top.max(0.0); }
        else if y + NAV_ROW > self.nav_scroll + view { self.nav_scroll = (y + NAV_ROW + 6.0 - view).max(0.0); }
        self.nav_scroll = self.nav_scroll.round();
    }

    /// Where page `i` is in the list (after a draw).
    pub fn nav_rect(&self, i: usize) -> Option<Rect> { self.nav.iter().find(|(j, _)| *j == i).map(|(_, r)| *r) }

    // ---------------- drawing ----------------

    /// The mockups' cards: a frame around each run of rows under a heading. The form draws no
    /// cards (toolkit ask), so the frame is drawn over its rows as four lines.
    fn draw_cards(&self, p: &mut Painter, pal: &Palette) {
        let rows = self.form.rows();
        let mut i = 0;
        while i < rows.len() {
            if rows[i].id().is_none() { i += 1; continue; }
            let start = i;
            while i < rows.len() && rows[i].id().is_some() { i += 1; }
            let a = self.form.rect_of_row(start);
            let b = self.form.rect_of_row(i - 1);
            let r = Rect::new(a.x, a.y, a.w, b.bottom() - a.y);
            for l in [Rect::new(r.x, r.y, r.w, 1.0), Rect::new(r.x, r.bottom() - 1.0, r.w, 1.0), Rect::new(r.x, r.y, 1.0, r.h), Rect::new(r.right() - 1.0, r.y, 1.0, r.h)] {
                p.fill(l, pal.line);
            }
        }
    }

    /// The multi-line editor in place of the rows: the row's name and help, the text, Save and
    /// Cancel (Ctrl+Enter, Escape).
    #[allow(clippy::too_many_arguments)]
    fn draw_lines(&mut self, p: &mut Painter, pal: &Palette, page: Rect, pad: f32, top: f32, text: f32, caret_on: bool) {
        let Some(l) = self.lines.as_mut() else { return };
        let x = page.x + pad;
        let w = (page.right() - pad - x).clamp(120.0, COLUMN_W - 24.0);
        let mut y = top;
        p.text(Face::Semibold, text, x, y + 8.0, &l.label, pal.text, w);
        y += 22.0;
        if !l.desc.is_empty() {
            p.text(Face::Ui, text - 2.0, x, y + 6.0, &l.desc, pal.muted, w);
            y += 22.0;
        }
        let foot = button::HEIGHT + 24.0;
        let frame = Rect::new(x, y + 4.0, w, (page.bottom() - foot - y - 12.0).clamp(80.0, 520.0));
        p.frame(frame, 6.0, pal.pane, pal.accent);
        l.rect = Rect::new(frame.x + 10.0, frame.y + 6.0, (frame.w - 14.0).max(1.0), (frame.h - 8.0).max(1.0));
        let colors = AreaColors::from_palette(pal);
        let area = Area::new(l.rect, Face::Ui, text, p.scale);
        l.area.draw(p, area, &colors, true, caret_on);
        l.area.draw_bars(p, pal, area, false);
        let by = frame.bottom() + 12.0;
        let sw = button::width(p, "Save", button::Kind::Primary);
        l.save = Rect::new(x, by, sw, button::HEIGHT);
        let cw = button::width(p, "Cancel", button::Kind::Secondary);
        l.cancel = Rect::new(l.save.right() + 8.0, by, cw, button::HEIGHT);
        let hover = l.hover;
        let look = |on: bool| button::Look { hovered: hover == Some(on), ..Default::default() };
        button::draw(p, pal, l.save, "Save", button::Kind::Primary, look(true));
        button::draw(p, pal, l.cancel, "Cancel", button::Kind::Secondary, look(false));
        p.text(Face::Ui, text - 2.0, l.cancel.right() + 14.0, l.cancel.cy(), "Ctrl+Enter saves, Escape cancels", pal.muted, (x + w - l.cancel.right() - 14.0).max(0.0));
    }

    /// The list in `area`'s left column, the page in the rest (the side pane is folded).
    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, area: Rect, text: f32, radius: f32, caret_on: bool) {
        p.fill(area, pal.page);
        let nav = Rect::new(area.x, area.y, NAV_W.min(area.w * 0.4), area.h);
        p.fill(Rect::new(nav.right() - 1.0, nav.y, 1.0, nav.h), pal.line);
        self.draw_list(p, pal, nav, text, radius, caret_on);
        let page = Rect::new(nav.right(), area.y, (area.right() - nav.right()).max(0.0), area.h);
        self.draw_page(p, pal, page, text, caret_on);
    }

    /// The search field and the page list in `area` (the side pane, as in
    /// `docs/mockups/settings-shell.html`).
    pub fn draw_list(&mut self, p: &mut Painter, pal: &Palette, area: Rect, text: f32, radius: f32, caret_on: bool) {
        let fr = Rect::new(area.x + 8.0, area.y + 8.0, (area.w - 16.0).max(0.0), self.find.height());
        self.find_rect = fr;
        let look = field::Look { focused: self.find_focus, ..field::Look::default() };
        field::draw(p, pal, fr, &mut self.find, look, caret_on && self.find_focus);
        let nav = Rect::new(area.x, fr.bottom() + 6.0, area.w, (area.bottom() - fr.bottom() - 6.0).max(0.0));
        self.nav_area = nav;
        self.nav.clear();
        if self.shown.is_empty() {
            p.text(Face::Ui, text, nav.x + 16.0, nav.y + 20.0, "No settings match", pal.muted, nav.w - 24.0);
            return;
        }
        // a search shows the matching pages without the group headings
        let filtered = !self.query.is_empty();
        // Backup & reset is pinned under the list (the mockup), unless a search is on
        let pinned = (!filtered).then(|| self.tabs.iter().position(|t| t.id == "backup")).flatten();
        let nav = match pinned {
            Some(_) => Rect::new(nav.x, nav.y, nav.w, (nav.h - NAV_ROW - 13.0).max(0.0)),
            None => nav,
        };
        self.nav_area = nav;
        if std::mem::take(&mut self.nav_reveal) { self.reveal_nav(self.tab); }
        if let Some(i) = pinned {
            let line = nav.bottom() + 6.0;
            p.fill(Rect::new(nav.x + 12.0, line, nav.w - 24.0, 1.0), pal.line);
            let r = Rect::new(nav.x + 6.0, line + 6.0, nav.w - 12.0, NAV_ROW);
            self.draw_nav_row(p, pal, i, r, text, radius);
            self.nav.push((i, r));
        }
        let clip = p.clip(nav);
        let top = nav.y + 10.0;
        let mut y = top - self.nav_scroll;
        for &i in &self.shown {
            if Some(i) == pinned { continue; }
            let t = &self.tabs[i];
            if !filtered && !t.header.is_empty() && t.header != "-" {
                p.text(Face::Semibold, text - 2.0, nav.x + 16.0, y + 19.0, &t.header, pal.muted, nav.w - 24.0);
            } else if !filtered && t.header == "-" {
                p.fill(Rect::new(nav.x + 12.0, y + 6.0, nav.w - 24.0, 1.0), pal.line);
            }
            y += self.nav_gap(i, filtered);
            let r = Rect::new(nav.x + 6.0, y, nav.w - 12.0, NAV_ROW);
            y += NAV_ROW;
            if r.bottom() < nav.y || r.y > nav.bottom() { continue; }
            self.draw_nav_row(p, pal, i, r, text, radius);
            // only a whole row takes a press (the automation's `settings nav` too)
            if r.y >= nav.y && r.bottom() <= nav.bottom() { self.nav.push((i, r)); }
        }
        self.nav_content = y + self.nav_scroll - nav.y + 10.0;
        p.restore(clip);
        // the list's scrollbar (kit `.sbar`): a thin thumb at the right while it overflows
        if self.nav_content > nav.h && nav.h > 0.0 {
            let h = (nav.h * nav.h / self.nav_content).max(24.0);
            let max = self.nav_content - nav.h;
            let y = nav.y + (nav.h - h) * (self.nav_scroll / max).clamp(0.0, 1.0);
            p.rbox(Rect::new(nav.right() - 6.0, y, 3.0, h), 1.5, pal.line);
        }
    }

    /// One page in the list: its icon and name, the selection with its accent bar.
    fn draw_nav_row(&self, p: &mut Painter, pal: &Palette, i: usize, r: Rect, text: f32, radius: f32) {
        let t = &self.tabs[i];
        if i == self.tab { p.rbox(r, radius, pal.on); p.rbox(Rect::new(r.x + 2.0, r.cy() - 8.0, 3.0, 16.0), 1.5, pal.accent); } else if self.hover == Some(i) { p.rbox(r, radius, pal.hover); }
        let indent = if t.indent > 0 { 14.0 } else { 0.0 };
        let ink = if i == self.tab { pal.text } else { pal.muted };
        p.icon(tab_icon(&t.id), 14.0, r.x + 18.0 + indent, r.cy(), ink);
        p.text(Face::Ui, text, r.x + 34.0 + indent, r.cy(), &t.label, ink, r.w - 40.0 - indent);
    }

    /// The page inline, as Bulwark's: its title at the top left, the rows below in a column of
    /// readable width at the left, scrolling under the title. No card, no Close button.
    ///
    /// The toolkit's `settings::Form` draws only as a centred dialog card (title, frame, Close
    /// in a footer). Until it can draw inline (toolkit ask), the card is placed so that its body
    /// is the column, the panel is the card's own colour, and everything outside the body (the
    /// card's title, frame, shadow and footer) is clipped away.
    pub fn draw_page(&mut self, p: &mut Painter, pal: &Palette, page: Rect, text: f32, caret_on: bool) {
        // the page colour around the column; the form (rows on its popup fill) is drawn with the
        // card fill, so its body reads as the mockups' cards (tokens.css --card-fill)
        p.fill(page, pal.page);
        let mut card = *pal;
        // an open menu keeps the popup colour (the form draws it with the rows' palette)
        if !self.menu_open { card.popup = crate::ui::metrics::Colours::new(pal.dark).card_fill(); }
        let pal = &card;
        let pad = PAGE_PAD.min(page.w * 0.06).round();
        // kit `.set-h1`: --text-display, 28 px; the subtitle 13 px muted, 28 below its centre
        p.text(Face::Semibold, TITLE_PX, page.x + pad, page.y + 38.0, &self.title, pal.text, (page.w - 2.0 * pad).max(0.0));
        let sub = subtitle(self.tab_id());
        if !sub.is_empty() { p.text(Face::Ui, 13.0, page.x + pad, page.y + 66.0, sub, pal.muted, (page.w - 2.0 * pad).max(0.0)); }
        let body_top = page.y + if sub.is_empty() { TITLE_H } else { TITLE_H + 22.0 };
        let body_h = (page.bottom() - body_top).max(0.0);
        if self.lines.is_some() { return self.draw_lines(p, pal, page, pad, body_top, text, caret_on); }
        // the card's body starts DIALOG_PAD + 36 below its top and ends 76 above its bottom
        // a row sits 12 px into the card: its frame lines up with the title
        let card_x = page.x + pad - 12.0;
        let card_w = (page.right() - pad + 24.0 - card_x).clamp(200.0, COLUMN_W);
        let card_y = body_top - 60.0;
        let card_h = body_h + 136.0;
        // dialog_card centres the card 16 px in and 24 px down in the window it is given
        let mut win = Rect::new(card_x - 16.0, card_y - 24.0, card_w + 32.0, card_h + 48.0);
        let c = self.form.layout(p, win);
        // a short page (or the toolkit's height cap) gives a shorter card, centred: lift it
        win.y -= (c.y - card_y).max(0.0);
        self.form.layout(p, win);
        let body = self.form.body_rect();
        let (top, bottom) = (body.y.max(body_top), body.bottom().min(page.bottom()));
        let left = body.x.max(page.x);
        let clip = p.clip(Rect::new(left, top, (body.right() - left).max(0.0), (bottom - top).max(0.0)));
        self.form.draw(p, pal, win, caret_on);
        self.draw_cards(p, pal);
        p.restore(clip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: &str) -> SettingTab { SettingTab { id: id.into(), label: id.into(), ..Default::default() } }

    #[test]
    fn the_keystore_pages_need_the_keystore() {
        let all = vec![tab("general"), tab("ai"), tab("admin"), tab("desktop")];
        let ids = |v: Vec<SettingTab>| v.into_iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids(shown_tabs(all.clone(), false)), ["general", "desktop"]);
        assert_eq!(ids(shown_tabs(all, true)), ["general", "ai", "admin", "desktop"]);
        assert!(needs_store("ai.key") && needs_store("admin.key") && needs_store("desktop.renderMode"));
        assert!(!needs_store("desktop.closeToTray") && !needs_store(crate::notify::PREVIEW_KEY));
        assert!(needs_system("desktop.startAtLogin") && !needs_system("desktop.closeToTray"));
    }

    #[test]
    fn unused_keys_go_back_and_escape_cancels_a_typed_text() {
        let acc = settings::Account { email: String::new(), server: String::new(), auth: String::new() };
        let mut p = Page::new(false, acc);
        assert!(p.open_id("privacy"));
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        // the first row is a choice: Ctrl+Z is the window's
        assert_eq!(p.key(&KeyName::Char('z'), ctrl, None), Act::Unused);
        let id = p.rows.iter().position(|r| r.key == "phishingReportAddress").expect("the text row") as u32;
        assert!(p.form.focus_row(id));
        p.pending = Some(Typed { id, key: "phishingReportAddress".into(), tab: "privacy".into(), text: "typed".into() });
        assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::Redraw);
        assert!(p.pending.is_none());
        assert_eq!(p.rows[id as usize].text, "");
    }

    #[test]
    fn typed_text_and_the_editor_follow_their_row_by_key() {
        let acc = settings::Account { email: String::new(), server: String::new(), auth: String::new() };
        let mut p = Page::new(false, acc);
        assert!(p.open_id("privacy"));
        // the page was rebuilt and the typed row is gone: nothing is applied anywhere
        p.pending = Some(Typed { id: 1, key: "server.gone".into(), tab: "privacy".into(), text: "x".into() });
        assert_eq!(p.flush(), Act::None);
        // text typed on another page is never applied to this one
        p.pending = Some(Typed { id: 1, key: "phishingReportAddress".into(), tab: "general".into(), text: "x".into() });
        assert_eq!(p.flush(), Act::None);
        // the row moved: it is found by its key
        let at = p.rows.iter().position(|r| r.key == "phishingReportAddress").unwrap();
        p.rows.insert(0, SettingRow { kind: "section".into(), label: "New".into(), ..Default::default() });
        assert_eq!(p.row_by_key("privacy", "phishingReportAddress"), Some(at + 1));
        // the editor of a row that left the page saves nothing, and a search closes it
        let i = p.rows.iter().position(|r| r.kind == "textarea").unwrap();
        assert_eq!(p.open_lines(i), Act::Redraw);
        p.lines.as_mut().unwrap().key = "gone".into();
        assert!(matches!(p.close_lines(true), Act::Say(_)));
        assert_eq!(p.open_lines(i), Act::Redraw);
        p.search("remote");
        assert!(p.lines.is_none());
    }

    #[test]
    fn server_rows_wait_for_the_server() {
        let acc = settings::Account { email: String::new(), server: String::new(), auth: String::new() };
        let mut p = Page::new(false, acc);
        assert!(p.open_id("vacation"));
        p.srv = Some(Default::default());
        p.rows = vec![SettingRow { kind: "toggle".into(), key: "server.vacation.isEnabled".into(), label: "Automatic reply".into(), ..Default::default() },
            SettingRow { kind: "rule".into(), key: "r1".into(), label: "Rule".into(), ..Default::default() }];
        assert!(p.waits_for_server());
        assert_eq!(p.apply(0, FormValue::Bool(true)), Act::Say(SERVER_WAIT.into()));
        p.rows = vec![SettingRow { kind: "rule".into(), key: "r1".into(), label: "Rule".into(), ..Default::default() }];
        assert_eq!(p.apply(0, FormValue::Bool(false)), Act::Say(SERVER_WAIT.into()));
        // read since shown: the change goes to the window
        p.server_ready = true;
        p.rows = vec![SettingRow { kind: "rule".into(), key: "r1".into(), label: "Rule".into(), ..Default::default() }];
        assert_eq!(p.apply(0, FormValue::Bool(false)), Act::Server("server.rule.toggle:r1".into(), json!(false)));
        // another page shown: it waits again
        assert!(p.open_id("filters"));
        assert!(p.waits_for_server());
    }

    #[test]
    fn search_keeps_matching_rows_with_their_heading() {
        let r = |kind: &str, label: &str| SettingRow { kind: kind.into(), label: label.into(), ..Default::default() };
        let rows = vec![r("section", "Sound"), r("toggle", "Play a sound"), r("select", "Tone"), r("section", "Other"), r("toggle", "Badge")];
        let got: Vec<String> = filter_rows(rows.clone(), "tone", "Notifications").into_iter().map(|r| r.label).collect();
        assert_eq!(got, ["Sound", "Tone"]);
        assert_eq!(filter_rows(rows.clone(), "notif", "Notifications").len(), 5);
        assert!(filter_rows(rows, "zzz", "Notifications").is_empty());
        assert_eq!(lines_preview("a@x.org
b@x.org
", ""), "a@x.org (+1 more lines)");
    }

    #[test]
    fn rows_become_form_rows() {
        let r = |kind: &str| SettingRow { kind: kind.into(), key: "k".into(), label: "L".into(), options: vec!["a".into(), "b".into()], index: 5, ..Default::default() };
        assert!(matches!(form_row(0, &r("section")), Some(Row::Header(_))));
        assert!(matches!(form_row(1, &r("toggle")), Some(Row::Toggle { id: 1, .. })));
        // an index past the options is the last one
        assert!(matches!(form_row(2, &r("select")), Some(Row::Choice { value: 1, .. })));
        assert!(matches!(form_row(3, &r("password")), Some(Row::Text { secret: true, .. })));
        assert!(matches!(form_row(4, &r("textarea")), Some(Row::Action { .. })));
        assert!(form_row(5, &r("mystery")).is_none());
        let empty = SettingRow { kind: "select".into(), ..Default::default() };
        assert!(form_row(6, &empty).is_none());
    }

    #[test]
    fn stored_values_follow_the_row() {
        let s = Settings::with_prefs(Default::default());
        let t = SettingRow { key: "desktop.closeToTray".into(), ..Default::default() };
        assert_eq!(stored_value(&s, &t, &FormValue::Bool(false)), json!(false));
        let rm = SettingRow { key: "desktop.renderMode".into(), ..Default::default() };
        assert_eq!(stored_value(&s, &rm, &FormValue::Choice(1)), json!(2));
        assert_eq!(stored_value(&s, &t, &FormValue::Text("x".into())), json!("x"));
    }

    #[test]
    fn the_desktop_and_notification_pages_have_their_switches() {
        let s = Settings::with_prefs(Default::default());
        let cfg = crate::ai::Config::default();
        let acc = settings::Account { email: String::new(), server: String::new(), auth: String::new() };
        let desk: Vec<String> = s.rows("desktop", &cfg, &acc).into_iter().map(|r| r.key).collect();
        assert!(desk.contains(&"desktop.closeToTray".to_string()));
        let notes = s.rows("notifications", &cfg, &acc);
        let at = |k: &str| notes.iter().position(|r| r.key == k);
        let preview = at(crate::notify::PREVIEW_KEY).expect("the preview switch");
        assert_eq!(Some(preview), at("emailNotificationSound").map(|i| i + 1));
        assert!(notes[preview].on);
        // every row of the two pages has a form row
        for (i, r) in notes.iter().enumerate() { assert!(form_row(i as u32, r).is_some(), "{}", r.key); }
    }
}
