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
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::settings::{Form, Outcome, Row, Style, Value as FormValue};
use mdshared_ui::theme::Palette;
use serde_json::{json, Value};

/// The page list's width and its rows' height.
pub const NAV_W: f32 = 200.0;
const NAV_ROW: f32 = 30.0;
const NAV_HEAD: f32 = 26.0;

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
        "textarea" => Row::action(id, r.label.clone(), "Edit\u{2026}"),
        "button" => Row::action(id, r.label.clone(), if r.text.is_empty() { "Open" } else { r.text.as_str() }),
        // a read-only value (the account's address): its text on the button, which does nothing
        "value" if !r.text.is_empty() => Row::action(id, r.label.clone(), r.text.clone()),
        "value" => Row::header(r.label.clone()),
        _ => return None,
    })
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
    pending: Option<(u32, String)>,
    nav: Vec<(usize, Rect)>,
    /// The list's scroll and its height when drawn.
    nav_scroll: f32,
    nav_area: Rect,
    nav_content: f32,
}

impl Page {
    pub fn new(store: bool, account: settings::Account) -> Page {
        let s = Settings::load();
        let tabs = shown_tabs(s.tab_models(s.bool("showAdvancedSettings", false)), store);
        let mut p = Page { tabs, tab: 0, form: Form::new("", vec![]), rows: vec![], store, account, hover: None, pending: None, nav: vec![], nav_scroll: 0.0, nav_area: Rect::default(), nav_content: 0.0 };
        p.load();
        p
    }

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
        self.rows = s.rows(&id, &self.config(), &self.account);
        let rows: Vec<Row> = self.rows.iter().enumerate().filter_map(|(i, r)| form_row(i as u32, r)).collect();
        let mut style = Style::CLASSIC;
        style.backdrop = 0.0;
        style.caps_headings = true;
        if self.form.rows().is_empty() {
            self.form = Form::new(s.title(&id), rows).single_page().style(style);
        } else {
            self.form.set_rows(rows);
        }
    }

    /// Shows page `i` of the list.
    pub fn open(&mut self, i: usize) -> bool {
        if i >= self.tabs.len() { return false; }
        self.flush();
        self.tab = i;
        self.form = Form::new("", vec![]);
        self.load();
        true
    }

    /// Shows the page with this id.
    pub fn open_id(&mut self, id: &str) -> bool {
        match self.tabs.iter().position(|t| t.id == id) { Some(i) => self.open(i), None => false }
    }

    /// Applies a text typed and not yet applied.
    pub fn flush(&mut self) -> Act {
        match self.pending.take() {
            Some((id, t)) => self.apply(id, FormValue::Text(t)),
            None => Act::None,
        }
    }

    /// Applies a change of the form's row `id`.
    pub fn apply(&mut self, id: u32, v: FormValue) -> Act {
        let Some(r) = self.rows.get(id as usize).cloned() else { return Act::None };
        if r.key.is_empty() { return Act::None; }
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
                if let Some((was, _)) = &self.pending { if *was != id { self.flush(); } }
                self.pending = Some((id, t));
                Act::Redraw
            }
            Outcome::Changed { id, value } => { self.flush(); self.apply(id, value) }
            Outcome::Action(id) => {
                self.flush();
                let Some(r) = self.rows.get(id as usize) else { return Act::None };
                match r.kind.as_str() {
                    "textarea" => Act::Say(format!("{}: editing several lines comes later.", r.label)),
                    "button" => Act::Button(r.key.clone()),
                    _ => Act::None,
                }
            }
            Outcome::Closed => { self.flush(); Act::Close }
        }
    }

    /// The keyboard left a text row: apply what was typed.
    fn after_focus(&mut self) -> Act {
        match (&self.pending, self.form.focus_id()) {
            (Some((id, _)), f) if f != Some(*id) => self.flush(),
            _ => Act::None,
        }
    }

    // ---------------- events ----------------

    pub fn key(&mut self, key: &KeyName, mods: Mods, typed: Option<&str>) -> Act {
        // Ctrl+PageUp / PageDown: the page before or after
        if mods.ctrl && matches!(key, KeyName::PageUp | KeyName::PageDown) {
            let n = self.tabs.len();
            if n == 0 { return Act::None; }
            let i = if *key == KeyName::PageDown { (self.tab + 1) % n } else { (self.tab + n - 1) % n };
            self.open(i);
            return Act::Redraw;
        }
        // Escape in a text box puts back what was there before the typing
        if *key == KeyName::Escape && self.pending.is_some() && self.form.focus_id() == self.pending.as_ref().map(|p| p.0) {
            self.pending = None;
            self.load();
            return Act::Redraw;
        }
        let enter = *key == KeyName::Enter && self.pending.is_some();
        let o = self.form.key(key, mods, typed);
        let a = self.outcome(o);
        if enter { let f = self.flush(); if f != Act::None { return f; } }
        match self.after_focus() { Act::None => a, b => b }
    }

    pub fn press(&mut self, x: f32, y: f32, mods: Mods, clicks: u8) -> Act {
        if let Some(i) = self.nav_at(x, y) {
            if i != self.tab { self.open(i); }
            return Act::Redraw;
        }
        // a press beside the card closes an open dropdown, never the view: the card is the page
        let o = self.form.press(x, y, mods, clicks);
        let a = if o == Outcome::Closed { Act::Redraw } else { self.outcome(o) };
        match self.after_focus() { Act::None => a, b => b }
    }

    pub fn release(&mut self, x: f32, y: f32) -> Act {
        let o = self.form.release(x, y);
        self.outcome(o)
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        let h = self.nav_at(x, y);
        let changed = h != self.hover;
        self.hover = h;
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

    /// Where page `i` is in the list (after a draw).
    pub fn nav_rect(&self, i: usize) -> Option<Rect> { self.nav.iter().find(|(j, _)| *j == i).map(|(_, r)| *r) }

    // ---------------- drawing ----------------

    /// The list in `area`'s left column, the page in the rest.
    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, area: Rect, text: f32, radius: f32, caret_on: bool) {
        p.fill(area, pal.page);
        let nav = Rect::new(area.x, area.y, NAV_W.min(area.w * 0.4), area.h);
        self.nav_area = nav;
        p.fill(Rect::new(nav.right() - 1.0, nav.y, 1.0, nav.h), pal.line);
        self.nav.clear();
        let clip = p.clip(nav);
        let top = nav.y + 10.0;
        let mut y = top - self.nav_scroll;
        for (i, t) in self.tabs.iter().enumerate() {
            if !t.header.is_empty() && t.header != "-" {
                y += 6.0;
                p.text(Face::Semibold, text - 2.0, nav.x + 16.0, y + NAV_HEAD / 2.0, &t.header.to_uppercase(), pal.muted, nav.w - 24.0);
                y += NAV_HEAD;
            } else if t.header == "-" {
                p.fill(Rect::new(nav.x + 12.0, y + 6.0, nav.w - 24.0, 1.0), pal.line);
                y += 13.0;
            }
            let r = Rect::new(nav.x + 6.0, y, nav.w - 12.0, NAV_ROW - 2.0);
            y += NAV_ROW;
            if r.bottom() < nav.y || r.y > nav.bottom() { continue; }
            if i == self.tab { p.rbox(r, radius, pal.on); } else if self.hover == Some(i) { p.rbox(r, radius, pal.hover); }
            let indent = if t.indent > 0 { 14.0 } else { 0.0 };
            p.text(Face::Ui, text, r.x + 10.0 + indent, r.cy(), &t.label, pal.text, r.w - 16.0 - indent);
            self.nav.push((i, r));
        }
        self.nav_content = y + self.nav_scroll - nav.y + 10.0;
        p.restore(clip);
        let page = Rect::new(nav.right(), area.y, (area.right() - nav.right()).max(0.0), area.h);
        self.form.draw(p, pal, page, caret_on);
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
        p.pending = Some((id, "typed".into()));
        assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::Redraw);
        assert!(p.pending.is_none());
        assert_eq!(p.rows[id as usize].text, "");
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
