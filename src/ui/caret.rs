//! The text caret of the boxes mdmail draws: the search box and its panel, sign-in, the folder
//! rename field, the composer's rows and body, the pages' fields and notes, the settings form,
//! the command palette and the shortcuts filter.
//!
//! One blink for the window: a caret is on for the system's blink time and off for as long. It
//! is driven by a named host timer ([`TIMER`]), not by the animator: at each toggle the window
//! asks for just the boxes that show a caret (`Cx::request_redraw`), so it wakes twice a second
//! while a box has the keyboard and sleeps otherwise, and it never names regions for the
//! animator (a frame that names some repaints only those, and toasts and other motion that
//! name none would stall). Boxes are clipped to the window (and to their view where the caller
//! gives one); a box nobody can see schedules nothing. The caret is solid with reduced motion,
//! when the system's blinking is off and in the automation's background window (steady
//! screenshots), and starts again, on, after every key and press ([`restart`]), so it stays
//! solid while the user types or moves it.
//!
use std::cell::RefCell;
use std::time::{Duration, Instant};

use mdshared_ui::gfx::Rect;
use mdshared_ui::textarea::{CaretAnchor, TextArea};

/// The host timer of the blink: `Shell::timer_fired` asks for [`rects`] to be drawn again.
pub const TIMER: &str = "mdmail.caret";

/// The blink of one window, frame by frame.
#[derive(Debug, Default)]
pub struct Clock {
    /// This frame's time.
    now: Option<Instant>,
    /// The half-period this frame; `None` is a steady caret.
    half: Option<Duration>,
    /// The window has the keyboard (or is the automation's background window).
    window: bool,
    /// The window's rectangle: what is outside it is never asked for.
    view: Rect,
    /// When the blink last started, on.
    since: Option<Instant>,
    /// The boxes that showed a caret this frame, each clipped to what can be seen.
    shown: Vec<Rect>,
    /// The boxes the blink's next toggle draws again.
    last: Vec<Rect>,
}

impl Clock {
    /// At the start of a draw at `now`: `half` is the blink's half-period (`None` or zero:
    /// steady), `window` whether the window has the keyboard, `view` the window's rectangle.
    pub fn begin(&mut self, now: Instant, half: Option<Duration>, window: bool, view: Rect) {
        self.now = Some(now);
        self.half = half.filter(|h| !h.is_zero());
        self.window = window;
        self.view = view;
        self.shown.clear();
        if !window { self.since = None; }
    }

    /// Whether the caret of a box at `r` that has the keyboard (`focused`) is drawn now. The part
    /// of `r` that can be seen is drawn again when the blink next changes.
    pub fn on(&mut self, focused: bool, r: Rect) -> bool {
        if !focused || !self.window { return false; }
        let v = clip(r, self.view);
        if v.w > 0.0 && v.h > 0.0 && !self.shown.contains(&v) { self.shown.push(v); }
        let now = self.now.unwrap_or_else(Instant::now);
        let since = *self.since.get_or_insert(now);
        lit(since, now, self.half)
    }

    /// At the end of a draw that redrew `damage`: when the blink next changes, for the host
    /// timer, or `None` (no caret can be seen, or it does not blink): cancel the timer. The boxes
    /// of the last frame that this one did not reach (a toast's frame, or one that drew only
    /// another box) are kept; one it redrew without a caret is dropped.
    pub fn end(&mut self, damage: Rect) -> Option<Instant> {
        let mut next = std::mem::take(&mut self.shown);
        if self.window {
            for l in &self.last {
                if !meets(damage, *l) && !next.contains(l) { next.push(*l); }
            }
        }
        self.last = next;
        if self.last.is_empty() {
            self.since = None;
            return None;
        }
        let (half, now) = (self.half?, self.now?);
        let since = *self.since.get_or_insert(now);
        Some(toggle_after(since, now, half))
    }

    /// The blink starts again, on, at the next frame: after a key, typed text or a press.
    pub fn restart(&mut self) { self.since = None; }

    /// The boxes to draw again when the timer fires.
    pub fn rects(&self) -> &[Rect] { &self.last }
}

/// Whether a blink that started on at `since` is on at `now`.
fn lit(since: Instant, now: Instant, half: Option<Duration>) -> bool {
    match half {
        None => true,
        Some(h) => (now.saturating_duration_since(since).as_nanos() / h.as_nanos().max(1)) % 2 == 0,
    }
}

/// The first toggle after `now` of a blink that started at `since`.
fn toggle_after(since: Instant, now: Instant, half: Duration) -> Instant {
    let h = half.as_nanos().max(1);
    let k = now.saturating_duration_since(since).as_nanos() / h + 1;
    since + Duration::from_nanos(u64::try_from(k * h).unwrap_or(u64::MAX))
}

thread_local! {
    static CLOCK: RefCell<Clock> = RefCell::new(Clock::default());
}

/// [`Clock::begin`] of the window's clock.
pub fn begin(now: Instant, half: Option<Duration>, window: bool, view: Rect) { CLOCK.with(|c| c.borrow_mut().begin(now, half, window, view)); }

/// [`Clock::on`] of the window's clock.
pub fn on(focused: bool, r: Rect) -> bool { CLOCK.with(|c| c.borrow_mut().on(focused, r)) }

/// [`Clock::end`] of the window's clock.
pub fn end(damage: Rect) -> Option<Instant> { CLOCK.with(|c| c.borrow_mut().end(damage)) }

/// [`Clock::restart`] of the window's clock.
pub fn restart() { CLOCK.with(|c| c.borrow_mut().restart()); }

/// [`Clock::rects`] of the window's clock.
pub fn rects() -> Vec<Rect> { CLOCK.with(|c| c.borrow().rects().to_vec()) }

/// The mockups' 1.15em caret, standing on the text's bottom.
pub fn style(area: TextArea) -> TextArea {
    area.caret_height(1.15).caret_anchor(CaretAnchor::TextBottom)
}

/// The part of `r` inside `view` (an empty rectangle when none is).
pub fn clip(r: Rect, view: Rect) -> Rect {
    let (x, y) = (r.x.max(view.x), r.y.max(view.y));
    let (right, bottom) = (r.right().min(view.right()), r.bottom().min(view.bottom()));
    if right > x && bottom > y { Rect::new(x, y, right - x, bottom - y) } else { Rect::default() }
}

fn meets(a: Rect, b: Rect) -> bool { a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom() }

#[cfg(test)]
mod tests {
    use super::*;

    const HALF: Duration = Duration::from_millis(530);

    fn win() -> Rect { Rect::new(0.0, 0.0, 800.0, 600.0) }

    fn ms(n: u64) -> Duration { Duration::from_millis(n) }

    /// One frame at `t` that draws `damage` and the boxes in `boxes` (each with the keyboard):
    /// the phase each box saw, the boxes the timer redraws, and when the timer fires.
    fn frame(c: &mut Clock, t0: Instant, t: Duration, half: Option<Duration>, damage: Rect, boxes: &[Rect]) -> (Vec<bool>, Vec<Rect>, Option<Duration>) {
        c.begin(t0 + t, half, true, win());
        let seen = boxes.iter().filter(|r| meets(damage, **r)).map(|r| c.on(true, *r)).collect();
        let at = c.end(damage);
        (seen, c.rects().to_vec(), at.map(|a| a - t0))
    }

    #[test]
    fn a_focused_box_blinks_twice_a_second_and_sleeps_without_one() {
        let (mut c, t0) = (Clock::default(), Instant::now());
        let field = Rect::new(10.0, 10.0, 200.0, 30.0);
        // the first frame shows it, and the timer is due when it turns off
        assert_eq!(frame(&mut c, t0, ms(0), Some(HALF), win(), &[field]), (vec![true], vec![field], Some(HALF)));
        // the timer redraws only the field: off, and on again after another half
        assert_eq!(frame(&mut c, t0, HALF + ms(2), Some(HALF), field, &[field]), (vec![false], vec![field], Some(HALF * 2)));
        assert_eq!(frame(&mut c, t0, HALF * 2 + ms(1), Some(HALF), field, &[field]), (vec![true], vec![field], Some(HALF * 3)));
        // a key: solid again from that moment
        c.restart();
        let (seen, _, due) = frame(&mut c, t0, HALF * 2 + ms(100), Some(HALF), field, &[field]);
        assert_eq!((seen, due), (vec![true], Some(HALF * 3 + ms(100))));
        // the focus leaves: no box, no timer
        assert_eq!(frame(&mut c, t0, HALF * 3, Some(HALF), win(), &[]), (vec![], vec![], None));
    }

    #[test]
    fn a_frame_that_misses_the_box_keeps_its_blink() {
        let (mut c, t0) = (Clock::default(), Instant::now());
        let field = Rect::new(10.0, 10.0, 200.0, 30.0);
        let toast = Rect::new(300.0, 500.0, 200.0, 40.0);
        frame(&mut c, t0, ms(0), Some(HALF), field, &[field]);
        // a toast's frame between: the caret is not drawn, but its blink goes on
        assert_eq!(frame(&mut c, t0, ms(200), Some(HALF), toast, &[field]), (vec![], vec![field], Some(HALF)));
        assert_eq!(frame(&mut c, t0, HALF, Some(HALF), field, &[field]).0, vec![false]);
    }

    #[test]
    fn a_frame_that_redraws_one_box_keeps_the_other() {
        let (mut c, t0) = (Clock::default(), Instant::now());
        let (a, b) = (Rect::new(10.0, 10.0, 100.0, 20.0), Rect::new(600.0, 500.0, 100.0, 20.0));
        frame(&mut c, t0, ms(0), Some(HALF), win(), &[a, b]);
        // a frame that draws only `a`: `b` still blinks at the next toggle
        assert_eq!(frame(&mut c, t0, ms(100), Some(HALF), a, &[a, b]), (vec![true], vec![a, b], Some(HALF)));
        // a frame that redraws `b` without a caret (its box lost the keyboard) drops it
        assert_eq!(frame(&mut c, t0, ms(200), Some(HALF), win(), &[a]).1, vec![a]);
    }

    #[test]
    fn only_what_can_be_seen_is_redrawn_and_a_box_out_of_sight_schedules_nothing() {
        let (mut c, t0) = (Clock::default(), Instant::now());
        // half out of the window: the part inside
        let half_out = Rect::new(700.0, 580.0, 200.0, 40.0);
        assert_eq!(frame(&mut c, t0, ms(0), Some(HALF), win(), &[half_out]).1, vec![Rect::new(700.0, 580.0, 100.0, 20.0)]);
        // wholly out (a title scrolled away): its phase, but no redraw and no timer
        let gone = Rect::new(10.0, -60.0, 200.0, 40.0);
        c.begin(t0 + ms(10), Some(HALF), true, win());
        assert!(c.on(true, gone));
        assert_eq!((c.end(win()), c.rects()), (None, &[][..]));
        // a box clipped to its own view first ([`clip`]) is gone when the view does not show it
        assert_eq!(clip(Rect::new(10.0, 10.0, 100.0, 30.0), Rect::new(0.0, 100.0, 300.0, 300.0)), Rect::default());
        // two boxes stay two rectangles, not their union
        let (a, b) = (Rect::new(10.0, 10.0, 100.0, 20.0), Rect::new(600.0, 500.0, 100.0, 20.0));
        assert_eq!(frame(&mut c, t0, ms(20), Some(HALF), win(), &[a, b]).1, vec![a, b]);
    }

    #[test]
    fn steady_without_the_keyboard_without_a_blink_time_or_in_the_background() {
        let field = Rect::new(10.0, 10.0, 200.0, 30.0);
        let (mut c, t0) = (Clock::default(), Instant::now());
        // a window without the keyboard shows no caret and schedules nothing
        c.begin(t0, Some(HALF), false, win());
        assert!(!c.on(true, field));
        assert_eq!(c.end(field), None);
        // no blink time (reduced motion, blinking off, the background window): on, no timer
        for t in [0, 600, 1200] {
            assert_eq!(frame(&mut c, t0, ms(t), None, field, &[field]), (vec![true], vec![field], None));
        }
        assert_eq!(frame(&mut c, t0, ms(1300), Some(Duration::ZERO), field, &[field]), (vec![true], vec![field], None));
    }
}
