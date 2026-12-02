//! The drop shadows mdmail casts, in one place. Each is the toolkit's plain stepped shadow
//! (`Painter::shadow_with`, what every popup had before) at that step's factor of the old strength,
//! times `SHADOW_SCALE`: the one knob for how strong every shadow is (1.0 is the old strength).
//! docs/mockups/tokens.css (`--shadow-scale`, `--shadow-popup`, `--shadow-dialog`) follows these.
//!
//! The toolkit's own shadows (toasts, its tips, the palette, the Settings form's dropdown, date
//! pickers, a client-drawn window shadow) take the same scale through its one process-wide knob,
//! `gfx::set_shadow_scale` ([`install`]). The shadows cast here draw their boxes with `rbox_a`, so
//! that knob does not reach them (no double scaling), and they stay here because the toolkit
//! scales the per-box alpha, which it truncates to whole /256: measured at 0.7 its shadow is 50%
//! in light and 73-100% in dark, where the share of boxes below is 70% on both.
use mdshared_ui::gfx::{Painter, Rect};

/// How strong every shadow is, relative to the old (plain, full strength) one. The owner asked for
/// about 70%. The toolkit's global shadow scale (K-shadow) is set to this too ([`install`]).
pub const SHADOW_SCALE: f32 = 0.7;

/// Sets the toolkit's process-wide shadow scale to [`SHADOW_SCALE`], once at start, so the shadows
/// mdmail does not draw itself follow the same knob.
pub fn install() { mdshared_ui::gfx::set_shadow_scale(SHADOW_SCALE); }

/// A small thing set on the page: a status pill, a list under a field (x the old strength).
pub const LOW: f32 = 1.0;
/// A popover or card: the sign-in card, suggestion lists, panels.
pub const MID: f32 = 1.0;
/// A panel over a dimmed window (the pickers).
pub const HIGH: f32 = 1.0;
/// The inline composer card, which was already drawn at .4 of the old strength.
pub const CARD: f32 = 0.4;
/// A dialog card (the toolkit's own dialog shadow: the old strength, twice on a dark page).
pub const DIALOG: f32 = 1.0;
/// A menu (`menu::Look::shadow_strength`, the plain shadow).
pub const MENU: f32 = 1.0;

/// A menu's `Look::shadow_strength`: the menu step alone, as the toolkit applies its own global
/// scale (`install`) on top; times `SHADOW_SCALE` here as well would be 0.49.
pub fn menu_strength() -> f32 { MENU }

/// The look of a text field's or text area's right-click menu (`FieldInput::menu_look`,
/// `TextArea::menu_look`): the rounded menu at the menu shadow, as `Shell.menu` is drawn.
pub fn menu_look() -> mdshared_ui::menu::Look { let mut l = mdshared_ui::menu::Look::ROUNDED; l.shadow_strength = menu_strength(); l.soft_shadow = false; l }

/// The toolkit's shadow is ten nested boxes, each blended at a whole-number alpha (`a * 256`
/// truncated) with an integer `>> 8`, so a smaller strength moves in coarse steps: 0.7 of light's
/// 2/256 is 1/256 (50%), and on a dark page every step darkens by about 1 either way. So the scale
/// is applied here by drawing a share of the boxes at the old per-box alpha (`SHADOW_SCALE` of the
/// ten, spread evenly from the outside in), which is linear on any background.
const BOXES: i32 = 10;

/// Whether box `i` (10 outermost .. 1 innermost) is drawn at `scale`: the running count of drawn
/// boxes from the outside stays at `round(scale * boxes so far)`.
fn keeps(i: i32, scale: f32) -> bool {
    let n = BOXES - i + 1; // boxes counted from the outside, this one included
    let upto = |n: i32| (scale * n as f32).round() as i32;
    upto(n) > upto(n - 1)
}

/// The shadow at step `k` of the old strength, `SHADOW_SCALE` of its boxes: `Painter::shadow_with`
/// with the box loop drawn here.
fn cast(p: &mut Painter, r: Rect, radius: f32, dark: bool, k: f32) { cast_at(p, r, radius, dark, k, SHADOW_SCALE); }

fn cast_at(p: &mut Painter, r: Rect, radius: f32, dark: bool, k: f32, scale: f32) {
    let base: f32 = if dark { 0.024 } else { 0.010 };
    let strength = base * k.min(4.0);
    if k.is_nan() || k <= 0.0 { return; }
    for i in (1..=BOXES).rev() {
        if !keeps(i, scale) { continue; }
        let d = i as f32 * 1.4;
        let rr = Rect::new(r.x - d, r.y - d + 3.0, r.w + 2.0 * d, r.h + 2.0 * d);
        p.rbox_a(rr, radius + d, [0, 0, 0], strength);
    }
}

/// A menu's shadow, for the window's menu (drawn with `Look::shadow` off so this one is the
/// shadow). The toolkit's own menu shadow can only be set by `shadow_strength`, which steps coarsely.
pub fn menu(p: &mut Painter, r: Rect, radius: f32, dark: bool) { cast(p, r, radius, dark, MENU); }

/// The same at the Settings > Appearance menu shadow (1 normal, 0 none, 0.5 soft, 2 strong).
pub fn menu_at(p: &mut Painter, r: Rect, radius: f32, dark: bool, strength: f32) { cast(p, r, radius, dark, MENU * strength.max(0.0)); }

/// A text field's right-click menu, drawn with the shadow cast here (`FieldInput::draw_menu` would
/// use the toolkit's, which steps coarsely at a strength under 1). Same as the window's menu.
pub fn draw_field_menu(input: &mut mdshared_ui::textfield::FieldInput, p: &mut Painter, pal: &mdshared_ui::theme::Palette, window: Rect) {
    if let Some(c) = input.menu_mut() {
        c.place_in(p, window);
        for k in 0..c.depth() {
            let Some(m) = c.menu_mut(k) else { continue };
            let mut l = m.look();
            if l.shadow || l.soft_shadow { l.shadow = false; l.soft_shadow = false; m.set_look(l); }
            menu(p, m.rect(), l.radius, pal.dark);
            m.draw_in(p, pal, window);
        }
    }
}

/// The look of a `TextArea`'s right-click menu: as `menu_look` but with the toolkit's shadow off, so
/// `draw_area_menu` casts it (the toolkit has no way to reach a TextArea menu's own look after
/// the menu opens, and its truncated strength comes out as 50% in light).
pub fn area_menu_look() -> mdshared_ui::menu::Look { let mut l = menu_look(); l.shadow = false; l.soft_shadow = false; l }

/// The open menu's body inside the toolkit's `edit_menu_bounds` (the menu inset by 18 px of shadow
/// reach and the 2 px pop margin on every side, plus `MENU_DROP` (6) of height above (menu opened
/// below its point, the usual case) or below (flipped above it) the menu). It is taken as opened
/// below unless that would run off `window`.
fn area_menu_rect(b: Rect, window: Rect) -> Rect {
    let (x, w, h) = (b.x + 20.0, (b.w - 40.0).max(0.0), (b.h - 46.0).max(0.0));
    let below = b.y + 26.0;
    let y = if below + h > window.bottom() - 4.0 { b.y + 20.0 } else { below };
    Rect::new(x, y, w, h)
}

/// A `TextArea`'s right-click menu with its shadow cast here (`TextArea::draw_menu` draws the menu
/// whose own shadow is off, see `area_menu_look`). The shadow follows the bounds the toolkit
/// reports for the menu as last placed, so the very first frame of a menu has none.
/// TOOLKIT ask: a menu accessor on `TextArea` (like `FieldInput::menu_mut`), then this is exact.
pub fn draw_area_menu(a: &mut mdshared_ui::textarea::TextArea, p: &mut Painter, pal: &mdshared_ui::theme::Palette, window: Rect) {
    match a.edit_menu_bounds() {
        Some(b) => menu(p, area_menu_rect(b, window), 8.0, pal.dark),
        // just opened, not placed yet: no bounds, so no shadow this frame; ask for one more frame
        None if a.menu_open() => AREA_MENU_UNPLACED.store(true, std::sync::atomic::Ordering::Relaxed),
        None => {}
    }
    a.draw_menu(p, pal, window);
}

static AREA_MENU_UNPLACED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// True once if a `draw_area_menu` this frame met a menu that was open but not yet placed (so it
/// cast no shadow); the shell then asks for another frame (`Shell::draw`).
pub fn take_area_menu_unplaced() -> bool { AREA_MENU_UNPLACED.swap(false, std::sync::atomic::Ordering::Relaxed) }

pub fn low(p: &mut Painter, r: Rect, radius: f32, dark: bool) { cast(p, r, radius, dark, LOW); }
pub fn mid(p: &mut Painter, r: Rect, radius: f32, dark: bool) { cast(p, r, radius, dark, MID); }
pub fn high(p: &mut Painter, r: Rect, radius: f32, dark: bool) { cast(p, r, radius, dark, HIGH); }
/// The inline composer card's shadow.
pub fn card(p: &mut Painter, r: Rect, radius: f32, dark: bool) { cast(p, r, radius, dark, CARD); }

/// A dialog card: the shadow here (twice on a dark page, as the toolkit's own), then the toolkit's
/// card and footer with no shadow of its own. Returns the footer rectangle.
pub fn dialog_card(p: &mut Painter, pal: &mdshared_ui::theme::Palette, r: Rect) -> Rect {
    cast(p, r, 10.0, pal.dark, DIALOG);
    if pal.dark { cast(p, r, 10.0, true, DIALOG); }
    mdshared_ui::overlay::draw_dialog_card_with(p, pal, r, 10.0, Some(0.0))
}

/// A tooltip with its shadow at the mid step; the toolkit's own `Bubble::draw` casts it at the old
/// strength. Same frame and text as the toolkit's tip.
pub fn tip(p: &mut Painter, b: &mdshared_ui::overlay::Bubble, pal: &mdshared_ui::theme::Palette) {
    mid(p, b.rect, 5.0, pal.dark);
    p.frame(b.rect, 5.0, pal.popup, pal.popup_line);
    p.text(mdshared_ui::gfx::Face::Ui, 12.0, b.rect.x + 9.0, b.rect.cy(), &b.text, pal.text, b.rect.w - 18.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_shadow_is_a_factor_of_the_old_one_and_the_scale_is_the_one_knob() {
        assert!((0.0..=1.0).contains(&SHADOW_SCALE));
        for k in [LOW, MID, HIGH, CARD, DIALOG, MENU] { assert!(k > 0.0 && k <= 1.0); }
        // the toolkit scales a menu's own shadow by its global knob: no second SHADOW_SCALE here
        assert_eq!(menu_look().shadow_strength, MENU);
        assert!(!menu_look().soft_shadow);
    }

    /// Total darkness a shadow adds around a card on `bg`, summed over a bitmap.
    fn darkness(dark: bool, bg: u8, k: f32, scale: f32) -> i64 {
        let (w, h) = (160u32, 120u32);
        let mut bmp = mdshared_text::Bitmap::new(w, h);
        bmp.clear([bg, bg, bg]);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        {
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            cast_at(&mut p, Rect::new(40.0, 30.0, 80.0, 50.0), 8.0, dark, k, scale);
        }
        // the card itself is not drawn: count only pixels outside it
        let mut sum = 0i64;
        for y in 0..h as usize { for x in 0..w as usize {
            if (40..120).contains(&x) && (33..83).contains(&y) { continue; }
            sum += bg as i64 - bmp.pixels[(y * w as usize + x) * 4 + 1] as i64;
        } }
        sum
    }

    #[test]
    fn the_scale_comes_out_as_that_share_of_the_old_darkness_on_light_and_dark_backgrounds() {
        for (dark, bgs) in [(false, [233u8, 250, 255]), (true, [32, 40, 46])] {
            for bg in bgs {
                for k in [LOW, CARD] {
                    let full = darkness(dark, bg, k, 1.0);
                    let now = darkness(dark, bg, k, SHADOW_SCALE);
                    assert!(full > 0, "dark {dark} bg {bg} k {k}: no shadow at all");
                    let ratio = now as f32 / full as f32;
                    assert!((ratio - SHADOW_SCALE).abs() <= 0.06, "dark {dark} bg {bg} k {k}: ratio {ratio} (full {full}, now {now})");
                }
            }
        }
    }

    #[test]
    fn the_inline_card_keeps_a_shadow_in_light() {
        assert!(darkness(false, 251, CARD, SHADOW_SCALE) > 0);
    }
}
