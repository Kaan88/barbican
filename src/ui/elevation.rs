//! The drop shadows mdmail casts, in three steps (low, mid, high) so they are tuned in one place.
//! Each is `Painter::shadow_with` at a strength `k` (1 is the toolkit's full shadow); a dark
//! palette scales it by `DARK` because there the border and the surface tint carry the lift.
//! docs/mockups/tokens.css (`--shadow-popup`, `--shadow-dialog`, `--shadow-k`) follows these.
use mdshared_ui::gfx::{Painter, Rect};

/// A small thing set on the page: a status pill, a list under a field, the inline composer card.
pub const LOW: f32 = 0.25;
/// A popover or card: the sign-in card, suggestion lists, panels.
pub const MID: f32 = 0.45;
/// A panel over a dimmed window (the pickers).
pub const HIGH: f32 = 0.55;
/// A dialog card (`overlay::draw_dialog_card_with`: the soft popup shadow, times the toolkit's
/// own light-palette factor).
pub const DIALOG: f32 = 0.25;
/// A menu (`menu::Look::shadow_strength`). Menus and dialogs are exempt from `DARK`: they are
/// built (the text-field menus) before the palette is known, so one value serves both.
pub const MENU: f32 = 0.5;
/// What a dark palette scales a step by.
pub const DARK: f32 = 0.8;

/// The look of a text field's or text area's right-click menu (`FieldInput::menu_look`,
/// `TextArea::menu_look`): the rounded menu at the `MENU` shadow, as `Shell.menu` is drawn.
pub fn menu_look() -> mdshared_ui::menu::Look { let mut l = mdshared_ui::menu::Look::ROUNDED; l.shadow_strength = MENU; l }

fn k(step: f32, dark: bool) -> f32 { if dark { step * DARK } else { step } }

pub fn low(p: &mut Painter, r: Rect, radius: f32, dark: bool) { p.shadow_with(r, radius, dark, k(LOW, dark)); }
pub fn mid(p: &mut Painter, r: Rect, radius: f32, dark: bool) { p.shadow_with(r, radius, dark, k(MID, dark)); }
pub fn high(p: &mut Painter, r: Rect, radius: f32, dark: bool) { p.shadow_with(r, radius, dark, k(HIGH, dark)); }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_steps_rise_and_stay_well_under_the_toolkits_full_shadow() {
        assert!(LOW < MID && MID < HIGH && HIGH <= 0.6);
        assert!(DARK <= 1.0 && DIALOG <= 0.6 && MENU <= 0.6);
    }
}
