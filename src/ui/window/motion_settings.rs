//! Motion that belongs to Settings, to a theme change and to the pages' own content (the contact,
//! the Files folder or the Calendar date shown changing): the content pane cross-fading when
//! another page is chosen, the dropdown menu's fade as it opens and goes, the whole window
//! cross-fading when the theme changes colours, and the status line's presence. The timings and
//! curves are `ui/fx.rs`'s (the same `Slot`s, `VIEW_MS`/`POPUP_MS`/`LIST_MS`), the knobs, the
//! segments, the hover fills and the nav indicator are the toolkit's and `settings_page.rs`'s own
//! (`Form::draw_animated`, `fluent::MOVE`). Reduced motion (the animator's policy) begins nothing.
use super::*;
use crate::ui::fx::{self, Slot};
use mdshared_ui::anim::{fluent, pop};

/// The animator group of what Settings draws (the nav, the form, the status line).
pub(super) const SETTINGS_GROUP: &str = "settings";

pub(super) struct SettingsFx {
    /// The content pane, when another page is chosen.
    page: Slot,
    /// The page body, while a dropdown's menu opens or goes.
    menu: Slot,
    /// The whole window, when the theme's colours change.
    theme: Slot,
    /// A page's content, when what it shows changes (another contact, folder, date).
    content: Slot,
    content_key: Option<(RailItem, u64)>,
    /// The view shown and how far its pages are scrolled, as of the last frame.
    scroll: Option<(RailItem, bool, f32, f32)>,
    tab: Option<String>,
    menu_open: bool,
    colours: Option<[Rgb; 4]>,
    /// The status line's text while it shows or leaves.
    status: String,
}

impl SettingsFx {
    pub(super) fn new() -> SettingsFx {
        SettingsFx {
            page: Slot::new("fx-settings-page", fx::LIST_MS),
            menu: Slot::new("fx-settings-menu", fx::POPUP_MS),
            theme: Slot::new("fx-theme", fx::VIEW_MS),
            content: Slot::new("fx-page-content", fx::LIST_MS),
            content_key: None,
            scroll: None,
            tab: None,
            menu_open: false,
            colours: None,
            status: String::new(),
        }
    }
}

impl Shell {
    /// At the start of a frame (after `motion_begin`): what Settings or the theme changed.
    pub(super) fn settings_motion_begin(&mut self, cx: &mut Cx<'_, Msg>, p: &Painter, f: &Frame) {
        let (w, h) = cx.size();
        let pal = self.col.pal;
        let colours = [pal.page, pal.accent, pal.text, pal.title];
        let was = self.sfx.colours.replace(colours);
        // the whole window blends from the old colours to the new (a hard flip otherwise)
        if was.is_some_and(|c| c != colours) {
            self.sfx.theme.begin(cx.anim(), p, Rect::new(0.0, 0.0, w, h));
        }
        let on = self.view == RailItem::Settings && self.settings_page.is_some() && !self.signed_out();
        if on {
            let hc = cx.high_contrast();
            if self.settings_page.as_mut().is_some_and(|page| page.set_high_contrast(hc)) { cx.request_redraw(f.content); }
        }
        // a view change or a scroll makes new pixels: a running blend would ghost the old ones over them
        let now = (self.view, on, self.view_scroll());
        let was = self.sfx.scroll.replace((now.0, now.1, now.2.0, now.2.1));
        if was.is_some_and(|w| (w.0, w.1) != (now.0, now.1) || (w.2, w.3) != now.2) {
            let anim = cx.anim();
            for s in [&mut self.sfx.page, &mut self.sfx.menu, &mut self.sfx.content] { s.cancel(anim); }
        }
        self.content_motion_begin(cx, p, f);
        let (tab, open) = match self.settings_page.as_ref().filter(|_| on) {
            Some(page) => (Some(page.tab_id().to_string()), page.dropdown_open()),
            None => (None, false),
        };
        let was_tab = std::mem::replace(&mut self.sfx.tab, tab.clone());
        let was_open = std::mem::replace(&mut self.sfx.menu_open, open);
        let anim = cx.anim();
        // a page replacing a page; the view changing to or from Settings has the view fade
        if let (Some(a), Some(b)) = (was_tab, tab.as_ref()) {
            if a != *b { self.sfx.page.begin(anim, p, f.content); }
        }
        if on && was_open != open && !self.sfx.page.running() {
            self.sfx.menu.begin(anim, p, f.content);
        }
    }

    /// How far the page in view is scrolled (the lists, the grid, the settings page and its list).
    fn view_scroll(&self) -> (f32, f32) {
        match self.view {
            RailItem::Settings => self.settings_page.as_ref().map_or((0.0, 0.0), |p| p.scroll_key()),
            RailItem::Contacts => (self.contacts.page.as_ref().map_or(0.0, |c| c.scroll_key()), 0.0),
            RailItem::Files => (self.files.page.as_ref().map_or(0.0, |c| c.scroll_key()), 0.0),
            _ => (0.0, 0.0),
        }
    }

    /// What Contacts, Files and the Calendar show, as far as a change of it is a motion: the
    /// selected contact and its editor, the Files folder and layout, the Calendar's date. A change
    /// of the screen itself (or a load, which has its skeleton) begins nothing here.
    fn content_key(&self) -> Option<(RailItem, u64)> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        match self.view {
            RailItem::Contacts => {
                let c = self.contacts.page.as_ref().filter(|c| !c.loading && c.skel.is_none())?;
                (&c.sel, &c.group, match c.mode { crate::ui::contacts_page::Mode::View => 0u8, crate::ui::contacts_page::Mode::Edit(_) => 1, crate::ui::contacts_page::Mode::Import(_) => 2 }).hash(&mut h);
            }
            RailItem::Files => {
                let c = self.files.page.as_ref().filter(|c| !c.pick && !c.loading && c.skel.is_none())?;
                (&c.cwd, c.grid, c.details).hash(&mut h);
            }
            RailItem::Calendar => {
                let c = self.cal.page.as_ref().filter(|c| !c.loading && c.skel.is_none())?;
                c.anchor.hash(&mut h);
            }
            _ => return None,
        }
        Some((self.view, h.finish()))
    }

    fn content_motion_begin(&mut self, cx: &mut Cx<'_, Msg>, p: &Painter, f: &Frame) {
        let key = self.content_key();
        let was = std::mem::replace(&mut self.sfx.content_key, key);
        if let (Some(a), Some(b)) = (was, key) {
            if a.0 == b.0 && a.1 != b.1 { self.sfx.content.begin(cx.anim(), p, f.content); }
        }
    }

    /// After the content (with the other blends): the page and the menu.
    pub(super) fn settings_motion_content(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter) {
        let anim = cx.anim();
        let run: Vec<Rect> = [&mut self.sfx.page, &mut self.sfx.menu, &mut self.sfx.content].into_iter().filter_map(|s| s.finish(anim, p)).collect();
        for r in run { cx.animating(r); }
    }

    /// The end of the frame, over everything: the theme's blend.
    pub(super) fn settings_motion_end(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter) {
        if let Some(r) = self.sfx.theme.finish(cx.anim(), p) { cx.animating(r); }
    }

    /// Settings' own drawing wants frames while something of it moves: the content and the list.
    /// Its values are in the animator's `settings` group (see `settings_group`), so a toast or
    /// anything else moving in the window does not name these panes.
    pub(super) fn settings_animating(&self, cx: &mut Cx<'_, Msg>, f: &Frame) {
        let tag = mdshared_ui::anim::Id::new(SETTINGS_GROUP);
        if cx.anim().group_deadlines().iter().any(|&(g, _)| g == tag) { cx.animating(fx::union(f.side, f.content)); }
    }

    /// The status line over the page, fading and rising in (the shared popup feel: `POPUP_MS`
    /// is the cross-fade's, this is the animator's `ENTER`/`EXIT`) and going the same way.
    pub(super) fn draw_status_line(&mut self, p: &mut Painter, anim: &mut mdshared_ui::anim::Animator, content: Rect) {
        let (pal, m) = (self.col.pal, self.m);
        if !self.status.is_empty() { self.sfx.status = self.status.clone(); }
        let shown = !self.status.is_empty();
        let t = anim.presence("settings-status", shown, fluent::ENTER, fluent::EXIT);
        if t <= 0.0 || self.sfx.status.is_empty() { return; }
        let text = self.sfx.status.clone();
        let w = (p.measure(Face::Ui, m.text_small, &text) + 28.0).min(content.w - 24.0);
        let r = Rect::new((content.cx() - w / 2.0).round(), content.bottom() - 44.0, w, 30.0);
        let bounds = Rect::new(r.x - 12.0, r.y - 8.0, r.w + 24.0, r.h + 24.0);
        pop(p, bounds, t, (0.0, 6.0), |p| {
            p.shadow(r, 6.0, pal.dark);
            p.frame(r, 6.0, pal.popup, pal.line);
            p.text_center(Face::Ui, m.text_small, r, &text, pal.text);
        });
    }
}
