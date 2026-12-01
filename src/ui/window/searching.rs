//! The title-row search's dropdown (mockup `mail-search-suggestions`: operator chips, People,
//! Recent searches, Advanced search) and the Filters panel (`mail-search-filters`), both built on
//! the query syntax `gsearch` already parses (`from:`, `has:attachment`, `is:unread`, `after:`...):
//! the panel only writes those terms into the search text, so no new search semantics.

use super::*;
use crate::gsearch;
use crate::search_history::{self, Suggestion};
use crate::search_ui;
use mdshared_ui::controls::field::Look as FieldLook;
use mdshared_ui::controls::{button, checkbox, ChoiceLook};

/// The dropdown's width (kit: a 520 flyout) and its rows (menu.rs ROW, PAD, SEP; `.mhead`).
const POP_W: f32 = 520.0;
const ROW: f32 = 32.0;
const PAD: f32 = 5.0;
const SEP: f32 = 9.0;
const HEAD: f32 = 26.0;
const LEAD: f32 = 30.0;
/// The operator chips the dropdown offers (typing them is the other way).
const CHIPS: [&str; 5] = ["from:", "to:", "has:attachment", "is:unread", "after:"];

/// What a dropdown row stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum PopItem {
    Chip(usize),
    /// A suggestion, by its place in `SearchUi::rows`.
    Sugg(usize),
    /// The cross on a recent search.
    Remove(usize),
    Advanced,
}

/// Where the dropdown was last drawn (hit tests and keys use it).
#[derive(Clone, Debug, Default)]
pub(super) struct PopGeo {
    pub rect: Rect,
    pub items: Vec<(PopItem, Rect)>,
    /// The rows the arrow keys visit, in order.
    pub nav: Vec<PopItem>,
}

/// A part of the Filters panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum PHit { From, Words, Date, Read(u8), Attach, Starred, Clear, Cancel, Search }

/// The Filters panel's state.
pub(super) struct Panel {
    from: FramedField,
    from_in: FieldInput,
    words: FramedField,
    words_in: FieldInput,
    /// 0 From, 1 Has the words.
    focus: Option<u8>,
    /// 0 any time (or `custom`), 1 past week, 2 past month, 3 past year.
    date: u8,
    custom_after: Option<String>,
    /// 0 any, 1 unread, 2 read.
    read: u8,
    attach: bool,
    starred: bool,
    /// The operators the panel leaves alone (`to:`, `subject:`, `before:`, `in:`), as typed.
    keep: Vec<String>,
    pub rect: Rect,
    geo: Vec<(PHit, Rect)>,
    hover: Option<PHit>,
    ring: bool,
}

/// What the search's dropdown and panel keep.
#[derive(Default)]
pub(super) struct SearchUi {
    /// Escape or a pick put the dropdown away until the field is used again.
    pub closed: bool,
    /// The highlighted row (an index into `PopGeo::nav`; -1 none).
    pub active: i32,
    rows: Vec<Suggestion>,
    rows_for: Option<String>,
    pub geo: Option<PopGeo>,
    /// A press landed on the dropdown: its release is the dropdown's too.
    swallow: bool,
    was_focused: bool,
    pub panel: Option<Panel>,
}

impl SearchUi {
    pub fn new() -> SearchUi { SearchUi { active: -1, ..Default::default() } }
    /// The rectangle of whatever is open (the popup layer).
    pub fn rect(&self) -> Option<Rect> {
        self.panel.as_ref().map(|p| p.rect).or_else(|| self.geo.as_ref().map(|g| g.rect))
    }
    pub fn panel_menu_open(&self) -> bool {
        self.panel.as_ref().is_some_and(|p| p.from_in.menu_open() || p.words_in.menu_open())
    }
    /// Sources changed under the rows (a recent search removed).
    fn stale(&mut self) { self.rows_for = None; }
}

fn quoted(v: &str) -> String { if v.contains(char::is_whitespace) { format!("\"{v}\"") } else { v.to_string() } }

impl Panel {
    /// The panel for the search text `raw`: its terms fill the controls.
    fn new(raw: &str) -> Panel {
        let p = gsearch::parse(raw);
        let mut from = FramedField::new().with_placeholder("Name or address");
        from.field_mut().set_text(p.mail.from.as_deref().unwrap_or(""));
        let mut words = FramedField::new().with_placeholder("Words in the message");
        words.field_mut().set_text(&p.text);
        let keep = gsearch::tokenize(raw).into_iter()
            .filter(|t| t.key.as_deref().is_some_and(|k| matches!(k, "to" | "subject" | "before" | "in" | "account")))
            .map(|t| t.original).collect();
        Panel {
            from, from_in: FieldInput::new(), words, words_in: FieldInput::new(), focus: Some(1),
            date: 0, custom_after: p.mail.after.clone(),
            read: match p.mail.unread { Some(true) => 1, Some(false) => 2, None => 0 },
            attach: p.mail.has_attachment == Some(true), starred: p.mail.starred == Some(true),
            keep, rect: Rect::default(), geo: Vec::new(), hover: None, ring: false,
        }
    }

    fn date_label(&self) -> String {
        match (self.date, &self.custom_after) {
            (1, _) => "Past week".into(), (2, _) => "Past month".into(), (3, _) => "Past year".into(),
            (_, Some(d)) => format!("After {d}"),
            _ => "Any time".into(),
        }
    }

    /// The search text the controls ask for (`now`: seconds since the epoch).
    fn query(&self, now: i64) -> String {
        let mut parts: Vec<String> = Vec::new();
        let words = self.words.text().trim();
        if !words.is_empty() { parts.push(words.to_string()); }
        let from = self.from.text().trim();
        if !from.is_empty() { parts.push(format!("from:{}", quoted(from))); }
        let days = match self.date { 1 => Some(7), 2 => Some(30), 3 => Some(365), _ => None };
        match (days, &self.custom_after) {
            (Some(d), _) => {
                if let Some(t) = chrono::DateTime::<chrono::Utc>::from_timestamp(now, 0) {
                    parts.push(format!("after:{}", (t.date_naive() - chrono::Duration::days(d)).format("%Y-%m-%d")));
                }
            }
            (None, Some(a)) => parts.push(format!("after:{a}")),
            _ => {}
        }
        match self.read { 1 => parts.push("is:unread".into()), 2 => parts.push("is:read".into()), _ => {} }
        if self.starred { parts.push("is:starred".into()); }
        if self.attach { parts.push("has:attachment".into()); }
        parts.extend(self.keep.iter().cloned());
        parts.join(" ")
    }

    fn clear(&mut self) {
        self.from.field_mut().set_text("");
        self.words.field_mut().set_text("");
        self.date = 0; self.custom_after = None; self.read = 0; self.attach = false; self.starred = false;
        self.keep.clear();
    }

    fn focused_field(&mut self) -> Option<(&mut FramedField, &mut FieldInput, Rect)> {
        let (hit, f, i) = match self.focus? { 0 => (PHit::From, &mut self.from, &mut self.from_in), _ => (PHit::Words, &mut self.words, &mut self.words_in) };
        let r = self.geo.iter().find(|(h, _)| *h == hit).map(|(_, r)| *r)?;
        Some((f, i, r))
    }

    fn at(&self, x: f32, y: f32) -> Option<PHit> {
        self.geo.iter().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h)
    }
}

impl Shell {
    // ---------------- the dropdown ----------------

    /// Whether the dropdown should be showing: the search has the keyboard, in the mail view.
    pub(super) fn pop_wanted(&self, cx: &Cx<'_, Msg>) -> bool {
        self.has_folders() && !self.signed_out() && self.view == RailItem::Mail && self.sx.panel.is_none() && !self.sx.closed
            && self.frame(cx).search.is_some() && self.focus.is_focused(Fid::Search) && (cx.focused() || self.background)
    }

    /// After every event: a search that just got the keyboard shows its dropdown again.
    pub(super) fn sx_after(&mut self, cx: &Cx<'_, Msg>) {
        let on = self.focus.is_focused(Fid::Search);
        if on && !self.sx.was_focused { self.sx.closed = false; self.sx.active = -1; }
        self.sx.was_focused = on;
        if !self.pop_wanted(cx) { self.sx.geo = None; }
    }

    fn refresh_rows(&mut self) {
        let text = self.search.text().to_string();
        if self.sx.rows_for.as_deref() == Some(text.as_str()) { return; }
        let mut cands = crate::contacts::people();
        cands.extend(mail::senders());
        self.sx.rows = search_ui::suggestions(&text, &cands);
        self.sx.rows_for = Some(text);
    }

    /// Draws the dropdown or the Filters panel (the popup layer, after the menus).
    pub(super) fn draw_search_pop(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame) {
        if self.sx.panel.is_some() { return self.draw_filters(cx, p, f); }
        self.sx.geo = None;
        let Some(field) = f.search.filter(|_| self.pop_wanted(cx)) else { return };
        self.refresh_rows();
        let (pal, m) = (self.col.pal, self.m);
        let (w, _) = cx.size();
        let left = field.x + 3.0;
        let top = field.bottom() + 3.0;
        let width = POP_W.min(w - left - 8.0);
        let (ix, iw) = (left + 1.0, width - 2.0);
        let mut items: Vec<(PopItem, Rect)> = Vec::new();
        let mut y = top + 1.0 + PAD;
        // the operator chips
        struct ChipAt { r: Rect, text: &'static str }
        let mut chips: Vec<ChipAt> = Vec::new();
        let mut x = ix + 12.0;
        y += 6.0;
        for (i, c) in CHIPS.iter().enumerate() {
            let cw = (p.measure(Face::Ui, 11.5, c) + 16.0 + 2.0).round();
            if x + cw > ix + iw - 12.0 && x > ix + 12.0 { x = ix + 12.0; y += 24.0; }
            let r = Rect::new(x, y, cw, 20.0);
            chips.push(ChipAt { r, text: c });
            items.push((PopItem::Chip(i), r));
            x += cw + 4.0;
        }
        y += 20.0 + 8.0;
        // the rows: people, then recent searches (the data lists recent first)
        let people: Vec<usize> = (0..self.sx.rows.len()).filter(|i| matches!(self.sx.rows[*i], Suggestion::Person { .. })).collect();
        let recent: Vec<usize> = (0..self.sx.rows.len()).filter(|i| matches!(self.sx.rows[*i], Suggestion::Recent(_))).collect();
        struct RowAt { item: PopItem, r: Rect, x_r: Option<Rect> }
        enum Layout { Sep(f32), Head(&'static str, f32), Row(RowAt) }
        let mut lay: Vec<Layout> = Vec::new();
        let mut nav: Vec<PopItem> = Vec::new();
        lay.push(Layout::Sep(y)); y += SEP;
        for (title, group) in [("People", &people), ("Recent searches", &recent)] {
            if group.is_empty() { continue; }
            lay.push(Layout::Head(title, y)); y += HEAD;
            for &i in group.iter() {
                let r = Rect::new(ix + PAD, y, iw - 2.0 * PAD, ROW);
                let x_r = matches!(self.sx.rows[i], Suggestion::Recent(_)).then(|| Rect::new(r.right() - 36.0, r.y, 36.0, ROW));
                lay.push(Layout::Row(RowAt { item: PopItem::Sugg(i), r, x_r }));
                nav.push(PopItem::Sugg(i));
                y += ROW;
            }
        }
        lay.push(Layout::Sep(y)); y += SEP;
        let adv = Rect::new(ix + PAD, y, iw - 2.0 * PAD, ROW);
        lay.push(Layout::Row(RowAt { item: PopItem::Advanced, r: adv, x_r: None }));
        nav.push(PopItem::Advanced);
        y += ROW + PAD + 1.0;
        let rect = Rect::new(left, top, width, y - top);
        // the card
        p.shadow(rect, 8.0, pal.dark);
        p.frame(rect, 8.0, pal.popup, pal.popup_line);
        for c in &chips {
            p.frame(c.r, 10.0, pal.page, pal.popup_line);
            p.text_center(Face::Ui, 11.5, c.r, c.text, pal.muted);
        }
        let hot = if self.sx.active >= 0 { nav.get(self.sx.active as usize).copied() } else { None };
        for l in &lay {
            match l {
                Layout::Sep(sy) => p.fill(Rect::new(ix, (sy + SEP / 2.0).floor(), iw, 1.0), pal.popup_line),
                Layout::Head(t, hy) => { p.text(Face::Semibold, m.text_label, ix + 14.0, hy + HEAD / 2.0, t, pal.muted, iw - 28.0); }
                Layout::Row(row) => {
                    let r = row.r;
                    if hot == Some(row.item) { p.rbox(r, 5.0, pal.hover); }
                    let lead = Rect::new(r.x, r.y, LEAD, r.h);
                    let (mut tx, cy) = (r.x + LEAD, r.cy());
                    let mut hint = String::new();
                    match row.item {
                        PopItem::Sugg(i) => match &self.sx.rows[i] {
                            Suggestion::Person { name, email } => {
                                let shown = if name.trim().is_empty() { email.as_str() } else { name.as_str() };
                                let letter = shown.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
                                mlist::draw_tile(p, &self.col, Rect::new(lead.cx() - 10.0, lead.cy() - 10.0, 20.0, 20.0), shown, &letter);
                                tx += p.text(Face::Ui, m.text, tx, cy, "Search mail from ", pal.text, 400.0);
                                p.text(Face::Semibold, m.text, tx, cy, shown, pal.text, r.right() - tx - 140.0);
                                if shown != email.as_str() { hint = email.clone(); }
                            }
                            Suggestion::Recent(q) => {
                                p.icon(icons::RECENT, 16.0, lead.cx(), lead.cy(), pal.muted);
                                p.text(Face::Ui, m.text, tx, cy, q, pal.text, r.right() - tx - 40.0);
                            }
                        },
                        _ => {
                            p.icon(icons::SLIDERS, 16.0, lead.cx(), lead.cy(), pal.muted);
                            p.text(Face::Ui, m.text, tx, cy, "Advanced search\u{2026}", pal.text, 300.0);
                            hint = "Ctrl+Shift+F".into();
                        }
                    }
                    if let Some(xr) = row.x_r {
                        let lit = xr.contains(self.pointer.0, self.pointer.1);
                        p.icon(icons::CROSS, 10.0, xr.right() - 18.0, xr.cy(), if lit { pal.text } else { pal.faint });
                        if let PopItem::Sugg(i) = row.item { items.push((PopItem::Remove(i), xr)); }
                    }
                    if !hint.is_empty() { p.text_right(Face::Ui, m.text_small, r.right() - 12.0, cy, &hint, pal.faint); }
                    // (the cross goes first in `items` so it wins the hit test over its row)
                    items.push((row.item, r));
                }
            }
        }
        // crosses before rows: the hit test takes the first match
        items.sort_by_key(|(i, _)| match i { PopItem::Remove(_) => 0, PopItem::Chip(_) => 1, _ => 2 });
        self.sx.geo = Some(PopGeo { rect, items, nav });
    }

    /// A press or release on the dropdown, a key for it.
    pub(super) fn sx_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        // Ctrl+Shift+F opens the panel from anywhere in the mail view
        if let Event::Key(k) = event {
            if matches!(k.name, Some(KeyName::Char(c)) if c.eq_ignore_ascii_case(&'f')) && k.mods.ctrl && k.mods.shift && !k.repeat
                && self.has_folders() && !self.signed_out() && self.view == RailItem::Mail && self.composer.is_none() && self.sx.panel.is_none() {
                self.open_filters(cx);
                return true;
            }
        }
        if self.sx.panel.is_some() { return self.panel_event(cx, event); }
        let Some(geo) = self.sx.geo.clone() else { return false };
        match event {
            Event::Key(k) => {
                let n = geo.nav.len() as i32;
                match &k.name {
                    Some(KeyName::Down) => { self.sx.active = search_ui::moved_active(self.sx.active, 1, n); }
                    Some(KeyName::Up) => { self.sx.active = search_ui::moved_active(self.sx.active, -1, n); }
                    Some(KeyName::Escape) => { self.sx.closed = true; self.sx.active = -1; }
                    Some(KeyName::Enter) => {
                        let item = if self.sx.active >= 0 { geo.nav.get(self.sx.active as usize).copied() } else { None };
                        match item {
                            Some(i) => self.pop_pick(cx, i),
                            // Enter on the text: the search runs and the dropdown goes
                            None => { self.sx.closed = true; return false; }
                        }
                    }
                    _ => return false,
                }
                cx.request_redraw_all();
                true
            }
            Event::PointerMove { x, y } => {
                if !geo.rect.contains(*x, *y) { return false; }
                if let Some((it, _)) = geo.items.iter().find(|(_, r)| r.contains(*x, *y)) {
                    let at = geo.nav.iter().position(|n| n == it);
                    self.sx.active = at.map_or(if matches!(it, PopItem::Remove(_)) { self.sx.active } else { -1 }, |a| a as i32);
                }
                cx.set_cursor(Cursor::Default);
                self.drop_hover(cx);
                cx.request_redraw_all();
                true
            }
            Event::Press { x, y, button: Button::Left, .. } if geo.rect.contains(*x, *y) => {
                self.sx.swallow = true;
                if let Some((it, _)) = geo.items.iter().find(|(_, r)| r.contains(*x, *y)) { self.pop_pick(cx, *it); }
                cx.request_redraw_all();
                true
            }
            Event::Release { x, y, .. } if self.sx.swallow && geo.rect.contains(*x, *y) => { self.sx.swallow = false; true }
            Event::Press { x, y, .. } if geo.rect.contains(*x, *y) => true,
            Event::Wheel { .. } if geo.rect.contains(self.pointer.0, self.pointer.1) => true,
            _ => false,
        }
    }

    /// A dropdown row chosen (a press, or Enter on the highlighted one).
    fn pop_pick(&mut self, cx: &mut Cx<'_, Msg>, item: PopItem) {
        match item {
            PopItem::Chip(i) => {
                let text = self.search.text().trim_end().to_string();
                let new = if text.is_empty() { CHIPS[i].to_string() } else { format!("{text} {}", CHIPS[i]) };
                self.search.field_mut().set_text(&new);
                self.sx.stale();
                // a whole term runs at once; a half one waits for its value
                if !CHIPS[i].ends_with(':') { self.run_search(cx, false); }
            }
            PopItem::Sugg(i) => {
                let Some(s) = self.sx.rows.get(i).cloned() else { return };
                let q = search_ui::suggestion_query(&s);
                self.search.field_mut().set_text(&q);
                self.sx.closed = true;
                self.sx.active = -1;
                self.run_search(cx, true);
            }
            PopItem::Remove(i) => {
                if let Some(Suggestion::Recent(q)) = self.sx.rows.get(i).cloned() {
                    if !self.demo { search_history::remove(&q); }
                    self.sx.rows.remove(i);
                    self.sx.stale();
                }
            }
            PopItem::Advanced => self.open_filters(cx),
        }
    }

    // ---------------- the Filters panel ----------------

    /// Opens the panel on the running search (or what is typed).
    pub(super) fn open_filters(&mut self, cx: &mut Cx<'_, Msg>) {
        let raw = self.searching.clone().unwrap_or_else(|| self.search.text().to_string());
        self.sx.panel = Some(Panel::new(&raw));
        self.sx.closed = true;
        self.sx.geo = None;
        self.focus.blur();
        cx.request_redraw_all();
    }

    pub(super) fn close_filters(&mut self, cx: &mut Cx<'_, Msg>) {
        self.sx.panel = None;
        cx.request_redraw_all();
    }

    fn apply_filters(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(panel) = self.sx.panel.take() else { return };
        let now = if self.demo { self.demo_now } else { chrono::Utc::now().timestamp() };
        let q = panel.query(now);
        self.search.field_mut().set_text(&q);
        self.run_search(cx, true);
        cx.request_redraw_all();
    }

    fn panel_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let btn = self.head_rect(list_head::HeadPart::Filters);
        let Some(panel) = self.sx.panel.as_mut() else { return false };
        match event {
            Event::PointerMove { x, y } => {
                let h = panel.at(*x, *y);
                if h != panel.hover { panel.hover = h; cx.request_redraw_all(); }
                // a drag inside a field goes on
                if let Some((f, i, r)) = panel.focused_field() { f.on_event(cx, i, r, true, event); }
                if panel.rect.contains(*x, *y) { self.drop_hover(cx); return true; }
                false
            }
            Event::Press { x, y, button, clicks } => {
                if !panel.rect.contains(*x, *y) {
                    // a press beside the panel closes it; on the Filters button that is its toggle
                    let on_btn = btn.is_some_and(|b| b.contains(*x, *y));
                    self.sx.panel = None;
                    cx.request_redraw_all();
                    return on_btn;
                }
                let hit = panel.at(*x, *y);
                if *button != Button::Left {
                    if matches!(hit, Some(PHit::From | PHit::Words)) {
                        let which = if hit == Some(PHit::From) { 0 } else { 1 };
                        panel.focus = Some(which);
                        if let Some((f, i, r)) = panel.focused_field() { f.on_event(cx, i, r, true, event); }
                    }
                    return true;
                }
                let _ = clicks;
                match hit {
                    Some(h @ (PHit::From | PHit::Words)) => {
                        panel.focus = Some(if h == PHit::From { 0 } else { 1 });
                        panel.ring = false;
                        if let Some((f, i, r)) = panel.focused_field() { f.on_event(cx, i, r, true, event); }
                    }
                    Some(PHit::Date) => { panel.date = (panel.date + 1) % 4; if panel.date > 0 { panel.custom_after = None; } }
                    Some(PHit::Read(n)) => panel.read = n,
                    Some(PHit::Attach) => panel.attach = !panel.attach,
                    Some(PHit::Starred) => panel.starred = !panel.starred,
                    Some(PHit::Clear) => panel.clear(),
                    Some(PHit::Cancel) => { self.sx.panel = None; }
                    Some(PHit::Search) => return { self.apply_filters(cx); true },
                    None => { panel.focus = None; }
                }
                cx.request_redraw_all();
                true
            }
            Event::Release { .. } => {
                if let Some((f, i, r)) = panel.focused_field() { f.on_event(cx, i, r, true, event); }
                true
            }
            Event::Text(_) | Event::Preedit(_) | Event::ImeEnabled | Event::ImeDisabled => {
                if let Some((f, i, r)) = panel.focused_field() { f.on_event(cx, i, r, true, event); cx.request_redraw_all(); }
                true
            }
            Event::Wheel { .. } => true,
            Event::Key(k) => {
                panel.ring = true;
                if let Some((f, i, r)) = panel.focused_field() {
                    let o = f.on_event(cx, i, r, true, event);
                    if o.taken() { cx.request_redraw_all(); return true; }
                }
                match &k.name {
                    Some(KeyName::Escape) => { self.sx.panel = None; }
                    Some(KeyName::Enter) if !k.repeat => return { self.apply_filters(cx); true },
                    Some(KeyName::Tab) => {
                        let order = [None, Some(0u8), Some(1u8)];
                        let at = order.iter().position(|o| *o == panel.focus).unwrap_or(0);
                        let n = if k.mods.shift { (at + order.len() - 1) % order.len() } else { (at + 1) % order.len() };
                        panel.focus = order[n];
                    }
                    _ => return true,
                }
                cx.request_redraw_all();
                true
            }
            _ => false,
        }
    }

    /// Draws the panel (kit `.flyout`: 16 padding, 12 between the parts) under the Filters button.
    fn draw_filters(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame) {
        let (pal, m) = (self.col.pal, self.m);
        let (w, h) = cx.size();
        let fp = self.sx.panel.as_ref().map(|k| (k.focus, k.ring)).unwrap_or((None, false));
        let pw = 360.0;
        let x = (f.list.right() + 26.0).min(w - pw - 8.0).max(8.0);
        let y = f.list.y + m.pane_head + 3.0;
        let ix = x + 1.0 + 16.0;
        let iw = pw - 2.0 - 32.0;
        let mut cy = y + 1.0 + 16.0;
        let mut geo: Vec<(PHit, Rect)> = Vec::new();
        let ph: f32 = 338.0;
        let rect = Rect::new(x, y, pw, ph.min(h - y - 8.0));
        p.shadow(rect, 8.0, pal.dark);
        p.frame(rect, 8.0, pal.popup, pal.popup_line);
        let Some(panel) = self.sx.panel.as_mut() else { return };
        let (px, py) = (self.pointer.0, self.pointer.1);
        let hover = panel.hover;
        // title and Clear
        p.text(Face::Semibold, 14.0, ix, cy + 10.0, "Filters", pal.text, 200.0);
        let cw = p.measure(Face::Ui, m.text_small, "Clear");
        let clear = Rect::new(ix + iw - cw, cy, cw, 20.0);
        p.text(Face::Ui, m.text_small, clear.x, clear.cy(), "Clear", pal.accent, cw + 1.0);
        if hover == Some(PHit::Clear) { p.fill(Rect::new(clear.x, clear.bottom() - 4.0, cw, 1.0), pal.accent); }
        geo.push((PHit::Clear, clear.inset(-4.0)));
        cy += 20.0 + 12.0;
        // the two text fields
        for (label, hit, which) in [("From", PHit::From, 0u8), ("Has the words", PHit::Words, 1u8)] {
            p.text(Face::Ui, m.text_small, ix, cy + 8.0, label, pal.muted, iw);
            let r = Rect::new(ix, cy + 20.0, iw, 28.0);
            geo.push((hit, r));
            let look = FieldLook { focused: fp.0 == Some(which), ..FieldLook::default() };
            let (ff, id) = if which == 0 { ("fp-from", &mut panel.from) } else { ("fp-words", &mut panel.words) };
            super::super::fieldstyle::draw_blinking(p, &pal, cx.anim(), ff, self.blink, r, id, look, fp.1);
            cy += 48.0 + 12.0;
        }
        // Date (a dropdown that steps through its choices) and Read (a segment)
        let col = (iw - 12.0) / 2.0;
        p.text(Face::Ui, m.text_small, ix, cy + 8.0, "Date", pal.muted, col);
        let d = Rect::new(ix, cy + 20.0, col, 28.0);
        geo.push((PHit::Date, d));
        p.frame(d, 6.0, if hover == Some(PHit::Date) { pal.hover } else { pal.field }, super::super::fieldstyle::rest_edge(&pal, false));
        p.text(Face::Ui, m.text, d.x + 10.0, d.cy(), &panel.date_label(), pal.text, d.w - 36.0);
        p.icon(icons::DOWN, 12.0, d.right() - 16.0, d.cy(), pal.muted);
        let rx = ix + col + 12.0;
        p.text(Face::Ui, m.text_small, rx, cy + 8.0, "Read", pal.muted, col);
        let sr = Rect::new(rx, cy + 20.0, col, 28.0);
        p.frame(sr, 6.0, pal.popup, pal.popup_line);
        let sw = (sr.w - 2.0) / 3.0;
        for (i, label) in ["Any", "Unread", "Read"].iter().enumerate() {
            let r = Rect::new(sr.x + 1.0 + i as f32 * sw, sr.y + 1.0, sw, sr.h - 2.0);
            geo.push((PHit::Read(i as u8), r));
            let on = panel.read == i as u8;
            if on { p.rbox(r, 5.0, pal.accent); } else if hover == Some(PHit::Read(i as u8)) { p.rbox(r, 5.0, pal.hover); }
            p.text_center(if on { Face::Semibold } else { Face::Ui }, m.text, r, label, if on { pal.on_accent } else { pal.text });
        }
        cy += 48.0 + 12.0;
        // the two choices
        for (label, hit, on) in [("Has attachment", PHit::Attach, panel.attach), ("Starred", PHit::Starred, panel.starred)] {
            let row = Rect::new(ix, cy, iw, 30.0);
            let r = checkbox::rect(p, row, label);
            geo.push((hit, r));
            let look = ChoiceLook { hovered: r.contains(px, py), ..ChoiceLook::default() };
            checkbox::draw(p, &pal, r, label, if on { checkbox::State::Checked } else { checkbox::State::Unchecked }, look);
            cy += 30.0 + 12.0;
        }
        // Cancel and Search
        let sw = button::width(p, "Search", button::Kind::Primary);
        let cw = button::width(p, "Cancel", button::Kind::Secondary);
        let search = Rect::new(ix + iw - sw, cy, sw, 28.0);
        let cancel = Rect::new(search.x - 8.0 - cw, cy, cw, 28.0);
        geo.push((PHit::Search, search));
        geo.push((PHit::Cancel, cancel));
        button::draw(p, &pal, cancel, "Cancel", button::Kind::Secondary, button::Look { hovered: cancel.contains(px, py), ..Default::default() });
        button::draw(p, &pal, search, "Search", button::Kind::Primary, button::Look { hovered: search.contains(px, py), ..Default::default() });
        panel.rect = rect;
        panel.geo = geo;
        let full = Rect::new(0.0, 0.0, w, h);
        panel.from_in.draw_menu(p, &pal, full);
        panel.words_in.draw_menu(p, &pal, full);
        if fp.0.is_some() && (cx.focused() || self.background) { cx.animating(rect); }
    }

    /// The panel's fields' timers (caret blink, double click).
    pub(super) fn panel_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> bool {
        let Some(panel) = self.sx.panel.as_mut() else { return false };
        let mut taken = false;
        for which in [0u8, 1u8] {
            let hit = if which == 0 { PHit::From } else { PHit::Words };
            let Some(r) = panel.geo.iter().find(|(h, _)| *h == hit).map(|(_, r)| *r) else { continue };
            let (f, i) = if which == 0 { (&mut panel.from, &mut panel.from_in) } else { (&mut panel.words, &mut panel.words_in) };
            if f.on_timer(cx, i, r, name).taken() { taken = true; }
        }
        taken
    }

    // ---------------- the results' chips ----------------

    /// The chips of the running search (operators typed or set in the panel).
    pub(super) fn result_chips(&self) -> Vec<search_ui::SearchChip> {
        match &self.searching { Some(t) => search_ui::chips(t, None), None => Vec::new() }
    }

    /// The height the chip row takes under the results' head (0 without chips).
    pub(super) fn chip_row_h(&self) -> f32 {
        if self.searching.is_some() && !self.result_chips().is_empty() { 28.0 } else { 0.0 }
    }

    /// A chip removed, or all of them: the search text without those terms, run again.
    pub(super) fn chip_removed(&mut self, cx: &mut Cx<'_, Msg>, part: list_head::HeadPart) {
        let Some(text) = self.searching.clone() else { return };
        let chips = self.result_chips();
        let new = match part {
            list_head::HeadPart::ClearAll => search_ui::without_all_operators(&text),
            list_head::HeadPart::Chip(i) => match chips.get(i as usize).and_then(|c| c.key.strip_prefix("q:").map(String::from)) {
                // "is:" holds unread and starred: a chip takes its own term out
                Some(op) if op == "is" => {
                    let label = chips[i as usize].label.clone();
                    let drop = |t: &gsearch::Token| t.key.as_deref() == Some("is") && match label.as_str() {
                        "Unread" => t.value.eq_ignore_ascii_case("unread"),
                        "Read" => t.value.eq_ignore_ascii_case("read"),
                        _ => matches!(t.value.to_lowercase().as_str(), "starred" | "flagged" | "unstarred"),
                    };
                    gsearch::tokenize(&text).into_iter().filter(|t| !drop(t)).map(|t| t.original).collect::<Vec<_>>().join(" ")
                }
                Some(op) => gsearch::without_operator(&text, &op),
                None => return,
            },
            _ => return,
        };
        self.search.field_mut().set_text(&new);
        self.run_search(cx, false);
    }

    /// The chip row, under the head: info chips with a cross, then "Clear all" from two.
    pub(super) fn draw_chip_row(&mut self, p: &mut Painter, row: Rect) {
        let chips = self.result_chips();
        if chips.is_empty() { return; }
        let (pal, m) = (self.col.pal, self.m);
        let (fill, ink) = if pal.dark { ([0x1b, 0x2a, 0x33], pal.accent) } else { ([0xee, 0xf5, 0xfc], pal.accent) };
        let line = mix(ink, fill, 0.45);
        let clip = p.clip(row);
        let mut x = row.x + 14.0;
        for (i, c) in chips.iter().enumerate() {
            let text = match (c.value.as_str(), c.label.as_str()) {
                ("", l) | ("Yes", l) => l.to_string(),
                (v, l) => format!("{l}: {v}"),
            };
            let tw = p.measure(Face::Ui, 11.5, &text);
            let w = (tw + 8.0 + 4.0 + 10.0 + 8.0 + 2.0).round();
            let r = Rect::new(x, row.y, w, 20.0);
            let part = list_head::HeadPart::Chip(i as u8);
            p.frame(r, 10.0, fill, line);
            p.text(Face::Ui, 11.5, r.x + 9.0, r.cy(), &text, ink, tw + 1.0);
            let lit = self.hover == Some(Target::ListHead(part));
            p.icon(icons::CROSS, 10.0, r.right() - 13.0, r.cy(), if lit { pal.text } else { ink });
            self.head_geo.push((part, r));
            x += w + 4.0;
        }
        if chips.len() >= 2 {
            let tw = p.measure(Face::Ui, m.text_small, "Clear all");
            let r = Rect::new(x + 2.0, row.y, tw, 20.0);
            let part = list_head::HeadPart::ClearAll;
            p.text(Face::Ui, m.text_small, r.x, r.cy(), "Clear all", pal.accent, tw + 1.0);
            if self.hover == Some(Target::ListHead(part)) { p.fill(Rect::new(r.x, r.cy() + 7.0, tw, 1.0), pal.accent); }
            self.head_geo.push((part, r.inset(-3.0)));
        }
        p.restore(clip);
    }
}
