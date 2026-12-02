//! The message list pane: the rows of the open folder or search (`mail::list_rows`, the same
//! rows the server path and the demo fill), grouped under their date headings (Today,
//! Yesterday, a weekday, a month: `Mail::header`) on the toolkit's `sections`, whose headings
//! stick while their group scrolls. The selection is the toolkit's `select::Selection` over the
//! rows' positions (a heading is never selected); `sections` answers the geometry, the keys'
//! moves and the scrollbar.
//!
//! A rebuild (a page appended, a push, a mark) keeps the place: the row at the top of the view
//! and how far into it, and the selection, are held by message id across it. A new list (another
//! folder, a search) starts at the top with nothing selected.
//!
//! The drawing follows the approved mockups (mail-3pane, Regular density): the unread dot, the
//! avatar tile, the sender and time, the subject (both bold while unread) with the conversation's
//! size, the preview, and the attachment, star and tag marks.
use super::metrics::{Colours, Metrics};
use super::icons;
use crate::mail::Mail;
use mdshared_ui::gfx::{mix, Face, Painter, Rect, Rgb};
use mdshared_ui::keys::Mods;
use mdshared_ui::rows::Nav;
use mdshared_ui::sections::{Entry, Sections};
use mdshared_ui::select::Selection;
use mdshared_ui::theme::Palette;
use std::collections::HashMap;

/// How close to the end of the loaded rows the view may come before the next page is asked for.
pub const MORE_AHEAD: usize = 15;

/// A group of rows under one heading (none: a list with no date groups).
#[derive(Clone, Debug, PartialEq)]
struct Group {
    heading: Option<String>,
    first: usize,
    len: usize,
}

/// What a point in the list is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Row(usize),
    Heading(usize),
}

/// The key of a gap above the heading of a row's group (`HEAD` + the row's id).
pub const HEAD: &str = "\u{0}head:";

pub struct MessageList {
    pub rows: Vec<Mail>,
    sections: Sections,
    groups: Vec<Group>,
    /// Each row's index in `sections`.
    entry_of_row: Vec<usize>,
    pub sel: Selection,
    /// The row whose tick the last hit test landed on (the next click toggles it).
    tick_at: std::cell::Cell<Option<usize>>,
    /// A ticked row pressed on its tick: it leaves the selection on release (`release_tick`).
    untick: Option<usize>,
    row_h: f32,
    head_h: f32,
    /// Gaps left by rows that were just removed (archive, delete), as the row below the gap and
    /// the gap's height now; they close as the list animates (`set_gaps`).
    gaps: Vec<(String, f32)>,
    /// Set by `replace` (another list was put in); the motion code takes it (`take_replaced`).
    replaced: bool,
    /// `gaps` resolved to entries.
    gap_px: HashMap<usize, f32>,
    /// The heading text of a group that went with its rows, by the `HEAD` gap key it left: drawn as
    /// the sticky heading until that gap has closed (`set_ghosts`).
    ghosts: Vec<(String, String)>,
}

impl MessageList {
    pub fn new(row_h: f32, head_h: f32) -> MessageList {
        MessageList {
            rows: Vec::new(),
            sections: Sections::new(0.0, row_h),
            groups: Vec::new(),
            entry_of_row: Vec::new(),
            sel: Selection::new(),
            tick_at: std::cell::Cell::new(None),
            untick: None,
            row_h,
            head_h,
            gaps: Vec::new(),
            replaced: false,
            gap_px: HashMap::new(),
            ghosts: Vec::new(),
        }
    }

    /// Lays out the gaps under the rows they sit above: each gap is extra height on its row's
    /// entry, kept at the top of it (`row_box`), so the rows below sit lower by the gap and
    /// drawing and hit-testing move together.
    pub fn set_gaps(&mut self, gaps: Vec<(String, f32)>) {
        self.gaps = gaps;
        self.apply_gaps();
    }

    /// The headings of groups that went with their rows, by the `HEAD` gap key each left; one is
    /// drawn as the sticky heading while the view's top is inside that gap.
    pub fn set_ghosts(&mut self, ghosts: Vec<(String, String)>) { self.ghosts = ghosts; }

    fn apply_gaps(&mut self) {
        for e in self.gap_px.keys().copied().collect::<Vec<_>>() { if e < self.sections.len() { let base = self.base_h(e); self.sections.set_height(e, base); } }
        self.gap_px.clear();
        for (key, px) in &self.gaps {
            let (id, head) = match key.strip_prefix(HEAD) { Some(id) => (id, true), None => (key.as_str(), false) };
            let Some(r) = self.rows.iter().position(|r| r.id == id) else { continue };
            let mut e = self.entry_of_row[r];
            // above the heading of the row's group, when the row is the first under it
            if head && e > 0 && matches!(self.sections.entry(e - 1), Some(Entry::Heading(_))) { e -= 1; }
            if *px > 0.0 {
                let base = self.base_h(e);
                let total = { let g = self.gap_px.entry(e).or_insert(0.0); *g += *px; *g };
                self.sections.set_height(e, base + total);
            }
        }
    }

    /// An entry's height without a gap: a heading's, or a row's.
    fn base_h(&self, e: usize) -> f32 {
        if matches!(self.sections.entry(e), Some(Entry::Heading(_))) { self.head_h } else { self.row_h }
    }

    /// The date heading each row sits under.
    pub fn row_heads(&self) -> Vec<Option<String>> {
        self.groups.iter().flat_map(|g| std::iter::repeat_n(g.heading.clone(), g.len)).collect()
    }

    pub fn head_h(&self) -> f32 { self.head_h }

    /// Whether a gap is open.
    pub fn has_gaps(&self) -> bool { !self.gaps.is_empty() }

    /// Whether `replace` ran since the last call (another list, not rows taken out of this one).
    pub fn take_replaced(&mut self) -> bool { std::mem::take(&mut self.replaced) }

    /// Entry `e`'s box in `area`: its slot without the gap above it.
    fn row_box(&self, area: Rect, e: usize) -> Rect {
        let r = self.sections.rect(area, e);
        match self.gap_px.get(&e) { Some(&g) => Rect::new(r.x, r.y + g, r.w, (r.h - g).max(0.0)), None => r }
    }

    pub fn row_h(&self) -> f32 { self.row_h }

    /// The list's rows are another list's now (a folder, a search): at the top, nothing
    /// selected.
    pub fn replace(&mut self, rows: Vec<Mail>) {
        self.replaced = true;
        self.sel.reset();
        self.sections.scroll = 0.0;
        self.layout(rows);
    }

    /// The same list, rebuilt (a page appended, a reload, a mark): the row at the top and the
    /// selection stay on their messages.
    pub fn rebuild(&mut self, rows: Vec<Mail>) {
        // the place: the first row at or below the top of the view, and its distance from it
        let place = self.top_row().map(|r| {
            let e = self.entry_of_row[r];
            (self.rows[r].id.clone(), self.sections.clamp_scroll(self.sections.scroll) - self.sections.top(e))
        });
        let old_ids: Vec<String> = self.rows.iter().map(|r| r.id.clone()).collect();
        self.layout(rows);
        let new_of: HashMap<&str, usize> = self.rows.iter().enumerate().map(|(i, r)| (r.id.as_str(), i)).collect();
        self.sel.remap(|i| old_ids.get(i).and_then(|id| new_of.get(id.as_str()).copied()));
        if let Some((id, off)) = place {
            if let Some(&r) = new_of.get(id.as_str()) {
                let to = self.sections.top(self.entry_of_row[r]) + off;
                self.sections.scroll = self.sections.clamp_scroll(to);
            }
        }
    }

    /// A page was added after the rows there are: `add` appends it to the rows (taken, not
    /// copied). False, with the rows as they were: they were not what `add` expected, and the
    /// caller rebuilds from the whole list. The rows already there keep their places, so the
    /// selection and the scroll need no remapping.
    pub fn append_with(&mut self, add: impl FnOnce(&mut Vec<Mail>) -> bool) -> bool {
        let mut rows = std::mem::take(&mut self.rows);
        let before = rows.len();
        let ok = add(&mut rows);
        if !ok || rows.len() < before { rows.truncate(before); self.rows = rows; return false; }
        self.layout(rows);
        true
    }

    /// A new density's row height (Settings > Appearance): the rows laid out again.
    pub fn set_row_h(&mut self, h: f32) {
        if h == self.row_h { return; }
        self.row_h = h;
        let rows = std::mem::take(&mut self.rows);
        self.layout(rows);
    }

    /// Groups `rows` under their headings and lays them out (the scroll is kept as a number).
    fn layout(&mut self, rows: Vec<Mail>) {
        let scroll = self.sections.scroll;
        let view = self.sections.view;
        self.groups = group(&rows);
        self.sections = Sections::new(view, self.row_h);
        self.entry_of_row = Vec::with_capacity(rows.len());
        let mut at = 0;
        for g in &self.groups {
            self.sections.add_group(g.len, g.heading.as_ref().map(|_| self.head_h));
            if g.heading.is_some() { at += 1; }
            for _ in 0..g.len { self.entry_of_row.push(at); at += 1; }
        }
        // every row is one height (the density's): measured as such, so nothing moves later
        for &e in &self.entry_of_row { self.sections.set_height(e, self.row_h); }
        self.rows = rows;
        self.gap_px.clear();
        self.apply_gaps();
        self.sections.scroll = self.sections.clamp_scroll(scroll);
    }

    /// The viewport's height (every frame and after a resize).
    pub fn set_view(&mut self, h: f32) {
        self.sections.view = h.max(0.0);
        self.sections.scroll = self.sections.clamp_scroll(self.sections.scroll);
    }

    pub fn scroll(&self) -> f64 { self.sections.clamp_scroll(self.sections.scroll) }

    /// Moves the view by `dy` px (a wheel's positive `dy` scrolls up). True when it moved.
    pub fn scroll_by(&mut self, dy: f32) -> bool {
        let before = self.scroll();
        self.sections.scroll = self.sections.clamp_scroll(before - f64::from(dy));
        self.scroll() != before
    }

    pub fn set_scroll(&mut self, to: f64) { self.sections.scroll = self.sections.clamp_scroll(to); }

    fn row_of_entry(&self, e: usize) -> Option<usize> {
        match self.sections.entry(e)? {
            Entry::Row { group, row } => Some(self.groups.get(group)?.first + row),
            Entry::Heading(_) => None,
        }
    }

    /// The first row at or below the top of the view.
    fn top_row(&self) -> Option<usize> {
        let a = self.sections.anchor()?;
        (a.entry..self.sections.len()).find_map(|e| self.row_of_entry(e))
    }

    /// The sticky heading in `area`: what it shows and its box (`sticky_at`). None when sticking is off.
    fn sticky(&self, area: Rect) -> Option<(Stuck, Rect)> {
        if !self.sections.sticky_headings { return None; }
        let flows: Vec<(usize, f64)> = (0..self.groups.len())
            .filter_map(|g| {
                let e = self.sections.index(Entry::Heading(g))?;
                Some((g, self.sections.top(e) + f64::from(self.gap_px.get(&e).copied().unwrap_or(0.0))))
            })
            .collect();
        // the open gaps of removed headings: from the gap's top to where the heading below it is drawn
        let ghosts: Vec<(f64, f64)> = self.ghosts.iter().map(|(key, _)| {
            let id = key.strip_prefix(HEAD).unwrap_or(key);
            let e = self.rows.iter().position(|r| r.id == id).map(|r| self.entry_of_row[r]).map(|e| if e > 0 && matches!(self.sections.entry(e - 1), Some(Entry::Heading(_))) { e - 1 } else { e });
            match e { Some(e) => { let top = self.sections.top(e); (top, top + f64::from(self.gap_px.get(&e).copied().unwrap_or(0.0))) } None => (0.0, 0.0) }
        }).collect();
        sticky_at(area, self.sections.clamp_scroll(self.sections.scroll), self.head_h, &flows, &ghosts)
    }

    /// What is under `(x, y)` in the list's `area`.
    pub fn hit(&self, area: Rect, x: f32, y: f32) -> Option<Hit> {
        self.tick_at.set(None);
        if !area.contains(x, y) { return None; }
        // what is drawn: the sticky heading, else the entry whose box (without its gap) holds the point
        if let Some((g, r)) = self.sticky(area) {
            if r.contains(x, y) { return match g { Stuck::Group(g) => Some(Hit::Heading(g)), Stuck::Ghost(_) => None }; }
        }
        let e = self.sections.visible().into_iter().find(|&e| self.row_box(area, e).contains(x, y))?;
        match self.sections.entry(e)? {
            Entry::Heading(g) => Some(Hit::Heading(g)),
            Entry::Row { .. } => {
                let r = self.row_of_entry(e)?;
                // on a shown tick: the click that follows toggles the row (see `click`)
                if self.selected_count() > 1 && { let t = tick_rect(self.row_box(area, e)); Rect::new(t.x - 4.0, t.y - 4.0, t.w + 8.0, t.h + 8.0).contains(x, y) } { self.tick_at.set(Some(r)); }
                Some(Hit::Row(r))
            }
        }
    }

    /// Where row `r` is drawn in `area` (on screen or not).
    pub fn row_rect(&self, area: Rect, r: usize) -> Option<Rect> {
        self.entry_of_row.get(r).map(|&e| self.row_box(area, e))
    }

    /// The rows the view shows, first to last.
    pub fn visible_rows(&self) -> Vec<usize> {
        self.sections.visible().into_iter().filter_map(|e| self.row_of_entry(e)).collect()
    }

    /// The view has come within `MORE_AHEAD` rows of the end of what is loaded.
    pub fn near_end(&self) -> bool {
        let last = self.visible_rows().last().copied();
        !self.rows.is_empty() && last.is_some_and(|l| l + MORE_AHEAD >= self.rows.len())
    }

    /// Scrolls so row `r` shows whole (under its sticky heading).
    pub fn reveal(&mut self, r: usize) {
        if let Some(&e) = self.entry_of_row.get(r) { self.sections.scroll = self.sections.reveal(e); }
    }

    /// Where a key moves the cursor, as a row.
    pub fn nav(&self, nav: Nav) -> Option<usize> {
        let cursor = self.sel.cursor().and_then(|r| self.entry_of_row.get(r).copied());
        self.sections.nav(cursor, nav).and_then(|e| self.row_of_entry(e))
    }

    /// A key moved the cursor: the row is selected (with Shift, the run from the anchor) and
    /// shown. Answers the row.
    pub fn key(&mut self, nav: Nav, extend: bool) -> Option<usize> {
        let r = self.nav(nav)?;
        self.sel.move_to(r, extend);
        self.reveal(r);
        Some(r)
    }

    /// A click on row `r` with these modifiers: alone, Ctrl adds or removes, Shift a run.
    pub fn click(&mut self, r: usize, mods: Mods) {
        // a plain press on a row's tick adds that row (as Ctrl+click); on a ticked row it waits for
        // the release (`release_tick`), so a drag that starts there keeps the row
        let tick = self.tick_at.take() == Some(r) && !mods.shift && !mods.ctrl;
        if tick && self.sel.contains(r) { self.untick = Some(r); return; }
        let mods = if tick { Mods { ctrl: true, ..mods } } else { mods };
        if r < self.rows.len() { self.sel.click(r, mods); }
    }

    /// The release after a press on a ticked row's tick: still on that tick (no drag away), the row
    /// leaves the selection. True when the selection changed.
    pub fn release_tick(&mut self, area: Rect, x: f32, y: f32) -> bool {
        let Some(r) = self.untick.take() else { return false };
        let on = self.row_rect(area, r).is_some_and(|rr| { let t = tick_rect(rr); Rect::new(t.x - 4.0, t.y - 4.0, t.w + 8.0, t.h + 8.0).contains(x, y) });
        if on && self.sel.contains(r) { self.sel.click(r, Mods { ctrl: true, ..Mods::default() }); }
        on
    }

    /// Whether the press now on row `r` is on its tick (the click acts on the tick, not the row).
    pub fn tick_armed(&self, r: usize) -> bool { self.tick_at.get() == Some(r) }

    /// A press that is not a left click (the context menu): the tick under it means nothing.
    pub fn forget_tick(&self) { self.tick_at.set(None); }

    pub fn select_all(&mut self) { self.sel.select_all(self.rows.len()); }

    /// The one selected row's message (what the reader opens).
    pub fn single(&self) -> Option<&Mail> { self.sel.single().and_then(|r| self.rows.get(r)) }

    pub fn selected_count(&self) -> usize { self.sel.len() }

    pub fn index_of(&self, id: &str) -> Option<usize> { self.rows.iter().position(|r| r.id == id) }

    /// Selects the row of message `id` alone and shows it.
    pub fn select_id(&mut self, id: &str) -> bool {
        let Some(r) = self.index_of(id) else { return false };
        self.sel.select_only(r);
        self.reveal(r);
        true
    }

    /// The groups as laid out: the heading (none without date groups) and the rows under it.
    pub fn shape(&self) -> Vec<(Option<String>, usize)> {
        self.groups.iter().map(|g| (g.heading.clone(), g.len)).collect()
    }

    /// The headings as laid out (for the automation channel): text and number of rows.
    pub fn headings(&self) -> Vec<(String, usize)> {
        self.groups.iter().filter_map(|g| g.heading.clone().map(|h| (h, g.len))).collect()
    }

    pub fn thumb(&self, area: Rect) -> Option<(Rect, Rect)> { self.sections.thumb(area) }
}

/// The rows' groups: a new group at every row with a heading. Rows before the first heading
/// (none when date groups are off) form one group without one.
fn group(rows: &[Mail]) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        if !r.header.is_empty() || out.is_empty() {
            out.push(Group { heading: (!r.header.is_empty()).then(|| r.header.clone()), first: i, len: 0 });
        }
        if let Some(g) = out.last_mut() { g.len += 1; }
    }
    out
}

// ---------------- drawing ----------------

/// How the list is drawn just now, from the window's state.
pub struct Look {
    /// The row under the pointer and whether it is pressed.
    pub hover: Option<usize>,
    pub pressed: bool,
    /// The list has the keyboard (the cursor row gets a ring when the keyboard was used last).
    pub ring: bool,
}

fn col(c: crate::ui_types::Color) -> Rgb { [c.red(), c.green(), c.blue()] }

/// A rounded avatar tile with the sender's letters, as the mockups draw it.
pub fn draw_tile(p: &mut Painter, cols: &Colours, r: Rect, name: &str, letters: &str) {
    p.rbox(r, (r.w * 0.23).round(), cols.tile(name));
    let size = (r.w * 0.47).round().max(10.0);
    p.text_center(Face::Semibold, size, r, letters, [255, 255, 255]);
}

/// Draws the rows the view shows in `area`, the sticky heading over them and the scrollbar.
pub fn draw(p: &mut Painter, cols: &Colours, m: &Metrics, area: Rect, list: &mut MessageList, look: &Look, pointer_in: bool) {
    let pal = cols.pal;
    list.set_view(area.h);
    let clip = p.clip(area);
    p.fill(area, pal.page);
    // the rows show their ticks while more than one is selected
    let multi = list.selected_count() > 1;
    for e in list.sections.visible() {
        let r = list.row_box(area, e);
        match list.sections.entry(e) {
            Some(Entry::Heading(g)) => draw_heading(p, &pal, m, r, list.groups.get(g).and_then(|g| g.heading.as_deref()).unwrap_or("")),
            Some(Entry::Row { .. }) => {
                let Some(i) = list.row_of_entry(e) else { continue };
                let selected = list.sel.contains(i);
                let hot = look.hover == Some(i);
                let cursor = look.ring && list.sel.cursor() == Some(i);
                let st = RowState { selected, hot, pressed: hot && look.pressed, cursor, ticks: multi };
                draw_row(p, cols, m, r, &list.rows[i], st);
            }
            None => {}
        }
    }
    if let Some((g, r)) = list.sticky(area) {
        let text = match g { Stuck::Group(g) => list.groups.get(g).and_then(|g| g.heading.clone()).unwrap_or_default(), Stuck::Ghost(k) => list.ghosts[k].1.clone() };
        draw_heading(p, &pal, m, r, &text);
    }
    p.restore(clip);
    if let Some((track, thumb)) = list.thumb(Rect::new(area.right() - 8.0, area.y, 8.0, area.h)) {
        mdshared_ui::scroll::draw_scrollbar(p, &pal, track, thumb, pointer_in);
    }
}

/// The sticky heading for scroll offset `s`: which group's and where it is drawn, at the heading's
/// own height `head_h`. `flows` are the headings' in-flow tops (after any gap above them) in group
/// order. The group is the last whose heading is above the top; a gap above a heading belongs to the
/// group that lost the row, so while `s` is inside it that group's heading stays. The next heading
/// pushes it up from where that heading is drawn, not from its slot's top.
fn sticky_at(area: Rect, s: f64, head_h: f32, flows: &[(usize, f64)], ghosts: &[(f64, f64)]) -> Option<(Stuck, Rect)> {
    // inside the gap of a heading that went with its rows: that removed heading stays until the gap
    // has closed, pushed up like any heading by the one now drawn below it
    if let Some(k) = ghosts.iter().position(|&(top, flow)| top < s && s < flow) {
        let push = ((ghosts[k].1 - s) as f32 - head_h).min(0.0);
        return Some((Stuck::Ghost(k), Rect::new(area.x, area.y + push, area.w, head_h)));
    }
    let i = flows.iter().rposition(|&(_, top)| top < s)?;
    let push = match flows.get(i + 1) { Some(&(_, next)) => ((next - s) as f32 - head_h).min(0.0), None => 0.0 };
    Some((Stuck::Group(flows[i].0), Rect::new(area.x, area.y + push, area.w, head_h)))
}

/// What the sticky heading shows: a group's heading, or a removed one (`MessageList::ghosts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stuck { Group(usize), Ghost(usize) }

pub(super) fn draw_heading(p: &mut Painter, pal: &Palette, m: &Metrics, r: Rect, text: &str) {
    p.fill(r, pal.page);
    p.text(Face::Semibold, m.text_label, r.x + 16.0, r.cy() - 1.0, text, pal.muted, r.w - 32.0);
}

/// How a row is drawn: selected, under the pointer (pressed), the keyboard's, and whether the
/// rows show their ticks (more than one selected).
#[derive(Clone, Copy, Debug, Default)]
struct RowState { selected: bool, hot: bool, pressed: bool, cursor: bool, ticks: bool }

/// A row as the kit's `.mrow`: a box inset 6 at the sides with a 2 px gap under it, padding 9
/// (13 relaxed), a 32 px avatar (40 relaxed) and three 19 px lines; below 40 px the one-line
/// `.mrow.dense` (`.xdense` at 12 px): sender column, subject, preview, marks, time.
fn draw_row(p: &mut Painter, cols: &Colours, m: &Metrics, r: Rect, row: &Mail, st: RowState) {
    let pal = cols.pal;
    let geo = super::skeleton::row_geo(r, m);
    let (dense, b) = (geo.dense, geo.b);
    // while the rows show ticks the tick says which are selected (kit: no .on fill then)
    let on = st.selected && !st.ticks;
    if on {
        p.rbox(b, m.radius, pal.on);
        let inset = if dense { (b.h / 2.0 - 6.0).max(4.0) } else { 10.0 };
        p.rbox(Rect::new(b.x, b.y + inset, 3.0, b.h - 2.0 * inset), 1.5, pal.accent);
    } else if st.hot {
        p.rbox(b, m.radius, if st.pressed { pal.press } else { pal.hover });
    } else if row.row_tint.alpha() > 0 {
        p.rbox(b, m.radius, mix(pal.page, col(row.row_tint), row.row_tint.alpha() as f32 / 255.0));
    }
    if st.cursor { mdshared_ui::focus::draw_ring(p, &pal, b, m.radius); }
    // the unread dot, left 4 at the middle of the row (the open row keeps it too)
    if row.unread { p.rbox(Rect::new(b.x + 4.0, b.cy() - 3.0, 6.0, 6.0), 3.0, pal.accent); }
    let strong = if row.unread { Face::Semibold } else { Face::Ui };
    let sender = if row.draft { format!("Draft \u{b7} {}", row.sender) } else { row.sender.clone() };
    let sender_c = if row.draft { pal.danger } else { pal.text };
    let right = geo.right;
    if dense {
        let size = if r.h < 30.0 { m.text_small } else { m.text };
        let y = b.cy();
        let x = if st.ticks { draw_tick(p, &pal, tick_rect(r), st.selected); tick_rect(r).right() + 10.0 } else { b.x + 14.0 };
        let tw = p.text_right(Face::Ui, m.text_small, right, y, &row.time, pal.muted);
        // the kit's `.mrow.dense` is a flex row with a 12 px gap: the clip, the star and the time sit 12 apart
        let mx = marks(p, &pal, row, right - tw - 12.0, y, 25.0);
        // the sender column is 160 px (`.mrow.dense .from`) whatever the marks and the time take, so the
        // subjects line up; the subject is what gives way (the kit's flex shrink)
        let col_w = 160.0_f32.min((mx - x - 12.0).max(0.0));
        p.text(strong, size, x, y, &sender, sender_c, col_w);
        let sx = x + col_w + 12.0;
        let room = (mx - sx).max(0.0);
        if room > 0.0 {
            let sw = p.text(strong, size, sx, y, &row.subject, pal.text, room.min(((b.w - 26.0) * 0.48).max(80.0)));
            let px = sx + sw + 12.0;
            if mx - px > 40.0 { p.text(Face::Ui, size, px, y, &row.preview, pal.muted, mx - px); }
        }
        return;
    }
    let [y1, y2, y3] = geo.lines;
    let x = if st.ticks {
        // the tick in place of the avatar (kit .tick: 16 px, top 8)
        let t = tick_rect(r);
        draw_tick(p, &pal, t, st.selected);
        t.right() + 12.0
    } else {
        let av = geo.avatar;
        // the letters of the first two words, as the reader and the switcher draw them
        draw_tile(p, cols, av, &row.sender, &super::reader_pane::initials(&row.sender));
        geo.text_x
    };
    // line 1: sender, the marks, the time
    let tw = p.text_right(Face::Ui, m.text_small, right, y1, &row.time, pal.muted);
    let mx = marks(p, &pal, row, right - tw - 6.0, y1, 19.0);
    p.text(strong, m.text, x, y1, &sender, sender_c, mx - x - 4.0);
    // line 2: subject and the conversation's size
    let mut sx = right;
    if row.threads > 1 {
        let n = row.threads.to_string();
        let w = (p.measure(Face::Ui, m.text_label, &n) + 10.0).max(18.0);
        let pill = Rect::new(right - w, y2 - 8.0, w, 16.0);
        p.frame(pill, 8.0, pal.page, pal.line);
        p.text_center(Face::Ui, m.text_label, pill, &n, pal.muted);
        sx = pill.x - 6.0;
    }
    p.text(strong, m.text, x, y2, &row.subject, pal.text, sx - x);
    // line 3: preview and the tags as chips (kit .chip: 20 px, radius 10, a 7 px dot and the name)
    let mut px = right;
    for (c, name) in row.tags.iter().zip(&row.tag_names).take(3).rev() {
        let tw = p.measure(Face::Ui, 11.5, name).min(90.0);
        let w = 8.0 + 7.0 + 5.0 + tw + 8.0;
        if px - w < x + 60.0 { break; }
        let chip = Rect::new(px - w, y3 - 10.0, w, 20.0);
        p.frame(chip, 10.0, pal.hover, pal.line);
        p.rbox(Rect::new(chip.x + 8.0, chip.cy() - 3.5, 7.0, 7.0), 3.5, col(*c));
        p.text(Face::Ui, 11.5, chip.x + 20.0, chip.cy(), name, pal.muted, tw);
        px = chip.x - 6.0;
    }
    if !row.code.is_empty() {
        let w = p.measure(Face::Semibold, m.text_small, &row.code) + 12.0;
        let chip = Rect::new(px - w, y3 - 9.0, w, 18.0);
        p.rbox(chip, 9.0, pal.on);
        p.text_center(Face::Semibold, m.text_small, chip, &row.code, pal.text);
        px = chip.x - 6.0;
    }
    p.text(Face::Ui, 12.5, x, y3, &row.preview, pal.muted, px - x);
}

/// Where a row's tick is (kit .tick: 16 px at left 14, top 8 under the padding; centred in a
/// one-line row): drawn while more than one row is selected, and a click there toggles the row.
fn tick_rect(r: Rect) -> Rect {
    let x = r.x + 6.0 + 14.0;
    if r.h < 40.0 { return Rect::new(x, r.y + (r.h / 2.0 - 8.0).round(), 16.0, 16.0); }
    let pad = if r.h >= 84.0 { 13.0 } else { 9.0 };
    Rect::new(x, r.y + pad + 8.0, 16.0, 16.0)
}

fn draw_tick(p: &mut Painter, pal: &Palette, t: Rect, on: bool) {
    if on {
        p.rbox(t, 4.0, pal.accent);
        p.icon(icons::CHECK, 12.0, t.cx(), t.cy(), pal.on_accent);
    } else {
        p.frame(t, 4.0, pal.field, pal.muted);
    }
}

/// The star and the clip, right to left from `mx`; answers where they end.
fn marks(p: &mut Painter, pal: &Palette, row: &Mail, mut mx: f32, y: f32, step: f32) -> f32 {
    if row.flagged {
        p.icon(icons::STAR, 13.0, mx - 6.0, y, [0xc2, 0x8a, 0x00]);
        mx -= step;
    }
    if row.attach {
        p.icon(icons::CLIP, 13.0, mx - 6.0, y, pal.muted);
        mx -= step;
    }
    mx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(spec: &[(&str, usize)]) -> Vec<Mail> {
        let mut out = Vec::new();
        for (h, n) in spec {
            for k in 0..*n {
                out.push(Mail { id: format!("{h}-{k}"), header: if k == 0 { h.to_string() } else { String::new() }, sender: "Ada".into(), ..Default::default() });
            }
        }
        out
    }

    fn list(spec: &[(&str, usize)], view: f32) -> MessageList {
        let mut l = MessageList::new(80.0, 28.0);
        l.set_view(view);
        l.replace(rows(spec));
        l
    }

    #[test]
    fn replace_is_told_apart_from_a_rebuild() {
        let mut l = list(&[("", 3)], 600.0);
        assert!(l.take_replaced());
        assert!(!l.take_replaced());
        l.rebuild(rows(&[("", 2)]));
        assert!(!l.take_replaced());
        l.replace(rows(&[("", 2)]));
        assert!(l.take_replaced());
    }

    #[test]
    fn a_gap_moves_the_rows_below_and_belongs_to_no_row() {
        let area = Rect::new(0.0, 0.0, 300.0, 600.0);
        let mut l = list(&[("", 5)], 600.0);
        l.set_gaps(vec![("-2".into(), 30.0)]);
        // ids are "-k": row 2 is "-2"; the rows above stay, the ones from it down sit 30 lower
        assert_eq!(l.row_rect(area, 1).map(|r| r.y), Some(80.0));
        assert_eq!(l.row_rect(area, 2).map(|r| (r.y, r.h)), Some((190.0, 80.0)));
        assert_eq!(l.row_rect(area, 3).map(|r| r.y), Some(270.0));
        assert_eq!(l.hit(area, 10.0, 170.0), None);
        assert_eq!(l.hit(area, 10.0, 191.0), Some(Hit::Row(2)));
        assert_eq!(l.hit(area, 10.0, 159.0), Some(Hit::Row(1)));
        // closed: as before
        l.set_gaps(Vec::new());
        assert_eq!(l.row_rect(area, 2).map(|r| (r.y, r.h)), Some((160.0, 80.0)));
        assert!(!l.has_gaps());
    }

    #[test]
    fn the_sticky_heading_hands_over_at_its_own_height_despite_a_gap() {
        let area = Rect::new(0.0, 100.0, 300.0, 500.0);
        // headings 0 and 1 in flow at 0 and 400; the second carries a 30 gap, so its slot starts at 370
        let flows = [(0, 0.0), (1, 400.0)];
        // at the top nothing sticks
        assert_eq!(sticky_at(area, 0.0, 28.0, &flows, &[]), None);
        // under the first heading: it sticks at the top at its own height
        let (g, r) = sticky_at(area, 50.0, 28.0, &flows, &[]).unwrap();
        assert_eq!((g, r.y, r.h), (Stuck::Group(0), 100.0, 28.0));
        // inside the gap above heading 1 (slot 370..400, heading 28 under the top) the group that lost the row keeps it
        let (g, r) = sticky_at(area, 372.0, 28.0, &flows, &[]).unwrap();
        assert_eq!((g, r.y), (Stuck::Group(0), 100.0));
        // the next heading 20 under the top: pushed up 8, from the heading's drawn top not its slot's
        let (g, r) = sticky_at(area, 380.0, 28.0, &flows, &[]).unwrap();
        assert_eq!((g, r.y), (Stuck::Group(0), 92.0));
        // once heading 1 is above the top it takes over
        assert_eq!(sticky_at(area, 401.0, 28.0, &flows, &[]).map(|(g, r)| (g, r.y)), Some((Stuck::Group(1), 100.0)));
    }

    #[test]
    fn a_removed_heading_stays_sticky_through_its_gap() {
        let area = Rect::new(0.0, 100.0, 300.0, 500.0);
        // Today (flow 0), then a heading whose slot starts at 200 with a 108 gap (a 28 heading and an 80 row gone)
        let flows = [(0, 0.0), (1, 308.0)];
        let ghosts = [(200.0, 308.0)];
        assert_eq!(sticky_at(area, 150.0, 28.0, &flows, &ghosts).map(|(g, _)| g), Some(Stuck::Group(0)));
        // in the gap the removed heading stays, not Today
        assert_eq!(sticky_at(area, 230.0, 28.0, &flows, &ghosts).map(|(g, r)| (g, r.y)), Some((Stuck::Ghost(0), 100.0)));
        // the heading below nears: it pushes the ghost up
        assert_eq!(sticky_at(area, 290.0, 28.0, &flows, &ghosts).map(|(g, r)| (g, r.y)), Some((Stuck::Ghost(0), 90.0)));
        // gap closed: the heading below takes over
        assert_eq!(sticky_at(area, 310.0, 28.0, &flows, &[(200.0, 200.0)]).map(|(g, _)| g), Some(Stuck::Group(1)));
    }

    #[test]
    fn the_shape_is_the_groups_as_laid_out() {
        let l = list(&[("Today", 3), ("Yesterday", 2)], 400.0);
        assert_eq!(l.shape(), vec![(Some("Today".into()), 3), (Some("Yesterday".into()), 2)]);
    }

    #[test]
    fn rows_fall_under_their_date_headings() {
        let l = list(&[("Today", 3), ("Yesterday", 2), ("Monday", 4)], 400.0);
        assert_eq!(l.headings(), vec![("Today".into(), 3), ("Yesterday".into(), 2), ("Monday".into(), 4)]);
        // headings and rows in one index space, the rows keep their positions
        let area = Rect::new(0.0, 0.0, 300.0, 400.0);
        assert_eq!(l.hit(area, 10.0, 10.0), Some(Hit::Heading(0)));
        assert_eq!(l.hit(area, 10.0, 28.0 + 1.0), Some(Hit::Row(0)));
        assert_eq!(l.hit(area, 10.0, 28.0 + 3.0 * 80.0 + 1.0), Some(Hit::Heading(1)));
        assert_eq!(l.row_rect(area, 3).map(|r| r.y), Some(28.0 * 2.0 + 3.0 * 80.0));
        // no date groups: one group, no heading
        let flat = list(&[("", 5)], 400.0);
        assert!(flat.headings().is_empty());
        assert_eq!(flat.hit(area, 10.0, 1.0), Some(Hit::Row(0)));
    }

    #[test]
    fn the_heading_of_the_group_on_top_sticks() {
        let mut l = list(&[("Today", 10), ("Yesterday", 10)], 300.0);
        l.set_scroll(28.0 + 5.0 * 80.0);
        let area = Rect::new(0.0, 0.0, 300.0, 300.0);
        assert_eq!(l.hit(area, 10.0, 5.0), Some(Hit::Heading(0)), "Today stays on top while its rows scroll");
        // the cursor never stops on a heading
        l.sel.select_only(9);
        assert_eq!(l.nav(Nav::Down), Some(10), "from the last of Today to the first of Yesterday");
    }

    #[test]
    fn keys_move_and_extend_the_selection() {
        let mut l = list(&[("Today", 3), ("Yesterday", 3)], 200.0);
        assert_eq!(l.key(Nav::Down, false), Some(0), "no cursor: Down starts at the first row");
        assert_eq!(l.key(Nav::Down, false), Some(1));
        assert_eq!(l.single().map(|m| m.id.as_str()), Some("Today-1"));
        assert_eq!(l.key(Nav::Down, true), Some(2));
        assert_eq!(l.key(Nav::Down, true), Some(3));
        assert_eq!(l.selected_count(), 3, "Shift runs from the anchor across the heading");
        assert!(l.single().is_none());
        assert_eq!(l.key(Nav::End, false), Some(5));
        assert_eq!(l.selected_count(), 1);
        assert!(l.scroll() > 0.0, "End shows the last row");
        assert_eq!(l.key(Nav::Home, false), Some(0));
        assert_eq!(l.scroll(), 0.0);
        assert_eq!(l.key(Nav::Up, false), Some(0), "at the top Up stays");
        // a page moves by the view
        let r = l.key(Nav::PageDown, false).unwrap();
        assert!(r >= 2, "{r}");
    }

    #[test]
    fn a_click_on_a_shown_tick_toggles_its_row() {
        let mut l = list(&[("", 6)], 600.0);
        let area = Rect::new(0.0, 0.0, 300.0, 600.0);
        l.click(0, Mods::default());
        // one selected: no ticks, a click there selects that row alone
        let t = tick_rect(l.row_rect(area, 2).unwrap());
        assert!(matches!(l.hit(area, t.cx(), t.cy()), Some(Hit::Row(2))));
        l.click(2, Mods::default());
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![2]);
        l.click(3, Mods { ctrl: true, ..Mods::default() });
        // two selected: the ticks show, and a plain click on one adds or takes away its row
        let t = tick_rect(l.row_rect(area, 4).unwrap());
        l.hit(area, t.cx(), t.cy());
        l.click(4, Mods::default());
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![2, 3, 4]);
        // a ticked row: the press keeps it (a drag may start there), the release on the tick drops it
        let t = tick_rect(l.row_rect(area, 3).unwrap());
        l.hit(area, t.cx(), t.cy());
        l.click(3, Mods::default());
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![2, 3, 4]);
        assert!(l.release_tick(area, t.cx(), t.cy()));
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![2, 4]);
        // released elsewhere (dragged away): it stays
        let t = tick_rect(l.row_rect(area, 2).unwrap());
        l.hit(area, t.cx(), t.cy());
        l.click(2, Mods::default());
        assert!(!l.release_tick(area, t.cx() + 200.0, t.cy() + 100.0));
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![2, 4]);
        // a right press on a tick is a press on the row
        let t = tick_rect(l.row_rect(area, 1).unwrap());
        l.hit(area, t.cx(), t.cy());
        l.forget_tick();
        l.click(1, Mods::default());
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![1]);
        l.click(2, Mods { ctrl: true, ..Mods::default() });
        l.click(4, Mods { ctrl: true, ..Mods::default() });
        // off the tick a plain click selects the row alone
        let r = l.row_rect(area, 5).unwrap();
        l.hit(area, r.right() - 20.0, r.cy());
        l.click(5, Mods::default());
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![5]);
    }

    #[test]
    fn clicks_select_one_add_with_ctrl_and_run_with_shift() {
        let mut l = list(&[("Today", 6)], 600.0);
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        let shift = Mods { shift: true, ..Mods::default() };
        l.click(1, Mods::default());
        l.click(3, ctrl);
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![1, 3]);
        l.click(5, shift);
        assert_eq!(l.sel.iter().collect::<Vec<_>>(), vec![3, 4, 5], "Shift from the last Ctrl click");
        l.click(2, Mods::default());
        assert_eq!(l.single().map(|m| m.id.as_str()), Some("Today-2"));
        l.select_all();
        assert_eq!(l.selected_count(), 6);
        l.click(99, Mods::default());
        assert_eq!(l.selected_count(), 6, "a row that is not there changes nothing");
    }

    #[test]
    fn a_page_appended_keeps_the_place_and_the_selection() {
        let mut l = list(&[("Today", 30)], 400.0);
        l.set_scroll(28.0 + 12.0 * 80.0 + 30.0);
        l.click(14, Mods::default());
        let top_before = l.visible_rows()[0];
        let at = l.scroll();
        // the next page lands: rows of the same day, then an older group
        l.rebuild(rows(&[("Today", 40), ("March", 20)]));
        assert_eq!(l.visible_rows()[0], top_before);
        assert_eq!(l.scroll(), at, "nothing moves on screen");
        assert_eq!(l.single().map(|m| m.id.as_str()), Some("Today-14"));
        // new mail on top (a reload after a push): the same messages stay on screen
        let mut fresh = rows(&[("Today", 2)]);
        for m in &mut fresh { m.id = format!("new-{}", m.id); }
        let mut more = rows(&[("Today", 40), ("March", 20)]);
        more[0].header.clear();
        fresh.extend(more);
        l.rebuild(fresh);
        assert_eq!(l.rows[l.visible_rows()[0]].id, format!("Today-{top_before}"));
        assert_eq!(l.single().map(|m| m.id.as_str()), Some("Today-14"), "the selection follows its message");
        // a message that left the list leaves the selection
        let gone: Vec<Mail> = rows(&[("Today", 10)]);
        l.rebuild(gone);
        assert_eq!(l.selected_count(), 0);
    }

    #[test]
    fn a_page_is_appended_in_place() {
        let mut l = list(&[("Today", 30)], 400.0);
        l.set_scroll(28.0 + 12.0 * 80.0 + 30.0);
        l.click(14, Mods::default());
        let (top, at) = (l.visible_rows()[0], l.scroll());
        let ok = l.append_with(|rows| {
            rows.extend(rows_of_march());
            true
        });
        assert!(ok && l.rows.len() == 50);
        assert_eq!(l.visible_rows()[0], top);
        assert_eq!(l.scroll(), at);
        assert_eq!(l.single().map(|m| m.id.as_str()), Some("Today-14"));
        assert_eq!(l.headings().len(), 2);
        // a refused append leaves the rows as they were
        assert!(!l.append_with(|rows| { rows.push(Mail::default()); false }));
        assert_eq!(l.rows.len(), 50);
    }

    fn rows_of_march() -> Vec<Mail> { rows(&[("March", 20)]) }

    #[test]
    fn the_next_page_is_wanted_near_the_end() {
        let mut l = list(&[("Today", 50)], 400.0);
        assert!(!l.near_end());
        l.set_scroll(f64::MAX);
        assert!(l.near_end());
        // a new list starts at the top with nothing selected
        l.click(3, Mods::default());
        l.replace(rows(&[("Today", 50)]));
        assert_eq!(l.scroll(), 0.0);
        assert_eq!(l.selected_count(), 0);
        assert!(MessageList::new(80.0, 28.0).visible_rows().is_empty());
    }
}
