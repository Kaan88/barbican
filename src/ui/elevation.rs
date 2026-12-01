//! The drop shadows mdmail casts, in three steps (low, mid, high) so they are tuned in one place.
//! Each is `Painter::soft_shadow` (`Shade::POPUP`) at a strength `k`, times the toolkit's light-palette
//! factor on a light page; dark takes `k` as is (it was lowered by hand, and the soft shadow shows less there).
//! docs/mockups/tokens.css (`--shadow-popup`, `--shadow-dialog`, `--shadow-k`) follows these.
use mdshared_ui::gfx::{LIGHT_SHADOW, Painter, Rect, Shade};

/// A small thing set on the page: a status pill, a list under a field.
pub const LOW: f32 = 0.10;
/// A popover or card: the sign-in card, suggestion lists, panels.
pub const MID: f32 = 0.15;
/// A panel over a dimmed window (the pickers).
pub const HIGH: f32 = 0.20;
/// A dialog card (`overlay::draw_dialog_card_with`: the soft popup shadow, times the toolkit's
/// own light-palette factor).
pub const DIALOG: f32 = 0.15;
/// A menu (`menu::Look::shadow_strength`, with `soft_shadow` on; the toolkit applies the light factor).
pub const MENU: f32 = 0.15;

/// The look of a text field's or text area's right-click menu (`FieldInput::menu_look`,
/// `TextArea::menu_look`): the rounded soft menu at the `MENU` shadow, as `Shell.menu` is drawn.
pub fn menu_look() -> mdshared_ui::menu::Look { let mut l = mdshared_ui::menu::Look::ROUNDED; l.shadow_strength = MENU; l.soft_shadow = true; l }

/// The soft popup shadow at step `k`; it scales smoothly (`shadow_with` rounds each box to 8 bits,
/// so anything under about .4 drew nothing and every dark step looked the same).
fn cast(p: &mut Painter, r: Rect, radius: f32, dark: bool, k: f32) {
    p.soft_shadow(r, radius, &Shade::POPUP, k * if dark { 1.0 } else { LIGHT_SHADOW });
}

pub fn low(p: &mut Painter, r: Rect, radius: f32, dark: bool) { cast(p, r, radius, dark, LOW); }
pub fn mid(p: &mut Painter, r: Rect, radius: f32, dark: bool) { cast(p, r, radius, dark, MID); }
pub fn high(p: &mut Painter, r: Rect, radius: f32, dark: bool) { cast(p, r, radius, dark, HIGH); }

/// A tooltip drawn at the mid step (the mock's `--shadow-toast` is the popup step); the toolkit's
/// own `Bubble::draw` casts it at full strength. Same frame and text as the toolkit's tip.
pub fn tip(p: &mut Painter, b: &mdshared_ui::overlay::Bubble, pal: &mdshared_ui::theme::Palette) {
    mid(p, b.rect, 5.0, pal.dark);
    p.frame(b.rect, 5.0, pal.popup, pal.popup_line);
    p.text(mdshared_ui::gfx::Face::Ui, 12.0, b.rect.x + 9.0, b.rect.cy(), &b.text, pal.text, b.rect.w - 18.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_steps_rise_and_stay_well_under_the_toolkits_full_shadow() {
        assert!(LOW < MID && MID < HIGH && HIGH <= 0.3);
        assert!(DIALOG <= 0.3 && MENU <= 0.3);
    }
}
