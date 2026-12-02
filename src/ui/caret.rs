//! The text caret of the boxes mdmail draws itself: the composer's rows and body, the pages'
//! fields and notes, the settings form. (The search box, its panel, the sign-in form and the
//! folder rename field ask the toolkit's per-field blink, `blink_caret`, themselves.)
//!
//! One blink for the window, on the toolkit's animator: a caret is on for the system's blink time
//! and off for as long, so the window wakes twice a second while a box has the keyboard and
//! sleeps otherwise. It is solid with reduced motion and when the system's blinking is off, and
//! starts again, on, after every key and press (`restart`), so it stays solid while the user
//! types or moves it. The window draws only what is damaged: each frame names the boxes that
//! showed a caret (`end`), and the blink's next frame redraws just those.
//!
//! The toolkit's text area draws its caret as tall as its line, leading and all: with the
//! composer's 1.6 line height that is nearly twice the text. [`draw_area`] draws the text area
//! with no caret and puts one as tall as the text on the text instead: the mockups' caret
//! (`docs/mockups/kit.css` `.caret`), 1 px wide, 1.15em tall, standing on the text's bottom.

use std::cell::RefCell;
use std::time::Duration;

use mdshared_ui::anim::Animator;
use mdshared_ui::gfx::{Painter, Rect};
use mdshared_ui::textarea::{Area, AreaColors, TextArea};

/// The animator's name for the window's caret blink.
pub const BLINK: &str = "mdmail-caret";

/// A caret's height as a multiple of the text size (the mockups' `.caret`, 1.15em).
pub const TEXT_HEIGHT: f32 = 1.15;

/// The text's own height, ascent and descent, as a multiple of its size (Segoe UI's 2210 and
/// 514 units of 2048): the box a line's leading is shared out around.
pub const TEXT_BOX: f32 = 1.33;

/// The blink of one window, frame by frame.
#[derive(Debug, Default)]
pub struct Clock {
    /// The blink's phase this frame.
    on: bool,
    /// The animator was asked this frame.
    asked: bool,
    /// The window has the keyboard (or is the automation's background window).
    window: bool,
    /// The boxes that showed a caret this frame.
    shown: Option<Rect>,
    /// The region the last frame kept blinking.
    last: Option<Rect>,
}

impl Clock {
    /// At the start of a draw: the blink's phase, asked of the animator only when the last frame
    /// had a caret (a frame that shows the first one has it on).
    pub fn begin(&mut self, anim: &mut Animator, blink: Option<Duration>, window: bool) {
        self.window = window;
        self.shown = None;
        self.asked = window && self.last.is_some();
        self.on = if self.asked { ask(anim, blink) } else { true };
    }

    /// Whether the caret of a box at `r` that has the keyboard (`focused`) is drawn now. A box
    /// that asks is redrawn when the blink next changes.
    pub fn on(&mut self, focused: bool, r: Rect) -> bool {
        if !focused || !self.window { return false; }
        self.shown = Some(self.shown.map_or(r, |s| union(s, r)));
        self.on
    }

    /// At the end of a draw that redrew `damage`: the region the blink's next frame must redraw,
    /// if any. A frame that did not reach the caret (a toast's) keeps the last one blinking.
    pub fn end(&mut self, anim: &mut Animator, blink: Option<Duration>, damage: Rect) -> Option<Rect> {
        let kept = self.last.filter(|l| self.window && !meets(damage, *l));
        let region = self.shown.or(kept);
        if region.is_some() && !self.asked { ask(anim, blink); }
        self.last = region;
        region
    }
}

/// The blink's phase, on the animator (steadily on when the system does not blink).
fn ask(anim: &mut Animator, blink: Option<Duration>) -> bool {
    match blink {
        Some(half) => {
            anim.ungroup();
            anim.blink(BLINK, half, half)
        }
        None => true,
    }
}

/// The blink starts again, on: after a key, typed text or a press.
pub fn restart(anim: &mut Animator) { anim.forget(BLINK); }

thread_local! {
    static CLOCK: RefCell<Clock> = RefCell::new(Clock::default());
}

/// [`Clock::begin`] of the window's clock.
pub fn begin(anim: &mut Animator, blink: Option<Duration>, window: bool) { CLOCK.with(|c| c.borrow_mut().begin(anim, blink, window)); }

/// [`Clock::on`] of the window's clock.
pub fn on(focused: bool, r: Rect) -> bool { CLOCK.with(|c| c.borrow_mut().on(focused, r)) }

/// [`Clock::end`] of the window's clock.
pub fn end(anim: &mut Animator, blink: Option<Duration>, damage: Rect) -> Option<Rect> { CLOCK.with(|c| c.borrow_mut().end(anim, blink, damage)) }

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

/// The toolkit's [`TextArea::draw`] with a caret as tall as the text ([`text_caret`]) in place of
/// its own. Returns that caret's rectangle (the input method's place), whether or not the blink
/// shows it.
pub fn draw_area(p: &mut Painter, ta: &mut TextArea, area: Area, colors: &AreaColors, focused: bool, caret_on: bool) -> Option<Rect> {
    let line = ta.draw(p, area, colors, focused, false)?;
    let c = text_caret(line, area.size, p.scale);
    if focused && caret_on && (!ta.has_selection() || ta.preedit().is_some()) && c.bottom() > area.rect.y && c.y < area.rect.bottom() {
        let old = p.clip(area.rect);
        p.fill(c, colors.caret);
        p.restore(old);
    }
    Some(c)
}

fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
}

fn meets(a: Rect, b: Rect) -> bool { a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom() }

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const HALF: Duration = Duration::from_millis(530);

    fn ms(n: u64) -> Duration { Duration::from_millis(n) }

    /// One frame at `t` that draws `damage` and the boxes in `boxes` (each with the keyboard):
    /// the phase each box saw, the region to redraw, and the animator's deadline.
    fn frame(a: &mut Animator, c: &mut Clock, t0: Instant, t: Duration, damage: Rect, boxes: &[Rect]) -> (Vec<bool>, Option<Rect>, Option<Duration>) {
        a.begin_frame(t0 + t);
        c.begin(a, Some(HALF), true);
        let seen = boxes.iter().filter(|r| meets(damage, **r)).map(|r| c.on(true, *r)).collect();
        let region = c.end(a, Some(HALF), damage);
        (seen, region, a.end_frame().map(|d| d - t0))
    }

    #[test]
    fn a_focused_box_blinks_twice_a_second_and_sleeps_without_one() {
        let (mut a, mut c, t0) = (Animator::new(), Clock::default(), Instant::now());
        let field = Rect::new(10.0, 10.0, 200.0, 30.0);
        let all = Rect::new(0.0, 0.0, 800.0, 600.0);
        // the first frame shows it, and the next is due when it turns off
        assert_eq!(frame(&mut a, &mut c, t0, ms(0), all, &[field]), (vec![true], Some(field), Some(HALF)));
        // only the field is redrawn then: off, and on again after another half
        assert_eq!(frame(&mut a, &mut c, t0, HALF, field, &[field]), (vec![false], Some(field), Some(HALF * 2)));
        assert_eq!(frame(&mut a, &mut c, t0, HALF * 2, field, &[field]), (vec![true], Some(field), Some(HALF * 3)));
        // a key: solid again from that moment
        restart(&mut a);
        let (seen, _, due) = frame(&mut a, &mut c, t0, HALF * 2 + ms(100), field, &[field]);
        assert_eq!(seen, vec![true]);
        assert_eq!(due, Some(HALF * 3 + ms(100)));
        // the focus leaves: one more frame forgets it, then nothing wakes the window
        assert_eq!(frame(&mut a, &mut c, t0, HALF * 3, all, &[]), (vec![], None, Some(HALF * 3 + ms(100))));
        assert_eq!(frame(&mut a, &mut c, t0, HALF * 3 + ms(100), all, &[]), (vec![], None, None));
    }

    #[test]
    fn a_frame_that_misses_the_box_keeps_its_blink() {
        let (mut a, mut c, t0) = (Animator::new(), Clock::default(), Instant::now());
        let field = Rect::new(10.0, 10.0, 200.0, 30.0);
        let toast = Rect::new(300.0, 500.0, 200.0, 40.0);
        frame(&mut a, &mut c, t0, ms(0), field, &[field]);
        // a toast's frame between: the caret is not drawn, but its blink goes on
        assert_eq!(frame(&mut a, &mut c, t0, ms(200), toast, &[field]), (vec![], Some(field), Some(HALF)));
        assert_eq!(frame(&mut a, &mut c, t0, HALF, field, &[field]).0, vec![false]);
    }

    #[test]
    fn no_blink_without_the_keyboard_with_reduced_motion_or_when_the_system_does_not_blink() {
        let field = Rect::new(10.0, 10.0, 200.0, 30.0);
        let (mut a, mut c, t0) = (Animator::new(), Clock::default(), Instant::now());
        // a window in the background shows no caret and asks for nothing
        a.begin_frame(t0);
        c.begin(&mut a, Some(HALF), false);
        assert!(!c.on(true, field));
        assert_eq!(c.end(&mut a, Some(HALF), field), None);
        assert_eq!(a.end_frame(), None);
        // reduced motion: on, and no frame asked for
        a.set_system_reduced(true);
        for t in [0, 600, 1200] {
            assert_eq!(frame(&mut a, &mut c, t0, ms(t), field, &[field]), (vec![true], Some(field), None));
        }
        // the system's blinking switched off (no time): the same
        let (mut a, mut c) = (Animator::new(), Clock::default());
        for t in [0u64, 600, 1200] {
            a.begin_frame(t0 + ms(t));
            c.begin(&mut a, None, true);
            assert!(c.on(true, field));
            c.end(&mut a, None, field);
            assert_eq!(a.end_frame(), None);
        }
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
