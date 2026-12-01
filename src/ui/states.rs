//! The panes' empty, loading and error states, as the mockups draw them (`shell-empty`,
//! `shell-loading`, `shell-error`; kit `.empty`, `.skel`, `.noticebar`, `.exp-box`). Plain drawing:
//! the window decides when (an empty list or reader, a list or message still loading; the error
//! pane is shown only by the automation command `state error`).

use super::metrics::Metrics;
use mdshared_ui::controls::button;
use mdshared_ui::gfx::{Face, Painter, Rect, Rgb};
use mdshared_ui::theme::Palette;

/// A state the automation command `state` forces for the shots (never set by the app itself).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Forced { #[default] Off, Empty, Loading, Error }

impl Forced {
    pub fn parse(s: &str) -> Option<Forced> {
        Some(match s { "off" => Forced::Off, "empty" => Forced::Empty, "loading" => Forced::Loading, "error" => Forced::Error, _ => return None })
    }
}

/// `a` over `b`, `t` of `a` (the mock's `color-mix`).
pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let f = |x: u8, y: u8| (f32::from(x) * t + f32::from(y) * (1.0 - t)).round() as u8;
    [f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2])]
}

/// The glyphs the states use (the mockups' `ic-check-circle`, `ic-error`, `ic-wifi-off`).
pub const CHECK_CIRCLE: &str = "M2 8a6 6 0 1 0 12 0a6 6 0 1 0-12 0zM5.3 8.2l1.8 1.8 3.6-3.6";
pub const ERROR: &str = "M2 8a6 6 0 1 0 12 0a6 6 0 1 0-12 0zM8 4.6v4M7.825 11.1a.175 .175 0 1 0 .35 0a.175 .175 0 1 0-.35 0z";
pub const WIFI_OFF: &str = "M2 2l12 12M1.5 6a9.5 9.5 0 0 1 3.4-2M7.3 3.5A9.5 9.5 0 0 1 14.5 6M3.8 8.5a6 6 0 0 1 2.6-1.4M10.2 7.3A6 6 0 0 1 12.2 8.5M6 11a3 3 0 0 1 4 0M7.825 13.2a.175 .175 0 1 0 .35 0a.175 .175 0 1 0-.35 0z";
/// The spinner's arc (kit `.spinner`: the top and right borders, turned 20 degrees back).
const SPINNER: &str = "M2.56 5.46A6 6 0 0 1 13.44 10.54";
const DOWN: &str = "M3.5 5.8L8 10.3l4.5-4.5";

/// Words of `text` broken into lines no wider than `w`.
fn wrap(p: &mut Painter, size: f32, w: f32, text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let next = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if !cur.is_empty() && p.measure(Face::Ui, size, &next) > w { lines.push(std::mem::take(&mut cur)); cur = word.to_string(); } else { cur = next; }
    }
    if !cur.is_empty() { lines.push(cur); }
    lines
}

/// What follows an empty state's line.
pub enum Extra<'a> {
    None,
    /// A standard small button (28 high) with its icon.
    Button { icon: &'a str, label: &'a str },
    /// "j k to move, Enter to open".
    Keys,
}

/// The block a `.empty` draws, centred in `area`: the 64 px tile with its glyph, the 18 px
/// heading, the line (at most 320 wide) and the extra. Returns the button's rectangle.
#[allow(clippy::too_many_arguments)]
pub fn empty(p: &mut Painter, pal: &Palette, m: &Metrics, area: Rect, glyph: &str, tint: Option<Rgb>, heading: &str, text: &str, extra: Extra) -> Option<Rect> {
    let lines = wrap(p, m.text, 320.0, text);
    let text_h = lines.len() as f32 * 18.0;
    let extra_h = match extra { Extra::None => 0.0, Extra::Button { .. } => 10.0 + 28.0, Extra::Keys => 10.0 + 20.0 };
    let total = 64.0 + 16.0 + 25.0 + if lines.is_empty() { 0.0 } else { 10.0 + text_h } + extra_h;
    let mut y = (area.cy() - total / 2.0).round();
    let tile = Rect::new((area.cx() - 32.0).round(), y, 64.0, 64.0);
    p.frame(tile, 16.0, pal.pane, pal.line);
    p.icon(glyph, 28.0, tile.cx(), tile.cy(), tint.unwrap_or(pal.muted));
    y += 64.0 + 16.0;
    p.text_center(Face::Semibold, 18.0, Rect::new(area.x, y, area.w, 25.0), heading, pal.text);
    y += 25.0;
    if !lines.is_empty() {
        y += 10.0;
        for (i, l) in lines.iter().enumerate() {
            p.text_center(Face::Ui, m.text, Rect::new(area.x, y + i as f32 * 18.0, area.w, 18.0), l, pal.muted);
        }
        y += text_h;
    }
    match extra {
        Extra::None => None,
        Extra::Button { icon, label } => {
            y += 10.0;
            let w = button::width_with_icon(p, label, button::Kind::Secondary);
            let r = Rect::new((area.cx() - w / 2.0).round(), y, w, 28.0);
            button::draw_with_icon(p, pal, r, Some(icon), label, button::Kind::Secondary, button::Look::default());
            Some(r)
        }
        Extra::Keys => {
            y += 10.0;
            keys(p, pal, m, area.cx(), y);
            None
        }
    }
}

/// A keycap (kit `.kbd`: 20 high, 4 px corners, a 2 px foot), its left at `x`; the width it took.
fn keycap(p: &mut Painter, pal: &Palette, m: &Metrics, x: f32, y: f32, label: &str) -> f32 {
    let w = (p.measure(Face::Ui, m.text_small, label) + 16.0).max(24.0).round();
    let r = Rect::new(x, y, w, 20.0);
    let (fill, edge, under) = (mix(pal.text, pal.popup, 0.07), mix(pal.text, pal.popup_line, 0.08), mix(pal.text, pal.popup_line, 0.12));
    p.rbox(r, 4.0, under);
    p.frame(Rect::new(r.x, r.y, r.w, r.h - 1.0), 4.0, fill, edge);
    p.text_center(Face::Ui, m.text_small, Rect::new(r.x, r.y, r.w, r.h - 1.0), label, pal.text);
    w
}

/// "j k to move, Enter to open", centred on `cx`, the caps 20 high from `y`.
fn keys(p: &mut Painter, pal: &Palette, m: &Metrics, cx: f32, y: f32) {
    let space = 3.5;
    let parts: [(&str, bool); 5] = [("j", true), ("k", true), ("to move,", false), ("Enter", true), ("to open", false)];
    let width = |p: &mut Painter, (s, cap): (&str, bool)| if cap { (p.measure(Face::Ui, m.text_small, s) + 16.0).max(24.0).round() } else { p.measure(Face::Ui, m.text_small, s) };
    let total: f32 = parts.iter().map(|&q| width(p, q)).sum::<f32>() + space * 4.0;
    let mut x = (cx - total / 2.0).round();
    for (s, cap) in parts {
        if cap { x += keycap(p, pal, m, x, y, s) + space; } else { x += p.text(Face::Ui, m.text_small, x, y + 10.0, s, pal.muted, 300.0) + space; }
    }
}

/// The skeleton's fill (`--skeleton`).
fn skel(pal: &Palette) -> Rgb { mix(pal.text, pal.page, 0.07) }

fn bar(p: &mut Painter, pal: &Palette, x: f32, y: f32, w: f32, h: f32, alpha: f32) {
    if w < 1.0 { return; }
    let c = if alpha < 1.0 { mix(skel(pal), pal.page, alpha) } else { skel(pal) };
    p.rbox(Rect::new(x, y, w, h), 4.0_f32.min(h / 2.0), c);
}

/// The list's skeleton rows (kit `.mrow` with `.skel`: a 32 circle and three bars), under a 2 px
/// progress line.
pub fn list_skeleton(p: &mut Painter, pal: &Palette, body: Rect) {
    p.fill(Rect::new(body.x, body.y, body.w, 2.0), mix(pal.text, pal.line, 0.18));
    p.fill(Rect::new(body.x + body.w * 0.2, body.y, body.w * 0.3, 2.0), pal.accent);
    let clip = p.clip(body);
    let mut y = body.y + 2.0;
    while y < body.bottom() {
        let (bx, bw) = (body.x + 6.0 + 14.0 + 32.0 + 12.0, body.w - 6.0 - 14.0 - 32.0 - 12.0 - 12.0 - 6.0);
        p.rbox(Rect::new(body.x + 20.0, y + 11.0, 32.0, 32.0), 16.0, skel(pal));
        bar(p, pal, bx, y + 12.0, bw * 0.4, 10.0, 1.0);
        bar(p, pal, bx + bw - 36.0, y + 12.0, 36.0, 10.0, 1.0);
        bar(p, pal, bx, y + 29.0, bw * 0.75, 10.0, 1.0);
        bar(p, pal, bx, y + 46.0, bw * 0.9, 10.0, 0.7);
        y += 67.0;
    }
    p.restore(clip);
}

/// The reader's body skeleton (bars and the spinner line), from `y` down, `x` to `x + w`.
pub fn body_skeleton(p: &mut Painter, pal: &Palette, m: &Metrics, x: f32, mut y: f32, w: f32) {
    for f in [0.95, 0.88, 0.92, 0.6, 0.0, 0.9, 0.84, 0.7] {
        bar(p, pal, x, y, w * f, 10.0, 1.0);
        y += 24.0;
    }
    // the 14 gap under the last bar and 20 more
    spinner_line(p, pal, m, x, y + 20.0, "Loading the message\u{2026}");
}

/// A spinner and its line, the 16 px row's left at `x`.
pub fn spinner_line(p: &mut Painter, pal: &Palette, m: &Metrics, x: f32, y: f32, label: &str) {
    p.icon(SPINNER, 16.0, x + 8.0, y + 8.0, pal.accent);
    p.text(Face::Ui, m.text_small, x + 24.0, y + 8.0, label, pal.muted, 300.0);
}

/// The reader's whole skeleton (kit: 24 / 28 padding, 14 apart): the subject bar, the sender's
/// circle and two bars, the paragraphs and the spinner line.
pub fn reader_skeleton(p: &mut Painter, pal: &Palette, m: &Metrics, area: Rect) {
    let (x, w) = (area.x + 28.0, area.w - 56.0);
    let mut y = area.y + 24.0;
    bar(p, pal, x, y, w * 0.6, 22.0, 1.0);
    y += 22.0 + 14.0;
    p.rbox(Rect::new(x, y, 40.0, 40.0), 20.0, skel(pal));
    let tw = w - 40.0 - 12.0;
    bar(p, pal, x + 52.0, y + 6.0, tw * 0.3, 10.0, 1.0);
    bar(p, pal, x + 52.0, y + 24.0, tw * 0.45, 10.0, 1.0);
    y += 40.0 + 14.0;
    for f in [0.95, 0.88, 0.92, 0.6, 0.0, 0.9, 0.84, 0.7] {
        bar(p, pal, x, y, w * f, 10.0, 1.0);
        y += 24.0;
    }
    // (the last bar's 14 gap is in the 24 pitch: 10 + 14) the line is 20 further down
    spinner_line(p, pal, m, x, y + 20.0, "Loading the message\u{2026}");
}

/// The "Not connected" bar across the top of the content (kit `.noticebar`, the warning colours),
/// 40 high; returns the "Retry now" button.
pub fn offline_bar(p: &mut Painter, pal: &Palette, m: &Metrics, bar: Rect) -> Rect {
    // (the mock's --warning-fill, a shade off the palette's `warn_bg`)
    let fill = if pal.dark { [0x33, 0x2a, 0x1c] } else { [0xff, 0xf7, 0xe6] };
    let line = mix(pal.warn, fill, 0.45);
    p.fill(bar, fill);
    p.fill(Rect::new(bar.x, bar.bottom() - 1.0, bar.w, 1.0), line);
    p.icon(WIFI_OFF, 16.0, bar.x + 24.0, bar.cy(), pal.warn);
    p.text(Face::Ui, m.text, bar.x + 42.0, bar.cy(), "Not connected. Barbican needs the server to show your mail.", pal.warn, bar.w - 200.0);
    let w = button::width(p, "Retry now", button::Kind::Secondary);
    let r = Rect::new(bar.right() - 8.0 - w, bar.y + 6.0, w, 28.0);
    button::draw(p, pal, r, "Retry now", button::Kind::Secondary, button::Look::default());
    r
}

/// The error pane (kit: `.empty` with the error tint, "Try again" and a Details box), centred in
/// `area`. Returns the "Try again" button; the window wires it (and "Retry now") to the reload.
pub fn error_pane(p: &mut Painter, pal: &Palette, m: &Metrics, area: Rect, host: &str) -> Rect {
    let ink = if pal.dark { mdshared_ui::infobar::DARK_ERROR_INK } else { pal.danger };
    let text = "Unable to reach the server. Check your internet connection and try again. Barbican tries again in 30 seconds.";
    let lines = wrap(p, m.text, 320.0, text);
    let details = ["GET https://{host}/.well-known/jmap", "connect timed out after 15 s (attempt 4)", "last success: today 08:41"];
    let box_h = 40.0 + 8.0 + 3.0 * 16.8 + 8.0;
    let total = 64.0 + 16.0 + 25.0 + 10.0 + lines.len() as f32 * 18.0 + 10.0 + 28.0 + 20.0 + box_h;
    let mut y = (area.cy() - total / 2.0).round() - 1.0;
    let tile = Rect::new((area.cx() - 32.0).round(), y, 64.0, 64.0);
    p.frame(tile, 16.0, pal.pane, pal.line);
    p.icon(ERROR, 28.0, tile.cx(), tile.cy(), ink);
    y += 64.0 + 16.0;
    p.text_center(Face::Semibold, 18.0, Rect::new(area.x, y, area.w, 25.0), &format!("Can\u{2019}t reach {host}"), pal.text);
    y += 25.0 + 10.0;
    for (i, l) in lines.iter().enumerate() {
        p.text_center(Face::Ui, m.text, Rect::new(area.x, y + i as f32 * 18.0, area.w, 18.0), l, pal.muted);
    }
    y += lines.len() as f32 * 18.0 + 10.0;
    let w = button::width_with_icon(p, "Try again", button::Kind::Primary);
    let r = Rect::new((area.cx() - w / 2.0).round(), y, w, 28.0);
    button::draw_with_icon(p, pal, r, Some(mdshared_ui::glyph::RELOAD), "Try again", button::Kind::Primary, button::Look::default());
    y += 28.0 + 20.0;
    let bx = Rect::new((area.cx() - 220.0).round(), y, 440.0, box_h);
    p.frame(bx, 6.0, if pal.dark { pal.bar } else { pal.field }, pal.line);
    p.icon(DOWN, 12.0, bx.x + 18.0, bx.y + 20.0, pal.muted);
    p.text(Face::Ui, m.text, bx.x + 38.0, bx.y + 20.0, "Details", pal.text, 200.0);
    for (i, l) in details.iter().enumerate() {
        p.text(Face::Mono, 12.0, bx.x + 12.0 + 1.0, bx.y + 48.0 + 8.4 + i as f32 * 16.8, &l.replace("{host}", host), pal.muted, bx.w - 24.0);
    }
    r
}
