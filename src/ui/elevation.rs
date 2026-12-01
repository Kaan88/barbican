//! The drop shadows mdmail casts, in one place. Each is the toolkit's plain stepped shadow
//! (`Painter::shadow_with`, what every popup had before) at that step's factor of the old strength,
//! times `SHADOW_SCALE`: the one knob for how strong every shadow is (1.0 is the old strength).
//! docs/mockups/tokens.css (`--shadow-scale`, `--shadow-popup`, `--shadow-dialog`) follows these.
use mdshared_ui::gfx::{Painter, Rect};

/// How strong every shadow is, relative to the old (plain, full strength) one. The owner asked for
/// about 70%. The toolkit's coming global shadow scale (K-shadow) should be set to this too.
pub const SHADOW_SCALE: f32 = 0.7;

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

/// A menu's `Look::shadow_strength`.
pub fn menu_strength() -> f32 { MENU * SHADOW_SCALE }

/// The look of a text field's or text area's right-click menu (`FieldInput::menu_look`,
/// `TextArea::menu_look`): the rounded menu at the menu shadow, as `Shell.menu` is drawn.
pub fn menu_look() -> mdshared_ui::menu::Look { let mut l = mdshared_ui::menu::Look::ROUNDED; l.shadow_strength = menu_strength(); l.soft_shadow = false; l }

/// The plain shadow at step `k` of the old strength, times `SHADOW_SCALE`.
fn cast(p: &mut Painter, r: Rect, radius: f32, dark: bool, k: f32) {
    p.shadow_with(r, radius, dark, k * SHADOW_SCALE);
}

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
        assert_eq!(menu_look().shadow_strength, MENU * SHADOW_SCALE);
        assert!(!menu_look().soft_shadow);
    }
}
