//! Finding what changed between two frames and moving it: the view and layout cross-fade, the
//! list when its rows change (another folder, a row gone, the skeleton giving way), the reader
//! when it takes another message, popups and dialogs coming and going, hover states, and the
//! skeleton's gate and pulse. The motions are in `ui/fx.rs`; the toolkit's animator does the
//! timing and keeps the window asleep when nothing moves.
//!
//! Changes are found at the start of a frame by comparing a few cheap keys with the last frame's
//! (no event handler knows about any of this), the region's old pixels are saved, the frame
//! draws the new state as always, and `finish` blends. A scroll is never animated (the rows
//! moved but are the same ones), and a window whose motion is off or reduced begins nothing.
use super::*;
use std::time::Instant;
use crate::ui::fx::{self, Slot};
use crate::ui::skeleton;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// What the last frame showed, as far as motion cares.
#[derive(Clone, Debug, PartialEq)]
struct Keys {
    view: RailItem,
    layout: (bool, bool, bool, bool),
    list: u8,
    ids: u64,
    scroll: u64,
    reader: (u8, Option<String>),
    hover: Option<Target>,
    overlay: (bool, bool, bool),
}

pub(super) struct Fx {
    view: Slot,
    list: Slot,
    reader: Slot,
    hover: [Slot; 2],
    hover_next: usize,
    popup: Slot,
    last: Option<Keys>,
    list_since: Option<Instant>,
    reader_since: Option<Instant>,
    last_menu: Option<Rect>,
    /// The skeletons' phase while they show (the list's, the reader's).
    pub(super) list_skel: Option<f32>,
    pub(super) reader_skel: Option<f32>,
    /// The tab underline's place while it glides (x, width); None: where its tab is.
    pub(super) tab_ul: Option<(f32, f32)>,
    tab_last: Option<Tab>,
    page_since: Option<Instant>,
    /// The Contacts and Files pages' skeleton phase while it shows.
    page_skel: Option<f32>,
    /// Whether the list has date groups (read once as a load starts, not per frame).
    pub(super) list_grouped: bool,
    /// The heading's text in the skeleton.
    pub(super) list_head_text: &'static str,
}

impl Fx {
    pub(super) fn new() -> Fx {
        Fx {
            view: Slot::new("fx-view", fx::VIEW_MS),
            list: Slot::new("fx-list", fx::LIST_MS),
            reader: Slot::new("fx-reader", fx::READER_MS),
            hover: [Slot::new("fx-hover-a", fx::HOVER_MS), Slot::new("fx-hover-b", fx::HOVER_MS)],
            hover_next: 0,
            popup: Slot::new("fx-popup", fx::POPUP_MS),
            last: None,
            list_since: None,
            reader_since: None,
            last_menu: None,
            list_skel: None,
            reader_skel: None,
            tab_ul: None,
            tab_last: None,
            page_since: None,
            page_skel: None,
            list_grouped: true,
            list_head_text: "Today",
        }
    }
}

/// Whether two rectangles share any area.
fn meets(a: Rect, b: Rect) -> bool { a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom() }

fn inflate(r: Rect, by: f32) -> Rect { Rect::new(r.x - by, r.y - by, r.w + 2.0 * by, r.h + 2.0 * by) }

impl Shell {
    /// Whether the list is empty (its empty state shows) and whether it is loading (a first page
    /// not landed: a skeleton, once it is due).
    pub(super) fn list_flags(&self) -> (bool, bool) {
        let loading = self.forced == states::Forced::Loading || (self.mlist.rows.is_empty() && mail::list_loading());
        let empty = !loading && (self.mlist.rows.is_empty() || self.forced == states::Forced::Empty);
        (empty, loading)
    }

    fn motion_keys(&self) -> Keys {
        let (empty, loading) = self.list_flags();
        let due = self.fx.list_skel.is_some();
        let list = if loading { if due { 1 } else { 0 } } else if empty { 3 } else { 2 };
        let mut h = DefaultHasher::new();
        for r in &self.mlist.rows { r.id.hash(&mut h); }
        let mut s = DefaultHasher::new();
        self.mlist.scroll().to_bits().hash(&mut s);
        self.tree_scroll.to_bits().hash(&mut s);
        let pops = self.popups();
        Keys {
            view: self.view,
            layout: (self.folded(), self.pane_off, self.reading, self.composer.is_some()),
            list,
            ids: h.finish(),
            scroll: s.finish(),
            reader: (match self.reader.shown { rp::Shown::Empty => 0, rp::Shown::Loading => 1, rp::Shown::Ready => 2, rp::Shown::Failed(_) => 3, rp::Shown::Many(_) => 4 }, self.reader.guard.current().map(String::from)),
            hover: self.hover,
            overlay: (pops.modal, pops.field_menu, pops.menu.is_some()),
        }
    }

    /// The start of a frame, before anything is drawn: the skeletons' gate and pulse, and the
    /// regions that changed since the last frame are saved to blend from.
    pub(super) fn motion_begin(&mut self, cx: &mut Cx<'_, Msg>, p: &Painter, f: &Frame) {
        if self.signed_out() { self.fx.last = None; self.fx.list_skel = None; self.fx.reader_skel = None; return; }
        let now = cx.now();
        // the skeletons: a load shows one once it has run `SHOW_AFTER`, so a fast one never does
        let (_, loading) = self.list_flags();
        let list_on = loading && self.list_shown();
        let reader_on = self.reader_shown() && (self.reader.shown == rp::Shown::Loading || (self.reader.shown == rp::Shown::Ready && self.reader.web_waiting));
        // (an unread-first Inbox always has its heading on the first row)
        if list_on && self.fx.list_since.is_none() { self.fx.list_grouped = crate::settings::Settings::load().bool("groupListByDate", true) || mail::list_unread_first().is_some(); self.fx.list_head_text = if mail::list_unread_first().is_some() { "Unread" } else { "Today" }; }
        let forced = self.forced == states::Forced::Loading;
        let due = |since: &mut Option<Instant>, on: bool, anim: &mut mdshared_ui::anim::Animator| -> bool {
            if !on { *since = None; return false; }
            let t0 = *since.get_or_insert(now);
            if forced || now.duration_since(t0) >= skeleton::SHOW_AFTER { return true; }
            anim.wake_at(t0 + skeleton::SHOW_AFTER);
            false
        };
        let list_due = due(&mut self.fx.list_since, list_on, cx.anim());
        let reader_due = due(&mut self.fx.reader_since, reader_on, cx.anim());
        // (the composer's Files picker loads over any view)
        let picker_on = self.files.picker.as_ref().is_some_and(|c| c.loading);
        let page_on = picker_on || match self.view {
            RailItem::Contacts => self.contacts.page.as_ref().is_some_and(|c| c.loading),
            RailItem::Files => self.files.page.as_ref().is_some_and(|c| c.loading),
            _ => false,
        };
        let page_due = due(&mut self.fx.page_since, page_on, cx.anim());
        let phase = if list_due || reader_due || page_due { skeleton::PULSE.phase(cx.anim(), "skel") } else { 0.5 };
        self.fx.page_skel = page_due.then_some(phase);
        if let Some(c) = self.contacts.page.as_mut() { c.skel = self.fx.page_skel.filter(|_| self.view == RailItem::Contacts); }
        if let Some(c) = self.files.page.as_mut() { c.skel = self.fx.page_skel.filter(|_| self.view == RailItem::Files); }
        if let Some(c) = self.files.picker.as_mut() { c.skel = self.fx.page_skel; }
        self.fx.list_skel = list_due.then_some(phase);
        self.fx.reader_skel = reader_due.then_some(phase);
        self.reader.skeleton = self.fx.reader_skel;

        // the tab underline glides to the tab that was picked
        self.fx.tab_ul = None;
        if self.list_shown() && self.searching.is_none() {
            if let Some((x, w)) = self.tab_underline_target() {
                let anim = cx.anim();
                let m = mdshared_ui::anim::fluent::MOVE;
                // only a picked tab glides: a resized pane moves the underline with its tab
                if self.fx.tab_last != Some(self.tab) { self.fx.tab_last = Some(self.tab); } else if anim.settled("tab-ul-x") && anim.settled("tab-ul-w") { anim.set("tab-ul-x", x); anim.set("tab-ul-w", w); }
                let (ux, uw) = (anim.value("tab-ul-x", x, m), anim.value("tab-ul-w", w, m));
                if !anim.settled("tab-ul-x") || !anim.settled("tab-ul-w") { self.fx.tab_ul = Some((ux, uw)); }
            }
        }
        let keys = self.motion_keys();
        let Some(last) = self.fx.last.replace(keys.clone()) else { return };
        let menu_now = self.popups().menu;
        let menu_before = std::mem::replace(&mut self.fx.last_menu, menu_now);
        if last == keys { return; }
        let body = fx::union(f.side, f.content);
        let (list_shown, reader_shown, list_r) = (self.list_shown(), self.reader_shown(), self.list_body(f));
        let (w, h) = cx.size();
        // a popup or dialog coming or going: a menu's own rectangle, or the whole window
        if last.overlay != keys.overlay {
            let menu_only = !keys.overlay.0 && !last.overlay.0 && !keys.overlay.1 && !last.overlay.1;
            let r = match (menu_only, menu_now.or(menu_before)) {
                (true, Some(m)) => inflate(fx::union(m, menu_before.unwrap_or(m)), 14.0),
                _ => Rect::new(0.0, 0.0, w, h),
            };
            // the page of an HTML message is WebView2's, not in the bitmap: a fade from this
            // frame's pixels would start from a blank reader, so over the page there is none
            let over_page = self.reader.html && self.reader_shown() && self.view == RailItem::Mail
                && (self.rx.place == Some(crate::ui::webview::Place::Shown) || self.reader.show_still)
                && self.reader.web_slot().is_some_and(|wr| meets(r, wr));
            if over_page { self.fx.popup.cancel(cx.anim()); } else { self.fx.popup.begin(cx.anim(), p, r); }
        }
        if last.view != keys.view || last.layout != keys.layout {
            let anim = cx.anim();
            self.fx.view.begin(anim, p, body);
            self.fx.list.cancel(anim);
            self.fx.reader.cancel(anim);
            for s in self.fx.hover.iter_mut() { s.cancel(anim); }
            return;
        }
        let scrolled = last.scroll != keys.scroll;
        if scrolled {
            // scrolled pixels are new ones: a running blend would ghost the old rows over them
            let anim = cx.anim();
            self.fx.list.cancel(anim);
            for s in self.fx.hover.iter_mut() { s.cancel(anim); }
        }
        let mut other = false;
        if list_shown && (last.list != keys.list || (last.ids != keys.ids && !scrolled)) {
            self.fx.list.begin(cx.anim(), p, list_r);
            other = true;
        }
        if reader_shown && last.reader != keys.reader {
            self.fx.reader.begin(cx.anim(), p, f.reader);
            other = true;
        }
        if last.hover != keys.hover && !other && !scrolled && !self.fx.list.running() && !self.fx.view.running() {
            for t in [last.hover, keys.hover].into_iter().flatten() {
                if matches!(t, Target::Title | Target::SideGrip | Target::ListGrip | Target::Part(_) | Target::Sign(_) | Target::Comp(_) | Target::Head) { continue; }
                let Some(r) = self.target_rect(cx, t) else { continue };
                let i = self.fx.hover_next;
                self.fx.hover_next = (i + 1) % 2;
                self.fx.hover[i].begin(cx.anim(), p, inflate(r, 1.0));
            }
        }
    }

    /// After the content is drawn (and before anything over it): the regions' blends.
    pub(super) fn motion_content(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter) {
        let anim = cx.anim();
        let fx = &mut self.fx;
        let run: Vec<Rect> = [&mut fx.list, &mut fx.reader, &mut fx.view].into_iter().filter_map(|s| s.finish(anim, p)).collect();
        for r in run { cx.animating(r); }
    }

    /// After the rail, the sidebar and the content: the hover fades (a row of the tree, a rail
    /// button, a title button sit outside the content, so they finish here every frame).
    pub(super) fn motion_hover(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter) {
        let anim = cx.anim();
        let [h0, h1] = &mut self.fx.hover;
        let run: Vec<Rect> = [h0, h1].into_iter().filter_map(|s| s.finish(anim, p)).collect();
        for r in run { cx.animating(r); }
    }

    /// The end of the frame, popups and toasts drawn: the popup blend, and what keeps the skeleton
    /// breathing.
    pub(super) fn motion_end(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame) {
        if let Some(r) = self.fx.popup.finish(cx.anim(), p) { cx.animating(r); }
        if self.fx.list_skel.is_some() { cx.animating(self.list_body(f)); }
        if self.fx.reader_skel.is_some() { cx.animating(f.reader); }
        if self.fx.page_skel.is_some() {
            // the picker's dialog can sit outside the content area: the whole window then
            let picker = self.files.picker.as_ref().is_some_and(|c| c.skel.is_some());
            cx.animating(if picker { crate::ui::fx::union(f.title, f.content) } else { f.content });
        }
        if self.fx.tab_ul.is_some() { cx.animating(Rect::new(f.list.x, f.list.y, f.list.w, self.m.pane_head)); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_popup_meets_the_page_only_where_they_overlap() {
        let web = Rect::new(100.0, 50.0, 400.0, 300.0);
        assert!(meets(Rect::new(0.0, 0.0, 1000.0, 700.0), web));
        assert!(meets(Rect::new(450.0, 300.0, 100.0, 100.0), web));
        assert!(!meets(Rect::new(0.0, 0.0, 100.0, 700.0), web));
        assert!(!meets(Rect::new(100.0, 350.0, 50.0, 50.0), web));
    }
}
