//! The window's motion: what moves, for how long and on which curve, over the toolkit's
//! animator (`mdshared_ui::anim`, which already honours "Reduce motion" in Settings > Accessibility
//! and Windows' "Show animations": with either off, nothing here begins and nothing is drawn
//! twice). The animator asks for a frame only while something runs, so an idle window costs
//! nothing and no animation ever waits for input.
//!
//! The app draws only the new state. When a change of state is noticed at the start of a frame
//! (the view, the folder, the open message, a popup), the region it touches is saved from the
//! last frame's pixels ([`Slot::begin`]) and the frame's new pixels are blended with it for a
//! moment ([`Slot::finish`]): a cross-fade of one region, a pass over it per frame, for
//! 100-170 ms with the curves below. `window/motion.rs` finds the changes.
use mdshared_ui::anim::{fluent, Animator, Easing, Edge, PageEffect, PageTransition};
use mdshared_ui::gfx::{Painter, Rect, Rgb};
use std::time::Duration;

/// A hover or press state taking over.
pub const HOVER_MS: u64 = 90;
/// A list changing its rows (another folder, a row gone, the skeleton giving way to the rows).
pub const LIST_MS: u64 = 140;
/// The reader taking another message.
pub const READER_MS: u64 = 130;
/// A view (Mail, Calendar, Contacts, Files, Settings) or the layout (sidebar, panes) changing.
pub const VIEW_MS: u64 = 170;
/// A popup, menu or dialog coming or going.
pub const POPUP_MS: u64 = 120;
/// A list row's avatar turning into its check (check mode) and its tint, and back.
pub const CHECK_MS: u64 = 160;
/// The list's head swapping to the selection bar and back (a cross-fade in place).
pub const HEAD_MS: u64 = 120;
/// New mail sliding in above a list that sat at its top.
pub const SLIDE_MS: u64 = 220;

/// Ease-out: fast at first, settling (the Fluent "decelerate" curve).
pub const EASE_OUT: Easing = fluent::DECELERATE;

/// One region that cross-fades from what it showed to what it shows.
pub struct Slot {
    t: PageTransition,
    region: Option<Rect>,
}

impl Slot {
    pub fn new(name: &'static str, ms: u64) -> Slot {
        Slot { t: PageTransition::new(name).with_timing(Duration::from_millis(ms), EASE_OUT), region: None }
    }

    /// The region `r` changes now: its pixels of the last frame are kept to blend from. Call
    /// before the frame draws anything.
    pub fn begin(&mut self, anim: &mut Animator, p: &Painter, r: Rect) {
        self.begin_with(anim, p, r, PageEffect::Crossfade);
    }

    /// As [`begin`](Self::begin) with another effect (a slide in from `from` by `distance`).
    pub fn begin_with(&mut self, anim: &mut Animator, p: &Painter, r: Rect, effect: PageEffect) {
        if r.w < 1.0 || r.h < 1.0 { return self.cancel(anim); }
        self.t.begin(anim, p, r, effect);
        self.region = self.t.running().then_some(r);
    }

    /// A slide in from the left or right edge, for the sidebar and panes.
    pub fn slide_from(&mut self, anim: &mut Animator, p: &Painter, r: Rect, edge: Edge, distance: f32) {
        self.begin_with(anim, p, r, PageEffect::SlideFade { from: edge, distance });
    }

    pub fn running(&self) -> bool { self.region.is_some() }

    pub fn cancel(&mut self, anim: &mut Animator) {
        self.t.cancel(anim);
        self.region = None;
    }

    /// Blends the saved pixels into the region, after the frame drew it. Some(region) while it
    /// still runs: the caller names it as animating so the next frame redraws just that.
    pub fn finish(&mut self, anim: &mut Animator, p: &mut Painter) -> Option<Rect> {
        let r = self.region?;
        if self.t.apply(anim, p, r) { Some(r) } else { self.region = None; None }
    }
}

/// The union of two rectangles.
pub fn union(a: Rect, b: Rect) -> Rect {
    let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
    let (x1, y1) = (a.right().max(b.right()), a.bottom().max(b.bottom()));
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

/// A `fill` at `h` of its fade (0 none, 1 all), with `label` over it (v32-flicker): a row's hover
/// in Settings' list, a folder's drop mark. They sit on the side pane, which is frosted chrome
/// while the window has the focus: a fill blended at `h` < 1 keeps the chrome's mark and goes to
/// the compositor as a faint shade of the Mica behind it, while the whole fill at 1 is an opaque
/// pixel of the flat colour. Drawn that way the row jumped from the backdrop's tint to the flat
/// grey on the fade's last frame (and back on the first frame of the fade out): the flicker over
/// Settings' categories. So between
/// 0 and 1 the row is drawn whole twice, without and with the fill, and the two are mixed by
/// the painter's fade, which mixes chrome and opaque pixels as the compositor will show them
/// (`Snapshot::crossfade_keyed`): the row goes from the backdrop to the flat fill without a step.
pub fn fade_fill(p: &mut Painter, r: Rect, radius: f32, fill: Rgb, h: f32, mut label: impl FnMut(&mut Painter)) {
    if h > 0.0 && h < 1.0 {
        label(p);
        let under = p.snapshot(r);
        p.rbox(r, radius, fill);
        label(p);
        p.fade(&under, h);
    } else {
        if h >= 1.0 { p.rbox(r, radius, fill); }
        label(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_still_animator_begins_nothing() {
        use mdshared_ui::anim::{Clock, ManualClock, Policy};
        use mdshared_ui::gfx::Gfx;
        let clock = ManualClock::new();
        let mut a = Animator::new();
        a.set_policy(Policy::Never);
        a.begin_frame(clock.now());
        let mut bmp = mdshared_text::Bitmap::new(40, 40);
        let mut gfx = Gfx::new();
        let p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let mut s = Slot::new("t", VIEW_MS);
        s.begin(&mut a, &p, Rect::new(0.0, 0.0, 20.0, 20.0));
        assert!(!s.running());
    }

    #[test]
    fn union_covers_both() {
        let u = union(Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(20.0, 5.0, 10.0, 10.0));
        assert_eq!((u.x, u.y, u.w, u.h), (0.0, 0.0, 30.0, 15.0));
    }

    #[test]
    fn the_curves_are_short_enough_to_never_get_in_the_way() {
        for ms in [HOVER_MS, LIST_MS, READER_MS, VIEW_MS, POPUP_MS] { assert!((60..=200).contains(&ms)); }
    }
}
