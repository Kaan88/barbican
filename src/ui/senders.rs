//! Sender pictures and the External chip shared by mail rows and the reader.
use super::{icons, list::draw_tile, metrics::Colours};
use crate::{avatars, trust};
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::infobar::{self, Severity};

pub struct Look {
    pub access: std::sync::Arc<avatars::Access>,
    pub client: Option<std::sync::Arc<crate::jmap::Client>>,
    pub scope: String,
    pub pictures: bool,
    pub junk_folder: bool,
    pub contacts_loading: bool,
    pub own_domains: Vec<String>,
    pub label: bool,
    pub high_contrast: bool,
}

impl Look {
    pub fn picture(&self, sender: &avatars::Sender) -> Option<avatars::Pic> {
        if !self.pictures { return None; }
        let in_junk;
        let sender = if self.junk_folder && !sender.junk {
            in_junk = avatars::Sender { junk: true, ..sender.clone() };
            &in_junk
        } else { sender };
        avatars::get(sender, &self.access, self.contacts_loading, self.client.as_ref(), &self.scope)
    }

    pub fn external(&self, from: &[String]) -> bool {
        trust::external_senders(from, &self.own_domains, self.label)
    }
}

pub fn avatar(p: &mut Painter, cols: &Colours, r: Rect, name: &str, initials: &str, pic: Option<&avatars::Pic>) {
    let Some(pic) = pic else { return draw_tile(p, cols, r, name, initials) };
    let radius = (r.w * 0.23).round();
    if pic.logo {
        p.rbox(r, radius, [255; 3]);
        let inner = r.inset((r.w * 0.14).round());
        let (w, h) = (pic.image.width() as f32, pic.image.height() as f32);
        let scale = (inner.w / w).min(inner.h / h);
        let dst = Rect::new(inner.cx() - w * scale / 2.0, inner.cy() - h * scale / 2.0, w * scale, h * scale);
        p.image(pic.image.as_raw(), pic.image.width(), pic.image.height(), dst, 0.0, 1.0);
    } else {
        p.rbox(r, radius, cols.tile(name));
        p.image(pic.image.as_raw(), pic.image.width(), pic.image.height(), r, radius, 1.0);
    }
}

const CHIP_LABEL: &str = "External";
const CHIP_FONT: f32 = 11.5;

pub fn chip_width(p: &mut Painter) -> f32 {
    (16.0 + 12.0 + 5.0 + p.measure(Face::Ui, CHIP_FONT, CHIP_LABEL)).ceil()
}

pub fn chip(p: &mut Painter, cols: &Colours, x: f32, cy: f32, width: f32, hc: bool) {
    let r = Rect::new(x, cy - 10.0, width, 20.0);
    let tone = infobar::severity_colors_in(Severity::Warning, &cols.pal, hc);
    p.frame(r, 10.0, tone.fill, tone.line);
    p.icon(icons::GLOBE, 12.0, x + 14.0, cy, tone.ink);
    p.text(Face::Ui, CHIP_FONT, x + 25.0, cy, CHIP_LABEL, tone.ink, width - 32.0);
}

pub fn clean_width(p: &mut Painter, text: &str) -> f32 {
    (16.0 + p.measure(Face::Ui, CHIP_FONT, text)).ceil()
}

pub fn clean_badge(p: &mut Painter, cols: &Colours, x: f32, cy: f32, width: f32, label: &str, hc: bool) {
    let r = Rect::new(x, cy - 9.0, width, 18.0);
    let tone = infobar::severity_colors_in(Severity::Success, &cols.pal, hc);
    p.frame(r, 9.0, tone.fill, tone.line);
    p.text_center(Face::Ui, CHIP_FONT, r, label, tone.ink);
}

/// Reserve the chip's room before drawing a long sender name. The sender column and
/// the mark/time columns keep their original positions.
pub fn row_sender(p: &mut Painter, cols: &Colours, line: Rect, face: Face, size: f32, name: &str,
    ink: mdshared_ui::gfx::Rgb, external: bool, hc: bool) -> f32 {
    let chip_w = if external { chip_width(p) } else { 0.0 };
    let reserve = if chip_w > 0.0 && line.w >= chip_w + 16.0 { chip_w + 6.0 } else { 0.0 };
    let w = (line.w - reserve).max(0.0);
    let drawn = p.text(face, size, line.x, line.cy(), name, ink, w).min(w);
    if reserve > 0.0 { chip(p, cols, line.x + drawn + 6.0, line.cy(), chip_w, hc); }
    drawn + reserve
}
