//! The look of a text box with the keyboard on it, as Bulwark's inputs have it: one 1px edge that
//! turns the accent, and a soft, low-alpha halo just outside it. Never two hard rings.
//!
//! The toolkit's framed field marks the focus with an accent edge and a 2px accent bar along the
//! bottom. Here the field is drawn with its accent swapped for its own fill, which hides both, and
//! the edge is drawn over it in the accent. A field with an error keeps the toolkit's look (its
//! error ink says more than the focus).

use mdshared_ui::controls::field::{self, FramedField, Look};
use mdshared_ui::gfx::{mix, Painter, Rect, Rgb};
use mdshared_ui::theme::Palette;
use mdshared_ui::textfield::FieldColors;

/// How far the halo reaches outside the edge, logical px.
pub const HALO: f32 = 3.0;

/// The halo's strength over the window.
fn halo_alpha(pal: &Palette) -> f32 { if pal.dark { 0.30 } else { 0.22 } }

/// The soft halo around `r` (drawn before the box, which covers its inside).
pub fn halo(p: &mut Painter, pal: &Palette, r: Rect, radius: f32) {
    p.rbox_a(r.inset(-HALO), radius + HALO, pal.accent, halo_alpha(pal));
}

/// Whether the focus gets the strong mark: it came from the keyboard, or high contrast is on.
/// The pointer's focus keeps the calm one.
pub fn strong(ring: bool, high_contrast: bool) -> bool { ring || high_contrast }

/// What goes before a focused box: the halo for the calm mark, nothing for the strong one.
pub fn before(p: &mut Painter, pal: &Palette, r: Rect, radius: f32, strong: bool) {
    if !strong { halo(p, pal, r, radius); }
}

/// The focused box's edge, over it: one solid accent line, 1px for the calm mark, 2px (inside
/// `r`) for the strong one.
pub fn edge(p: &mut Painter, pal: &Palette, r: Rect, radius: f32, strong: bool) {
    p.outline(r, radius, pal.accent);
    if strong { p.outline(r.inset(1.0), (radius - 1.0).max(0.0), pal.accent); }
}

/// The resting edge of a box: the toolkit field's own (the line mixed toward the text, kept at
/// 3:1 against the field; the line itself under high contrast).
pub fn rest_edge(pal: &Palette, high_contrast: bool) -> Rgb {
    if high_contrast { pal.line } else { mdshared_ui::tokens::legible(mix(pal.line, pal.text, 0.3), pal.field, 3.0) }
}

/// The toolkit frame, with the system Highlight pair inside a selected text field.
pub fn draw_framed(p: &mut Painter, pal: &Palette, r: Rect, ff: &mut FramedField, look: Look, caret_on: bool) {
    draw_on(p, pal, pal, r, ff, look, caret_on);
}

pub(super) fn draw_on(p: &mut Painter, chrome: &Palette, pal: &Palette, r: Rect, ff: &mut FramedField, look: Look, caret_on: bool) {
    field::draw(p, chrome, r, ff, look, caret_on);
    if !look.focused || look.disabled || !selection_shown(ff) { return; }
    let Some(pair) = super::selection::highlight(pal, look.high_contrast) else { return };
    let area = ff.text_rect(r);
    let face = ff.face();
    // Clear the field’s text band so the old selection and glyphs are not drawn twice.
    let h = (field::TEXT * 1.25).min(area.h);
    let clip = p.clip(Rect::new(area.x, area.cy() - h / 2.0, area.w, h));
    p.fill(area, chrome.field);
    let colors = FieldColors { text: chrome.text, placeholder: chrome.muted, selection: chrome.selection, caret: chrome.text };
    ff.field_mut().draw_highlighted(p, area, face, field::TEXT, &colors, Some(pair), "", true, caret_on);
    p.restore(clip);
}

/// A field drawn inside a box of ours: the toolkit's field with no focus bar (its accent is its
/// fill) and its edge painted over in the fill.
pub fn draw_bare(p: &mut Painter, pal: &Palette, r: Rect, ff: &mut FramedField, look: Look, caret_on: bool) {
    let mut quiet = *pal;
    quiet.accent = pal.field;
    draw_on(p, &quiet, pal, r, ff, look, caret_on);
    if ff.error().is_none() {
        // the edge's antialiased corners would stay as grey marks: the outer ring and the
        // corner squares go to the fill too (the box around it is that fill)
        p.outline(r, 0.0, pal.field);
        let c = field::RADIUS + 1.0;
        for (x, y) in [(r.x, r.y), (r.right() - c, r.y), (r.x, r.bottom() - c), (r.right() - c, r.bottom() - c)] {
            p.fill(Rect::new(x, y, c, c), pal.field);
        }
    }
}

/// A framed field: the toolkit's field with one edge, and while focused the accent with the
/// halo (pointer) or a solid 2px edge (`ring`: the keyboard, or high contrast).
pub fn draw(p: &mut Painter, pal: &Palette, r: Rect, ff: &mut FramedField, look: Look, ring: bool, caret_on: bool) {
    let focused = look.focused && !look.disabled;
    if !focused || ff.error().is_some() {
        draw_framed(p, pal, r, ff, look, caret_on);
        return;
    }
    let strong = strong(ring, look.high_contrast);
    before(p, pal, r, field::RADIUS, strong);
    let mut quiet = *pal;
    quiet.accent = pal.field;
    draw_on(p, &quiet, pal, r, ff, look, caret_on);
    edge(p, pal, r, field::RADIUS, strong);
}

/// [`draw`] with the window's caret blink (`ui::caret`): no caret over a selection, as the
/// toolkit's `blink_caret` has it.
pub fn draw_blinking(p: &mut Painter, pal: &Palette, r: Rect, ff: &mut FramedField, look: Look, ring: bool) {
    let caret_on = !selection_shown(ff) && super::caret::on(look.focused && !look.disabled, r);
    draw(p, pal, r, ff, look, ring, caret_on);
}

/// Whether a focused field shows a selection, which hides its caret (on Windows too).
pub fn selection_shown(ff: &FramedField) -> bool {
    let f = ff.field();
    f.has_selection() && f.preedit().is_none()
}
