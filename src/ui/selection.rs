//! High-contrast selection colors for the text mdmail draws itself.

use std::cell::Cell;

use mdshared_ui::{
    gfx::{Face, Painter, Rect},
    platform,
    seltext::{self, SelectableText},
    theme::Palette,
    tokens::{self, HighlightPair},
};

thread_local! {
    static SYSTEM_PAIR: Cell<Option<HighlightPair>> = const { Cell::new(None) };
}

/// Scope the Windows selection pair to one draw, including every widget in that draw.
pub(super) struct Frame(Option<HighlightPair>);

impl Drop for Frame {
    fn drop(&mut self) { SYSTEM_PAIR.set(self.0); }
}

fn frame_with(hc: bool, read: impl FnOnce() -> Option<HighlightPair>) -> Frame {
    Frame(SYSTEM_PAIR.replace(if hc { read() } else { None }))
}

pub(super) fn frame(hc: bool) -> Frame {
    frame_with(hc, || platform::system_contrast_colors().map(|colors| HighlightPair {
        fill: colors.highlight, text: colors.highlight_text,
    }))
}

pub(super) fn palette(pal: &Palette, hc: bool) -> (Palette, bool) {
    if tokens::highlight_pair(pal, false).is_some() { return (*pal, true); }
    let Some(pair) = SYSTEM_PAIR.get() else { return (*pal, hc); };
    (Palette { accent: pair.fill, on_accent: pair.text, ..*pal }, true)
}

pub(super) fn highlight(pal: &Palette, hc: bool) -> Option<HighlightPair> {
    let (pal, hc) = palette(pal, hc);
    tokens::highlight_pair(&pal, hc)
}

/// Read-only selection uses SelText's wrap and stops for its hit testing. In high contrast,
/// repaint the selected portion of the same paragraph in the native Highlight pair.
pub(super) fn draw_reader_text(
    p: &mut Painter, pal: &Palette, area: Rect, face: Face, size: f32,
    model: &SelectableText, focused: bool, hc: bool,
) {
    let pair = if focused && model.has_selection() { highlight(pal, hc) } else { None };
    let Some(pair) = pair else { return seltext::draw(p, pal, area, face, size, model, focused); };

    let clip = p.clip(area);
    seltext::draw(p, pal, area, face, size, model, false);
    for rect in visible_selection(p, pal, area, face, size, model, clip) {
        p.fill(rect, pair.fill);
        let selected = p.clip(rect);
        p.paragraph_wrapped(face, size, area.x, area.y, area.w, model.text(), pair.text, model.wrap());
        p.restore(selected);
    }
    p.restore(clip);
}

fn visible_selection(
    p: &mut Painter, pal: &Palette, area: Rect, face: Face, size: f32,
    model: &SelectableText, clip: (i32, i32, i32, i32),
) -> Vec<Rect> {
    let (scale, text, selection) = (p.scale, model.text(), model.selection());
    let (ox, oy) = ((area.x * scale).round() / scale, (area.y * scale).round() / scale);
    let lines = seltext::lines(p, pal, area.w, face, size, model);
    let mut visible = Vec::new();
    let area_bounds = p.dev_rect(area);
    let (top, bottom) = (clip.1.max(area_bounds.1), clip.3.min(area_bounds.3));
    for line in lines {
        let y = oy + line.y;
        let (_, y0, _, y1) = p.dev_rect(Rect::new(ox, y, area.w, line.height));
        if y1 <= top { continue; }
        if y0 >= bottom { break; }
        let start = selection.start.max(line.range.start);
        let end = selection.end.min(line.range.end);
        if start >= end { continue; }
        let x_at = |at| {
            let stop = text[line.range.start..at].chars().count();
            line.stops.get(stop).or_else(|| line.stops.last()).copied().unwrap_or(0.0)
        };
        let (a, b) = (x_at(start), x_at(end));
        let width = (b - a).abs();
        let width = if width == 0.0 && text[start..end].chars().all(|c| matches!(c, '\r' | '\n' | '\u{2028}' | '\u{2029}')) {
            p.measure(face, size, " ")
        } else { width };
        let rect = Rect::new(ox + a.min(b), y, width, line.height);
        let (x0, _, x1, _) = p.dev_rect(rect);
        if x1 > x0 && x1 > clip.0.max(area_bounds.0) && x0 < clip.2.min(area_bounds.2) { visible.push(rect); }
    }
    visible
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdshared_ui::{gfx::Gfx, tokens::{HIGH_CONTRAST_DARK, HIGH_CONTRAST_LIGHT}};

    #[test]
    fn reads_the_native_pair_once_per_contrast_frame_and_never_for_a_normal_frame() {
        let reads = Cell::new(0);
        let pair = HighlightPair { fill: [2, 4, 6], text: [240, 244, 248] };
        let read = || { reads.set(reads.get() + 1); Some(pair) };
        let pal = mdshared_ui::theme::LIGHT;
        {
            let _contrast = frame_with(true, read);
            for _ in 0..8 { assert_eq!(highlight(&pal, false), Some(pair)); }
            assert_eq!(reads.get(), 1);
            {
                let _normal = frame_with(false, read);
                assert_eq!(highlight(&pal, false), None);
            }
            assert_eq!(highlight(&pal, false), Some(pair));
        }
        assert_eq!(highlight(&pal, false), None);
        assert_eq!(reads.get(), 1);
    }

    #[test]
    fn clipped_reader_repaints_only_visible_selected_lines() {
        let pal = HIGH_CONTRAST_DARK;
        let mut model = SelectableText::new();
        model.set_text(&"Select this paragraph.\n".repeat(120));
        model.select_all();
        let mut bitmap = mdshared_text::Bitmap::new(240, 136);
        let mut gfx = Gfx::new();
        let mut p = Painter::new(&mut bitmap, &mut gfx, 1.0);
        let area = Rect::new(8.0, -117.0, 200.0, 4000.0);
        p.offset(3.0, 7.0);
        let lines = seltext::lines(&mut p, &pal, area.w, Face::Ui, 15.0, &model);
        let line = &lines[8];
        let viewport = Rect::new(area.x, area.y + line.y + 1.0, area.w, line.height - 2.0);
        let clip = p.dev_rect(viewport);
        p.clip(viewport);
        let selected = visible_selection(&mut p, &pal, area, Face::Ui, 15.0, &model, clip);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].y, area.y + line.y);
    }

    #[test]
    fn plain_reader_uses_opaque_highlight_on_every_selected_line() {
        for pal in [HIGH_CONTRAST_LIGHT, HIGH_CONTRAST_DARK] {
            let mut model = SelectableText::new();
            model.set_text("Read this message\n\nA second paragraph");
            model.select_all();
            let mut bitmap = mdshared_text::Bitmap::new(260, 128);
            let mut gfx = Gfx::new();
            let mut p = Painter::new(&mut bitmap, &mut gfx, 1.0);
            let area = Rect::new(8.0, 8.0, 240.0, 112.0);
            p.fill(area, pal.page);
            let lines = seltext::lines(&mut p, &pal, area.w, Face::Ui, 15.0, &model);
            draw_reader_text(&mut p, &pal, area, Face::Ui, 15.0, &model, true, true);
            let bgra = [pal.accent[2], pal.accent[1], pal.accent[0], 255];
            assert_eq!(lines.len(), 3);
            for line in lines {
                let y = (area.y + line.y + 1.0) as usize;
                let offset = (y * 260 + 9) * 4;
                assert_eq!(p.bmp.pixels[offset..offset + 4], bgra);
            }
            let ink = [pal.on_accent[2], pal.on_accent[1], pal.on_accent[0], 255];
            assert!(p.bmp.pixels.chunks_exact(4).any(|pixel| pixel == ink));
        }
    }
}
