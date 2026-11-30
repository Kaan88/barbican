//! The list pane's head (kit `.pane-head`): the folder's name, the tabs All / Unread / Starred,
//! refresh and more; with several messages selected, the selection bar (kit `.selbar`) instead.

use super::*;
use mdshared_ui::controls::{checkbox, ChoiceLook};

/// The list's tab: which of the folder's messages it shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab { #[default] All, Unread, Starred }

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::All, Tab::Unread, Tab::Starred];
    pub fn label(self) -> &'static str { match self { Tab::All => "All", Tab::Unread => "Unread", Tab::Starred => "Starred" } }
    /// The search predicate (gsearch) the tab adds.
    pub fn predicate(self) -> Option<&'static str> { match self { Tab::All => None, Tab::Unread => Some("is:unread"), Tab::Starred => Some("is:starred") } }
    /// Whether a message (its JMAP keywords) is shown on this tab.
    fn shows(self, m: &Value) -> bool {
        match self {
            Tab::All => true,
            Tab::Unread => m["keywords"]["$seen"] != true,
            Tab::Starred => m["keywords"]["$flagged"] == true,
        }
    }
}

/// What the selection bar does to the selected messages (the mockup's order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelAct { Archive, Delete, Read, Move, Tag, Spam }

impl SelAct {
    const ALL: [SelAct; 6] = [SelAct::Archive, SelAct::Delete, SelAct::Read, SelAct::Move, SelAct::Tag, SelAct::Spam];
    fn icon(self) -> &'static str {
        match self {
            SelAct::Archive => icons::ARCHIVE, SelAct::Delete => icons::DELETE, SelAct::Read => icons::UNREAD,
            SelAct::Move => icons::MOVE_TO, SelAct::Tag => icons::TAG, SelAct::Spam => icons::SPAM,
        }
    }
}

/// A part of the list head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeadPart { Name, Tab(Tab), Refresh, More, Check, Sel(SelAct), Clear }

const PAD_L: f32 = 14.0;
const PAD_R: f32 = 8.0;
const GAP: f32 = 4.0;
const SEL_GAP: f32 = 2.0;
const BTN: f32 = 32.0;
const SWITCH_H: f32 = 28.0;
const SWITCH_PAD: f32 = 8.0;
const TICK: f32 = 16.0;

impl Shell {
    /// Whether the head is the selection bar.
    pub(super) fn selection_bar(&self) -> bool { self.mlist.selected_count() > 1 }

    /// The search text a list asks for: `text` with the tab's predicate added.
    pub(super) fn with_tab(&self, text: Option<String>) -> Option<String> {
        match (text, self.tab.predicate()) {
            (t, None) => t,
            (Some(t), Some(p)) => Some(format!("{t} {p}")),
            (None, Some(p)) => Some(p.to_string()),
        }
    }

    /// The list filter for folder `id` on the current tab (the scheduled view has no tabs).
    pub(super) fn folder_list_filter(&self, id: &str) -> Value {
        match self.tab.predicate() {
            Some(p) if id != "__scheduled" => mail::folder_filter(id, Some(p)),
            _ => crate::folder_filter_for(Some(id.to_string()), None),
        }
    }

    /// The demo's rows for a list on the current tab: `base` as it is on All, else the hits
    /// whose keywords the tab shows.
    pub(super) fn demo_tabbed(&self, base: DemoList) -> DemoList {
        let Session::Demo { account } = self.session else { return base };
        if self.tab == Tab::All { return base; }
        let hits: Vec<(String, usize)> = match base {
            DemoList::Folder(id) => (0..demo::total(account, &id)).map(|k| (id.clone(), k)).collect(),
            DemoList::Search(h) => h,
        };
        DemoList::Search(hits.into_iter().filter(|(id, k)| self.tab.shows(&demo::message(account, id, *k, self.demo_now))).collect())
    }

    /// The list shown again from the top (a tab, refresh in the demo).
    fn relist(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.searching.is_some() {
            self.searching = None;
            self.run_search(cx, false);
        } else if let Some(id) = self.open.clone() {
            let filter = self.folder_list_filter(&id);
            let demo = self.demo_tabbed(DemoList::Folder(id));
            self.load_list(cx, filter, Some(demo));
        }
    }

    /// A press on the head let go over the same part.
    pub(super) fn head_part(&mut self, cx: &mut Cx<'_, Msg>, part: HeadPart) {
        let rect = self.head_geo.iter().find(|(p, _)| *p == part).map(|(_, r)| *r).unwrap_or_default();
        match part {
            HeadPart::Name => {}
            HeadPart::Tab(t) => if t != self.tab { self.tab = t; self.relist(cx); },
            HeadPart::Refresh => match self.session {
                Session::Live { .. } => { self.reload_folders(); self.reload_list(); }
                _ => self.relist(cx),
            },
            HeadPart::More => {
                let ids: Vec<String> = self.mlist.rows.iter().map(|r| r.id.clone()).collect();
                let items = vec![
                    Item::new(Pick::Do(reading::Cmd::SelectAll), "Select all").icon(icons::CHECK).hint("Ctrl+A"),
                    Item::new(Pick::Do(reading::Cmd::Mail("read!".into())), "Mark all as read").icon(icons::UNREAD),
                ];
                self.mail_menu(cx, (rect.right() - 220.0, rect.bottom()), ids, items);
            }
            HeadPart::Check => {
                if self.mlist.selected_count() >= self.mlist.rows.len() { self.mlist.sel.clear(); } else { self.mlist.select_all(); }
                self.selection_changed(cx);
            }
            HeadPart::Clear => { self.mlist.sel.clear(); self.selection_changed(cx); }
            HeadPart::Sel(a) => {
                let ids = self.targets(true);
                let unread = ids.iter().filter_map(|i| mail::email(i)).any(|m| m["keywords"]["$seen"] != true);
                let junk = mail::mailbox_role(self.open.as_deref().unwrap_or("")) == "junk";
                match a {
                    SelAct::Archive => self.act(cx, ids, "archive"),
                    SelAct::Delete => self.act(cx, ids, "delete"),
                    SelAct::Read => self.act(cx, ids, if unread { "read!" } else { "unread!" }),
                    SelAct::Spam => self.act(cx, ids, if junk { "notspam" } else { "spam" }),
                    SelAct::Move => self.open_picker(cx, true),
                    SelAct::Tag => self.tag_menu(cx, true, (rect.x, rect.bottom())),
                }
            }
        }
        cx.request_redraw_all();
    }

    /// The head's part under the pointer.
    pub(super) fn head_at(&self, x: f32, y: f32) -> Option<HeadPart> {
        self.head_geo.iter().find(|(_, r)| r.contains(x, y)).map(|(p, _)| *p)
    }

    /// Draws the head (or the selection bar) in `head` and records its parts.
    pub(super) fn draw_list_head(&mut self, p: &mut Painter, head: Rect) {
        self.head_geo.clear();
        if self.selection_bar() { return self.draw_selection_bar(p, head); }
        let pal = self.col.pal;
        let m = self.m;
        let name = match &self.searching {
            Some(t) => format!("Results for \u{201c}{t}\u{201d}"),
            None => self.tree.selected_folder().and_then(|id| self.tree.folder(id)).map(|x| x.name.clone()).unwrap_or_default(),
        };
        let more = Rect::new(head.right() - PAD_R - BTN, (head.cy() - BTN / 2.0).round(), BTN, BTN);
        let refresh = Rect::new(more.x - GAP - BTN, more.y, BTN, BTN);
        let tabs: Vec<(Tab, f32)> = Tab::ALL.iter().map(|t| (*t, p.measure(Face::Semibold, m.text_small, t.label()) + 2.0 * SWITCH_PAD)).collect();
        let tabs_w: f32 = tabs.iter().map(|(_, w)| w + GAP).sum();
        let room = (refresh.x - GAP - head.x - PAD_L - 8.0 - GAP - tabs_w).max(0.0);
        let name_w = p.measure(Face::Semibold, m.text_title, &name).min(room);
        let nr = Rect::new(head.x + PAD_L, head.y, name_w, head.h);
        p.text(Face::Semibold, m.text_title, nr.x, nr.cy(), &name, pal.text, name_w + 1.0);
        self.head_geo.push((HeadPart::Name, nr));
        let mut x = nr.right() + 8.0 + GAP;
        let y = (head.cy() - SWITCH_H / 2.0).round();
        for (t, w) in tabs {
            let r = Rect::new(x, y, w, SWITCH_H);
            let part = HeadPart::Tab(t);
            self.part_fill(p, r, part);
            let lit = t == self.tab;
            p.text(Face::Semibold, m.text_small, r.x + SWITCH_PAD, r.cy(), t.label(), if lit { pal.text } else { pal.muted }, w);
            if lit { p.rbox(Rect::new(r.x + SWITCH_PAD, r.bottom() + 2.0, w - 2.0 * SWITCH_PAD, 2.0), 1.0, pal.accent); }
            self.head_geo.push((part, r));
            x += w + GAP;
        }
        for (part, r, icon) in [(HeadPart::Refresh, refresh, icons::RELOAD), (HeadPart::More, more, icons::MORE)] {
            self.part_fill(p, r, part);
            let ink = if self.hover == Some(Target::ListHead(part)) { pal.text } else { pal.muted };
            p.icon(icon, m.icon, r.cx(), r.cy(), ink);
            self.head_geo.push((part, r));
        }
    }

    fn draw_selection_bar(&mut self, p: &mut Painter, head: Rect) {
        let pal = self.col.pal;
        let m = self.m;
        p.fill(head, pal.on);
        p.fill(Rect::new(head.x, head.bottom() - 1.0, head.w, 1.0), pal.line);
        let n = self.mlist.selected_count();
        let state = if n >= self.mlist.rows.len() { checkbox::State::Checked } else { checkbox::State::Mixed };
        // the toolkit's mark sits 4 in from its rect and is as tall as the rect
        let tick = Rect::new(head.x + PAD_L, (head.cy() - TICK / 2.0).round(), TICK, TICK);
        checkbox::draw(p, &pal, Rect::new(tick.x - 4.0, tick.y, TICK + 4.0, TICK), "", state, ChoiceLook::default());
        self.head_geo.push((HeadPart::Check, tick.inset(-4.0)));
        let label = format!("{n} selected");
        let mut x = tick.right() + SEL_GAP + 10.0;
        let lw = p.measure(Face::Semibold, m.text, &label);
        p.text(Face::Semibold, m.text, x, head.cy(), &label, pal.text, lw + 1.0);
        x += lw + 10.0 + SEL_GAP;
        let cw = p.measure(Face::Ui, m.text, "Clear") + 24.0;
        let clear = Rect::new(head.right() - PAD_R - cw, (head.cy() - SWITCH_H / 2.0).round(), cw, SWITCH_H);
        let by = (head.cy() - BTN / 2.0).round();
        for a in SelAct::ALL {
            let r = Rect::new(x, by, BTN, BTN);
            if r.right() > clear.x - SEL_GAP { break; }
            let part = HeadPart::Sel(a);
            self.part_fill(p, r, part);
            let ink = if self.hover == Some(Target::ListHead(part)) { pal.text } else { pal.muted };
            p.icon(a.icon(), m.icon, r.cx(), r.cy(), ink);
            self.head_geo.push((part, r));
            x += BTN + SEL_GAP;
        }
        self.part_fill(p, clear, HeadPart::Clear);
        p.text_center(Face::Ui, m.text, clear, "Clear", pal.text);
        self.head_geo.push((HeadPart::Clear, clear));
    }

    /// A head part's hover or pressed fill.
    fn part_fill(&self, p: &mut Painter, r: Rect, part: HeadPart) {
        let t = Target::ListHead(part);
        if self.hover == Some(t) {
            p.rbox(r, self.m.radius, if self.pressed == Some(t) { self.col.pal.press } else { self.col.pal.hover });
        }
    }

    /// The name's tooltip: the folder's count (or what the list is doing).
    pub(super) fn draw_head_tip(&self, p: &mut Painter, w: f32, h: f32) {
        if self.hover != Some(Target::ListHead(HeadPart::Name)) || self.selection_bar() { return; }
        let Some(r) = self.head_geo.iter().find(|(p, _)| *p == HeadPart::Name).map(|(_, r)| *r) else { return };
        let (total, loaded) = mail::list_counts();
        let text = if mail::list_loading() && loaded == 0 { "Loading\u{2026}".to_string() }
            else if total == 1 { "1 message".to_string() } else { format!("{} messages", fmt_count(total)) };
        let tip = Bubble::tip(p, &text, r, w, h);
        tip.draw(p, &self.col.pal);
    }
}
