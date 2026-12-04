//! High-contrast selection colors for the text mdmail draws itself.

use mdshared_ui::{
    gfx::{Face, Painter, Rect},
    platform,
    seltext::{self, SelectableText},
    theme::Palette,
    tokens::{self, HighlightPair},
};

/// Keep the app's chrome palette and read the native selection pair from Windows.
pub(super) fn palette(pal: &Palette, hc: bool) -> (Palette, bool) {
    if tokens::highlight_pair(pal, false).is_some() { return (*pal, true); }
    let Some(system) = platform::system_contrast_colors() else { return (*pal, hc); };
    (Palette { accent: system.highlight, on_accent: system.highlight_text, ..*pal }, true)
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
    let (scale, text, selection) = (p.scale, model.text(), model.selection());
    let (ox, oy) = ((area.x * scale).round() / scale, (area.y * scale).round() / scale);
    let lines = seltext::lines(p, pal, area.w, face, size, model);
    for line in lines {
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
        let rect = Rect::new(ox + a.min(b), oy + line.y, width, line.height);
        p.fill(rect, pair.fill);
        let selected = p.clip(rect);
        p.paragraph_wrapped(face, size, area.x, area.y, area.w, text, pair.text, model.wrap());
        p.restore(selected);
    }
    p.restore(clip);
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdshared_ui::{gfx::Gfx, tokens::{HIGH_CONTRAST_DARK, HIGH_CONTRAST_LIGHT}};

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
