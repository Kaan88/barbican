//! The drop shadows mdmail casts, in one place. Each is the toolkit's stepped shadow
//! (`Painter::shadow_with`) at that step's factor of the old strength; the toolkit multiplies every
//! shadow it draws (these, its menus, dialogs, tips, toasts, the palette, date pickers, a
//! client-drawn window shadow) by its one process-wide knob, `gfx::set_shadow_scale`, set here to
//! `SHADOW_SCALE` ([`install`]). docs/mockups/tokens.css (`--shadow-scale`, `--shadow-popup`,
//! `--shadow-dialog`) follows these.
//!
//! Since toolkit #187 that knob is exact: the shadow at 0.7 is 70% as dark as the shadow at 1, on a
//! light page and a dark one. Until v30-pin it truncated each box's alpha (50% in light, 73-100% in
//! dark at 0.7), so mdmail drew its own share of the boxes and its own menu, dialog and tip shadows;
//! the tests below hold the toolkit's result to that box share, which is what shipped.
use mdshared_ui::gfx::{Painter, Rect};

/// How strong every shadow is, relative to the old (plain, full strength) one. The owner asked for
/// about 70%. The toolkit's global shadow scale (K-shadow) is set to this ([`install`]).
pub const SHADOW_SCALE: f32 = 0.7;

/// Sets the toolkit's process-wide shadow scale to [`SHADOW_SCALE`], once at start: every shadow,
/// the ones cast here included, follows it.
pub fn install() { mdshared_ui::gfx::set_shadow_scale(SHADOW_SCALE); }

/// A small thing set on the page: a status pill, a list under a field (x the old strength).
pub const LOW: f32 = 1.0;
/// A popover or card: the sign-in card, suggestion lists, panels.
pub const MID: f32 = 1.0;
/// A panel over a dimmed window (the pickers).
pub const HIGH: f32 = 1.0;
/// The inline composer card: .4 of the old strength. Since toolkit #195 a strength other than 1
/// draws as the old shadow did at it, and the global scale takes its share of that: at
/// `SHADOW_SCALE` this is 98% of the box share mdmail drew (measured 2026-12-03: light 0.337 of
/// the shadow at 1 against 0.343, dark 0.681 against 0.694 on #202020), on both themes with one
/// number again (at 752c30a it took 0.5 light / 1.0 dark).
pub const CARD: f32 = 0.4;
/// A menu (`menu::Look::shadow_strength`, the plain shadow).
pub const MENU: f32 = 1.0;

/// A menu's `Look::shadow_strength`: the menu step alone, as the toolkit applies its own global
/// scale (`install`) on top; times `SHADOW_SCALE` here as well would be 0.49.
pub fn menu_strength() -> f32 { MENU }

/// The look of a text field's or text area's right-click menu (`FieldInput::menu_look`,
/// `TextArea::menu_look`): the rounded menu with the toolkit's plain shadow at the menu step,
/// drawn where the toolkit placed it (`FieldInput::draw_menu`, `TextArea::draw_menu`).
pub fn menu_look() -> mdshared_ui::menu::Look { let mut l = mdshared_ui::menu::Look::ROUNDED; l.shadow = true; l.shadow_strength = menu_strength(); l.soft_shadow = false; l }

fn cast(p: &mut Painter, r: Rect, radius: f32, dark: bool, k: f32) { p.shadow_with(r, radius, dark, k); }

pub fn low(p: &mut Painter, r: Rect, radius: f32, dark: bool) { cast(p, r, radius, dark, LOW); }
pub fn mid(p: &mut Painter, r: Rect, radius: f32, dark: bool) { cast(p, r, radius, dark, MID); }
pub fn high(p: &mut Painter, r: Rect, radius: f32, dark: bool) { cast(p, r, radius, dark, HIGH); }
/// The inline composer card's shadow.
pub fn card(p: &mut Painter, r: Rect, radius: f32, dark: bool) { cast(p, r, radius, dark, CARD); }

/// A dialog card: the toolkit's card, footer and shadow (twice on a dark page), at the global
/// scale. Returns the footer rectangle.
pub fn dialog_card(p: &mut Painter, pal: &mdshared_ui::theme::Palette, r: Rect) -> Rect {
    mdshared_ui::overlay::draw_dialog_card(p, pal, r)
}

/// The toolkit's shadow scale is one process-wide knob (`gfx::set_shadow_scale`, which `install`
/// sets in the window). A test that measures under it, or that draws pictures it compares (the
/// settings wiring's before / after pages), holds this lock: one such test at a time, the scale
/// put back to 1 when it ends.
#[cfg(test)]
pub(crate) mod scale_lock {
    static SCALE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The scale set to `k` while it is held; 1 again when it goes.
    pub(crate) struct Scale(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

    impl Scale {
        pub(crate) fn set(k: f32) -> Scale {
            let g = SCALE.lock().unwrap_or_else(|e| e.into_inner());
            mdshared_ui::gfx::set_shadow_scale(k);
            Scale(g)
        }
    }

    impl Drop for Scale {
        fn drop(&mut self) { mdshared_ui::gfx::set_shadow_scale(1.0); }
    }

    /// The lock at the scale tests are drawn at (1), for a test that compares pictures.
    pub(crate) fn hold() -> Scale { Scale::set(1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shadow_is_a_factor_of_the_old_one_and_the_scale_is_the_one_knob() {
        assert!((0.0..=1.0).contains(&SHADOW_SCALE));
        for k in [LOW, MID, HIGH, CARD, MENU] { assert!(k > 0.0 && k <= 1.0); }
        // the toolkit scales a menu's own shadow by its global knob: no second SHADOW_SCALE here
        assert_eq!(menu_look().shadow_strength, MENU);
        assert!(menu_look().shadow && !menu_look().soft_shadow);
    }

    /// The shadow mdmail drew itself until v30-pin, frozen: the old per-box alpha at step `k` on
    /// `scale` of the ten boxes, spread evenly from the outside in (the toolkit's knob truncated
    /// each box's alpha then, so a share of the boxes was the only even way to 70%).
    fn old_cast(p: &mut Painter, r: Rect, radius: f32, dark: bool, k: f32, scale: f32) {
        let keeps = |i: i32| { let n = 10 - i + 1; let upto = |n: i32| (scale * n as f32).round() as i32; upto(n) > upto(n - 1) };
        let strength = if dark { 0.024 } else { 0.010 } * k.min(4.0);
        for i in (1..=10).rev() {
            if !keeps(i) { continue; }
            let d = i as f32 * 1.4;
            p.rbox_a(Rect::new(r.x - d, r.y - d + 3.0, r.w + 2.0 * d, r.h + 2.0 * d), radius + d, [0, 0, 0], strength);
        }
    }

    /// Total darkness `draw` adds around a card on `bg` (the card itself not counted).
    fn darkness(bg: u8, draw: impl Fn(&mut Painter, Rect)) -> i64 {
        let (w, h) = (160u32, 120u32);
        let mut bmp = mdshared_text::Bitmap::new(w, h);
        bmp.clear([bg, bg, bg]);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        {
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            draw(&mut p, Rect::new(40.0, 30.0, 80.0, 50.0));
        }
        let mut sum = 0i64;
        for y in 0..h as usize { for x in 0..w as usize {
            if (40..120).contains(&x) && (33..83).contains(&y) { continue; }
            sum += bg as i64 - bmp.pixels[(y * w as usize + x) * 4 + 1] as i64;
        } }
        sum
    }

    use super::scale_lock::Scale;

    /// Darkness of `draw` with the toolkit's global scale at `scale` (the real knob, as the window
    /// runs: `install`).
    fn under(scale: f32, bg: u8, draw: impl Fn(&mut Painter, Rect)) -> i64 {
        let _g = Scale::set(scale);
        darkness(bg, draw)
    }

    const LIGHT: [u8; 3] = [233, 250, 255];
    const DARK: [u8; 3] = [32, 40, 46];

    #[test]
    fn the_toolkit_shadow_at_the_scale_is_that_share_of_the_shadow_at_one() {
        for (dark, bgs) in [(false, LIGHT), (true, DARK)] {
            for bg in bgs {
                let one = under(1.0, bg, |p, r| mid(p, r, 8.0, dark));
                let now = under(SHADOW_SCALE, bg, |p, r| mid(p, r, 8.0, dark));
                let ratio = now as f32 / one as f32;
                assert!((ratio - SHADOW_SCALE).abs() <= 0.03, "dark {dark} bg {bg}: ratio {ratio}");
            }
        }
    }

    /// The toolkit's shadow at a strength `k` under the global scale gives what mdmail's own box
    /// share gave at that `k` (the look shipped before v30-pin). Measured on 0ac7189 (toolkit
    /// #195: a strength other than 1 draws the old shadow at it, the scale takes its share), as a
    /// share of the box share, light bg 233 / 255 and dark bg 32 / 46:
    /// popup (1): 1.009 / 1.009, 0.981 / 0.915; card (.4): 0.981 everywhere; menu soft (.5):
    /// 0.981 everywhere; menu strong (2): 0.964 / 0.987, 0.917 / 0.947. A dark dialog's double
    /// shadow 98%. Light 0.708 of the shadow at 1 at the scale, dark 0.688-0.693.
    #[test]
    fn the_toolkit_shadow_matches_the_box_share_mdmail_drew() {
        let close = |a: i64, b: i64, tol: f32, what: &str| {
            let r = a as f32 / b as f32;
            assert!((r - 1.0).abs() <= tol, "{what}: toolkit {a}, box share {b} ({r})");
        };
        // (strength, what it is, tolerance): the popup step, the composer card, the menuShadow
        // setting's soft and strong (`Shell::shadow_strength`)
        let steps = [(MID, "popup", 0.03), (CARD, "card", 0.03), (0.5, "menu soft", 0.03), (2.0, "menu strong", 0.09)];
        for (dark, bgs) in [(false, LIGHT), (true, DARK)] {
            for bg in [bgs[0], bgs[1]] {
                for (k, what, tol) in steps {
                    close(under(SHADOW_SCALE, bg, |p, r| p.shadow_with(r, 8.0, dark, k)), darkness(bg, |p, r| old_cast(p, r, 8.0, dark, k, SHADOW_SCALE)), tol, &format!("{what} dark {dark} bg {bg}"));
                }
            }
        }
        // the composer card as drawn
        close(under(SHADOW_SCALE, 233, |p, r| card(p, r, 8.0, false)), darkness(233, |p, r| old_cast(p, r, 8.0, false, CARD, SHADOW_SCALE)), 0.03, "card()");
        // a dialog's shadow, twice on a dark page (the toolkit's dialog card and mdmail's old one)
        for bg in DARK {
            // the toolkit's dialog card casts its shadow twice on a dark page, under its frame
            let tk = under(SHADOW_SCALE, bg, |p, r| { p.shadow_with(r, 10.0, true, 1.0); p.shadow_with(r, 10.0, true, 1.0); });
            let old = darkness(bg, |p, r| { old_cast(p, r, 10.0, true, 1.0, SHADOW_SCALE); old_cast(p, r, 10.0, true, 1.0, SHADOW_SCALE); });
            close(tk, old, 0.07, &format!("dialog bg {bg}"));
        }
    }

    /// A strength other than 1 is the old shadow at it, the scale on top (toolkit #195): the
    /// card's .4 is about half the shadow at 1 in light and nearly all of it on a dark page, as it
    /// always was; strong (2) is darker than normal on both.
    #[test]
    fn strengths_keep_their_old_shape_under_the_scale() {
        let share = |dark: bool, bg: u8, k: f32| under(SHADOW_SCALE, bg, |p, r| p.shadow_with(r, 8.0, dark, k)) as f32 / under(1.0, bg, |p, r| p.shadow_with(r, 8.0, dark, 1.0)) as f32;
        let card_light = share(false, 233, CARD);
        assert!((card_light - 0.337).abs() < 0.02, "{card_light}");
        let card_dark = share(true, 32, CARD);
        assert!((card_dark - 0.681).abs() < 0.02, "{card_dark}");
        assert!(share(false, 233, 2.0) > share(false, 233, 1.0) && share(true, 32, 2.0) > share(true, 32, 1.0));
    }

    #[test]
    fn the_inline_card_keeps_a_shadow_in_light() {
        assert!(under(SHADOW_SCALE, 251, |p, r| card(p, r, 8.0, false)) > 0);
    }
}
