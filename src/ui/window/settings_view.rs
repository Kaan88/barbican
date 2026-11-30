//! The window's side of the settings view (U8): opening and leaving it, its events, its drawing
//! and its automation commands. The page itself is `ui::settings_page`.

use super::*;
use crate::ui::settings_page::{Act, Page};

impl Shell {
    /// The rail's Settings: a fresh page (it reads the settings as they are now).
    pub(super) fn open_settings(&mut self) {
        let (store, account) = match &self.session {
            Session::Live { client, .. } => (!crate::automation::enabled(), settings::Account::from_client(Some(client))),
            Session::Demo { account } => (false, settings::Account {
                email: demo::accounts().get(*account).map(|a| a.email.clone()).unwrap_or_default(),
                server: "Demo".into(),
                auth: "None".into(),
            }),
            _ => (false, settings::Account::from_client(None)),
        };
        // what was typed on the page open before is kept
        self.leave_settings();
        let page = match self.settings_page.take() {
            // the same page as before, read again
            Some(old) => { let mut p = Page::new(store, account); p.open_id(old.tab_id()); p }
            None => Page::new(store, account),
        };
        self.settings_page = Some(page);
        self.view = RailItem::Settings;
        self.status.clear();
        self.focus.focus(Fid::Settings);
    }

    /// Leaving the view: what was typed is applied.
    pub(super) fn leave_settings(&mut self) {
        if let Some(p) = self.settings_page.as_mut() { let _ = p.flush(); }
    }

    fn settings_act(&mut self, cx: &mut Cx<'_, Msg>, a: Act) {
        match a {
            Act::None | Act::Unused => return,
            Act::Redraw => {}
            Act::Applied(key) => self.settings_applied(cx, &key),
            Act::Close => { self.leave_settings(); self.view = RailItem::Mail; }
            Act::Say(s) => self.status = s,
            Act::Button(key) => self.settings_button(cx, &key),
        }
        cx.request_redraw_all();
    }

    /// What the window read at start follows a saved change at once.
    fn settings_applied(&mut self, cx: &mut Cx<'_, Msg>, key: &str) {
        match key {
            "theme" => {
                self.theme = settings::str_pref("theme", "dark");
                self.system_dark = crate::platform::system_dark();
                self.set_theme(cx);
            }
            "density" => self.mlist.set_row_h(mail::row_height(&settings::Settings::load())),
            "mailLayout" => {
                // as the automation's `pane`: the reader closes, and opens again beside the list
                self.pane_off = settings::str_pref("mailLayout", "split") == "focus";
                self.reading = false;
                self.close_reader(cx);
                if !self.pane_off { self.selection_changed(cx); }
            }
            "toolbarPosition" => self.toolbar = ToolbarAt::from_setting(&settings::str_pref("toolbarPosition", "top")),
            _ => {}
        }
    }

    /// A row's button.
    fn settings_button(&mut self, cx: &mut Cx<'_, Msg>, key: &str) {
        match key {
            "signout" => { self.leave_settings(); self.sign_out(cx); }
            "a11y.reset" => {
                // Settings::set saves the prefs and returns before the assistant's config
                settings::with_live(|s| s.set(key, Value::Null, &mut crate::ai::Config::default()));
                if let Some(p) = self.settings_page.as_mut() { p.load(); }
                self.status = "Accessibility settings are back to their defaults.".into();
            }
            _ => {
                let label = self.settings_page.as_ref().and_then(|p| p.rows.iter().find(|r| r.key == key).map(|r| r.label.clone())).unwrap_or_else(|| key.to_string());
                self.status = format!("{label}: not built yet (U8).");
            }
        }
    }

    /// The settings view's events; false for what is not its own (the rail, the title row).
    pub(super) fn settings_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if self.view != RailItem::Settings || self.settings_page.is_none() { return false; }
        let content = self.frame(cx).content;
        let page = self.settings_page.as_mut().unwrap();
        let act = match *event {
            Event::PointerMove { x, y } => {
                if page.pointer_move(x, y) { cx.request_redraw(content); }
                return content.contains(x, y);
            }
            Event::Press { x, y, button: Button::Left, clicks } if content.contains(x, y) => {
                self.status.clear();
                self.focus.focus(Fid::Settings);
                self.focus.pointer_used();
                page.press(x, y, Mods::default(), clicks.min(3) as u8)
            }
            Event::Press { x, y, .. } if content.contains(x, y) => return true,
            Event::Release { x, y, button: Button::Left } => {
                let a = page.release(x, y);
                if a == Act::None && !content.contains(x, y) { return false; }
                a
            }
            Event::Wheel { dy, .. } if content.contains(self.pointer.0, self.pointer.1) => {
                if page.wheel(self.pointer.0, self.pointer.1, -dy) { cx.request_redraw(content); }
                return true;
            }
            // keys only while the keyboard is on the page (not on the rail, the tree or the search)
            Event::Key(ref k) if self.focus.focused() == Some(Fid::Settings) => {
                let Some(name) = k.name.clone() else { return false };
                // F6 and the window's own shortcuts are not the page's
                if matches!(name, KeyName::F(_)) { return false; }
                if name == KeyName::Escape && !self.status.is_empty() { self.status.clear(); cx.request_redraw_all(); return true; }
                page.key(&name, k.mods, k.text.as_deref())
            }
            Event::Text(ref t) if self.focus.focused() == Some(Fid::Settings) => {
                let Some(c) = t.chars().next() else { return true };
                page.key(&KeyName::Char(c), Mods::default(), Some(t))
            }
            _ => return false,
        };
        if act == Act::Unused { return false; }
        self.settings_act(cx, act);
        true
    }

    /// Draws the view in the content area.
    pub(super) fn draw_settings(&mut self, p: &mut Painter, f: &Frame) {
        let pal = self.col.pal;
        let m = self.m;
        if let Some(page) = self.settings_page.as_mut() { page.draw(p, &pal, f.content, m.text, m.radius, true); }
        // the status line, as over the mail
        if !self.status.is_empty() {
            let w = (p.measure(Face::Ui, m.text_small, &self.status) + 28.0).min(f.content.w - 24.0);
            let r = Rect::new((f.content.cx() - w / 2.0).round(), f.content.bottom() - 44.0, w, 30.0);
            p.shadow(r, 6.0, pal.dark);
            p.frame(r, 6.0, pal.popup, pal.line);
            p.text_center(Face::Ui, m.text_small, r, &self.status, pal.text);
        }
    }

    /// `settings [open|tab ID|tabs|rows|set N VALUE|press N|close]` for the automation channel.
    pub(super) fn settings_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        let (sub, arg) = rest.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
        if self.signed_out() { return "error signed out".into(); }
        if sub == "open" || self.settings_page.is_none() || self.view != RailItem::Settings {
            if sub != "open" && sub != "tab" { return "error the settings view is not open (settings open)".into(); }
            self.open_settings();
        }
        let page = self.settings_page.as_mut().unwrap();
        let out = match sub {
            "open" | "state" => json!({"tab": page.tab_id(), "store": page.store, "tabs": page.tabs.len(), "status": self.status}).to_string(),
            "tabs" => page.tabs.iter().map(|t| t.id.clone()).collect::<Vec<_>>().join(" "),
            "tab" => if page.open_id(arg) { format!("tab {}", page.tab_id()) } else { format!("error no page {arg}") },
            "rows" => page.rows.iter().enumerate().map(|(i, r)| format!("{i} {} {} {} {}", r.kind, if r.key.is_empty() { "-" } else { &r.key },
                match r.kind.as_str() { "toggle" => r.on.to_string(), "select" => r.options.get(r.index as usize).cloned().unwrap_or_default(), _ => r.text.clone() }, r.label)).collect::<Vec<_>>().join(" | "),
            // set N on|off|<choice index>|<text>: as the form would report it
            "set" => {
                let (n, v) = arg.split_once(' ').unwrap_or((arg, ""));
                let Some(r) = n.parse::<usize>().ok().and_then(|i| page.rows.get(i)).cloned() else { return "error no such row".into() };
                let value = match (r.kind.as_str(), v) {
                    ("toggle", "on") => mdshared_ui::settings::Value::Bool(true),
                    ("toggle", "off") => mdshared_ui::settings::Value::Bool(false),
                    ("select", i) => match i.parse() { Ok(i) => mdshared_ui::settings::Value::Choice(i), Err(_) => return "error a choice index".into() },
                    ("text" | "password", t) => mdshared_ui::settings::Value::Text(t.to_string()),
                    _ => return "error not a settable row".into(),
                };
                let a = page.apply(n.parse().unwrap_or(0), value);
                self.settings_act(cx, a);
                format!("ok {}", self.status)
            }
            // presses the row's control where it is drawn (after a frame)
            "press" => {
                let Some(i) = arg.parse::<usize>().ok() else { return "usage: settings press N".into() };
                let fi = page.rows.iter().take(i).filter(|r| crate::ui::settings_page::form_row(0, r).is_some()).count();
                let r = page.form.control_rect(fi);
                let a = page.press(r.cx(), r.cy(), Mods::default(), 1);
                let b = page.release(r.cx(), r.cy());
                self.settings_act(cx, a);
                self.settings_act(cx, b);
                format!("ok {}", self.status)
            }
            "nav" => {
                let Some(r) = arg.parse::<usize>().ok().and_then(|i| page.nav_rect(i)) else { return "error no such page (draw first)".into() };
                let a = page.press(r.cx(), r.cy(), Mods::default(), 1);
                self.settings_act(cx, a);
                format!("tab {}", self.settings_page.as_ref().map(|p| p.tab_id().to_string()).unwrap_or_default())
            }
            "close" => { self.settings_act(cx, Act::Close); "ok".into() }
            _ => "usage: settings open|state|tabs|tab ID|rows|set N VALUE|press N|nav N|close".into(),
        };
        cx.request_redraw_all();
        out
    }
}
