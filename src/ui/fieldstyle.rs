//! The look of a text box with the keyboard on it, as Bulwark's inputs have it: one 1px edge that
//! turns the accent, and a soft, low-alpha halo just outside it. Never two hard rings.
//!
//! The toolkit's framed field marks the focus with an accent edge and a 2px accent bar along the
//! bottom. Here the field is drawn with its accent swapped for its own fill, which hides both, and
//! the edge is drawn over it in the accent. A field with an error keeps the toolkit's look (its
//! error ink says more than the focus).

use mdshared_ui::anim::{Animator, AsId};
use mdshared_ui::controls::field::{self, FramedField, Look};
use mdshared_ui::gfx::{mix, Painter, Rect, Rgb};
use mdshared_ui::theme::Palette;

/// How far the halo reaches outside the edge, logical px.
pub const HALO: f32 = 3.0;

/// The halo's strength over the window.
fn halo_alpha(pal: &Palette) -> f32 { if pal.dark { 0.30 } else { 0.22 } }

/// The soft halo around `r` (drawn before the box, which covers its inside).
pub fn halo(p: &mut Painter, pal: &Palette, r: Rect, radius: f32) {
    p.rbox_a(r.inset(-HALO), radius + HALO, pal.accent, halo_alpha(pal));
}

/// The resting edge of a box: the toolkit field's own (the line mixed toward the text, kept at
/// 3:1 against the field; the line itself under high contrast).
pub fn rest_edge(pal: &Palette, high_contrast: bool) -> Rgb {
    if high_contrast { pal.line } else { mdshared_ui::tokens::legible(mix(pal.line, pal.text, 0.3), pal.field, 3.0) }
}

/// A palette under which the toolkit's field draws no edge and no focus bar of its own (with
/// `Look::high_contrast` set, its edge is the line): for a field drawn inside a box of ours.
pub fn borderless(pal: &Palette) -> Palette {
    let mut q = *pal;
    q.accent = pal.field;
    q.line = pal.field;
    q
}

/// A framed field: the toolkit's field with one edge, the accent and a halo while focused.
pub fn draw(p: &mut Painter, pal: &Palette, r: Rect, ff: &mut FramedField, look: Look, caret_on: bool) {
    let focused = look.focused && !look.disabled;
    if focused { halo(p, pal, r, field::RADIUS); }
    if ff.error().is_some() || !focused {
        field::draw(p, pal, r, ff, look, caret_on);
        return;
    }
    let mut quiet = *pal;
    quiet.accent = pal.field;
    field::draw(p, &quiet, r, ff, look, caret_on);
    p.outline(r, field::RADIUS, pal.accent);
}

/// [`draw`] with the caret's blink, as [`field::draw_blinking`].
#[allow(clippy::too_many_arguments)]
pub fn draw_blinking(p: &mut Painter, pal: &Palette, anim: &mut Animator, id: impl AsId, blink: Option<std::time::Duration>, r: Rect, ff: &mut FramedField, look: Look) {
    let caret_on = ff.field_mut().blink_caret(anim, id, blink, look.focused && !look.disabled);
    draw(p, pal, r, ff, look, caret_on);
}
