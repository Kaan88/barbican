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
//! The toolkit's text area draws its caret as tall as its line, leading and all, at the default
//! line height, and (since toolkit K-caret, #182) 1.25em tall centred on the line under a line
//! height of the caller's: with the composer's 1.6 that is 17.5 px over 14 px text, its top 2 px
//! above the letters. [`draw_area`] draws the text area with no caret and puts one as tall as the
//! text on the text instead: the mockups' caret (`docs/mockups/kit.css` `.caret`), 1 px wide,
//! 1.15em tall, standing on the text's bottom ([`text_caret`], on the line box [`area_line`]
//! gives back from the toolkit's caret).

use std::cell::RefCell;
use std::time::{Duration, Instant};

use mdshared_ui::gfx::{Painter, Rect};
use mdshared_ui::textarea::{Area, AreaColors, TextArea};

/// The host timer of the blink: `Shell::timer_fired` asks for [`rects`] to be drawn again.
pub const TIMER: &str = "mdmail.caret";

/// A caret's height as a multiple of the text size (the mockups' `.caret`, 1.15em).
pub const TEXT_HEIGHT: f32 = 1.15;

/// The text's own height, ascent and descent, as a multiple of its size (Segoe UI's 2210 and
/// 514 units of 2048): the box a line's leading is shared out around.
pub const TEXT_BOX: f32 = 1.33;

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

/// A caret as tall as text of `size` (1.15em), standing on the bottom of the text's box in the
/// middle of `line` (the caret the toolkit's text area gives, as tall as its line, leading and
/// all), on whole device pixels at `scale`.
pub fn text_caret(line: Rect, size: f32, scale: f32) -> Rect {
    let s = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let h = (size * TEXT_HEIGHT).min(line.h).max(0.0);
    let bottom = line.y + (line.h + (size * TEXT_BOX).min(line.h)) / 2.0;
    let top = ((bottom - h) * s).round() / s;
    let h = ((h * s).round() / s).max(1.0 / s);
    Rect::new(line.x, top, line.w, h)
}

/// The toolkit's default line height (`textarea::layout::LINE`, not exported): at it a text area's
/// caret is its whole line box.
pub const AREA_LINE: f32 = 1.45;

/// The line box the caret `caret` of a text area stands in, from that caret as the toolkit gives
/// it (`TextArea::draw`, `caret_rect`) at text `size` and line height `multiple`: the caret itself
/// at the default line height, else the line `size * multiple` tall the toolkit centred its
/// 1.25em caret on (K-caret, #182). What a line's own drawing is placed by (the composer's
/// suggestion) and [`text_caret`] start from this box, as they did when the caret was the line.
pub fn line_of(caret: Rect, size: f32, multiple: f32) -> Rect {
    if (multiple - AREA_LINE).abs() < 1e-6 || !size.is_finite() || !multiple.is_finite() { return caret; }
    let lh = size * multiple;
    let h = (size * 1.25).min(lh).max(0.0);
    Rect::new(caret.x, caret.y - (lh - h) / 2.0, caret.w, lh)
}

/// [`line_of`] for the caret of `ta`.
pub fn area_line(ta: &TextArea, caret: Rect, size: f32) -> Rect { line_of(caret, size, ta.line_height_multiple()) }

/// The toolkit's [`TextArea::draw`] with a caret as tall as the text ([`text_caret`]) in place of
/// its own. Returns that caret's rectangle in window coordinates (the input method's place),
/// whether or not the blink shows it.
pub fn draw_area(p: &mut Painter, ta: &mut TextArea, area: Area, colors: &AreaColors, focused: bool, caret_on: bool) -> Option<Rect> {
    draw_area_lined(p, ta, area, colors, focused, caret_on).map(|l| l.1)
}

/// [`draw_area`], also giving the caret's line as the text area has it (its top is the value the
/// line was drawn at): (line, caret). What is drawn after the caret as the line's own text (the
/// composer's suggestion) is placed by the line, not by the rounded caret.
pub fn draw_area_lined(p: &mut Painter, ta: &mut TextArea, area: Area, colors: &AreaColors, focused: bool, caret_on: bool) -> Option<(Rect, Rect)> {
    let caret = ta.draw(p, area, colors, focused, false)?;
    let line = area_line(ta, caret, area.size);
    let c = text_caret(line, area.size, p.scale);
    if focused && caret_on && (!ta.has_selection() || ta.preedit().is_some()) && c.bottom() > area.rect.y && c.y < area.rect.bottom() {
        let old = p.clip(area.rect);
        p.fill(c, colors.caret);
        p.restore(old);
    }
    Some((line, c))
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

    /// The toolkit's caret under a line height of the caller's is 1.25em centred on the line; the
    /// line given back is the line box (its pitch is the line height) and the caret mdmail draws on
    /// it is the one it drew when the toolkit's caret was the whole line.
    #[test]
    fn the_line_comes_back_from_the_toolkits_caret() {
        let mut bmp = mdshared_text::Bitmap::new(300, 200);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let colors = AreaColors::from_palette(&mdshared_ui::theme::LIGHT);
        let area = Area::new(Rect::new(10.0, 10.0, 280.0, 180.0), mdshared_ui::gfx::Face::Ui, 14.0, 1.0);
        let mut ta = TextArea::with_text("one
two").line_height(1.6);
        ta.set_caret(0);
        let c0 = ta.draw(&mut p, area, &colors, true, false).unwrap();
        ta.set_caret(5);
        let c1 = ta.draw(&mut p, area, &colors, true, false).unwrap();
        // the toolkit's caret: 1.25em, centred on the line
        assert!((c0.h - 17.5).abs() < 0.01, "{c0:?}");
        // the line given back is centred where the toolkit's line is (its caret is centred on it),
        // with the line height's pitch; parley's own box may be a fraction shorter (22 here, the
        // second line starts 22 px lower), which moves nothing mdmail draws: the caret stands on
        // the text's box around the line's middle (both lines alike)
        for c in [c0, c1] {
            let l = area_line(&ta, c, 14.0);
            assert!((l.h - 22.4).abs() < 0.01 && (l.cy() - c.cy()).abs() < 0.01, "{l:?} {c:?}");
            let t = text_caret(l, 14.0, 1.0);
            assert!((t.h - 16.0).abs() < 0.01, "{t:?}");
            assert!((t.bottom() - (c.cy() + 14.0 * TEXT_BOX / 2.0)).abs() <= 0.5, "{t:?} {c:?}");
        }
        assert!(c1.y > c0.y + 20.0);
        // the default line height: the toolkit's caret is the line, and stays so
        let mut d = TextArea::with_text("one");
        d.set_caret(0);
        let cd = d.draw(&mut p, area, &colors, true, false).unwrap();
        assert_eq!(area_line(&d, cd, 14.0), cd);
        assert!(cd.h >= 14.0 * TEXT_BOX && cd.h <= 14.0 * AREA_LINE + 0.5, "the whole line: {cd:?}");
    }

    #[test]
    fn the_caret_is_as_tall_as_the_text_and_stands_on_its_bottom() {
        // the composer's body: 14 px text on 1.6 lines, the toolkit's caret a whole line tall
        // (22.4 px); the mockups' is 1.15em (16 px) on the bottom of the text's box (the line's
        // middle and half of 1.33em: 120.5)
        let line = Rect::new(20.0, 100.0, 1.0, 14.0 * 1.6);
        let c = text_caret(line, 14.0, 1.0);
        assert_eq!((c.x, c.w), (20.0, 1.0));
        assert!((c.h - 16.0).abs() < 0.01, "{c:?}");
        assert!((c.bottom() - 120.5).abs() <= 0.5, "{c:?}");
        assert!(c.y > line.y && c.bottom() < line.bottom(), "{c:?}");
        // at 150%: whole device pixels
        let c = text_caret(line, 14.0, 1.5);
        let whole = |v: f32| (v - v.round()).abs() < 1e-3;
        assert!(whole(c.y * 1.5) && whole(c.h * 1.5), "{c:?}");
        // a line shorter than the text keeps the line's height
        assert_eq!(text_caret(Rect::new(0.0, 0.0, 1.0, 12.0), 14.0, 1.0), Rect::new(0.0, 0.0, 1.0, 12.0));
    }
}
