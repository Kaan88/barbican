//! The Copy code preview (v32-copycode): a message's Copy code button opens this dialog, drawn by
//! the window (never by the WebView, which is parked under it as under any popup). It shows the
//! exact text Copy writes (`code_preview::Preview`): monospace, scrollable both ways, line
//! numbers beside it, white space and invisible characters marked, the line count, and a warning
//! when anything is hidden. Copy (the default: Enter, Ctrl+C) writes `Preview::text` byte for byte;
//! Cancel (Escape) writes nothing.
use crate::code_preview::{Look, Preview};
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::scrollarea::{self, ScrollArea};
use mdshared_ui::theme::Palette;
use mdshared_ui::{focus, overlay, scroll};

/// The code's text size and line pitch.
pub const FONT: f32 = 13.0;
pub const LINE_H: f32 = 20.0;
const TITLE: &str = "Copy this code?";
const LEGEND: &str = "\u{2192} tab   \u{b7} space at a line end   \u{2039}U+\u{2026}\u{203a} invisible character   \u{2039}40 spaces\u{203a} long blank run   \u{21b5} final line break";

/// A button of the dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit { Cancel, Copy }

/// What the reader chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer { Copy, Cancel }

/// Where the dialog's parts were drawn last.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Geo {
    pub card: Rect,
    /// The framed box holding the gutter and the code.
    pub frame: Rect,
    pub gutter: Rect,
    /// The scrolling code area.
    pub code: Rect,
    pub cancel: Rect,
    pub copy: Rect,
}

/// A scrollbar thumb being dragged: which bar, and where on the thumb it was taken.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drag { down: bool, grab: f32 }

/// The open preview.
pub struct CodeDialog {
    pub preview: Preview,
    /// The page had the keyboard when it opened: it gets it back when the dialog closes.
    pub back_to_page: bool,
    /// The card page it came from (a conversation's), else the reader's page.
    pub card: Option<String>,
    pub focus: Hit,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    pub scroll: ScrollArea,
    /// The width of one column of the code's font (measured when first drawn).
    pub cell: f32,
    pub geo: Option<Geo>,
    drag: Option<Drag>,
}

impl CodeDialog {
    pub fn new(preview: Preview, back_to_page: bool, card: Option<String>) -> CodeDialog {
        CodeDialog { preview, back_to_page, card, focus: Hit::Copy, hover: None, pressed: None, scroll: ScrollArea::new(), cell: 0.0, geo: None, drag: None }
    }

    /// A key. Escape cancels; Enter, Space (not held) answer the focused button (Copy at first);
    /// Ctrl+C copies; Tab moves between the buttons; the arrows, Page Up/Down, Home and End
    /// scroll the code.
    pub fn key(&mut self, name: &KeyName, mods: Mods, repeat: bool) -> Option<Answer> {
        match name {
            KeyName::Escape => return Some(Answer::Cancel),
            KeyName::Enter | KeyName::Space if !repeat && !mods.ctrl && !mods.alt => {
                return Some(if self.focus == Hit::Copy { Answer::Copy } else { Answer::Cancel });
            }
            KeyName::Enter | KeyName::Space => {}
            KeyName::Char(c) if mods.ctrl && !mods.alt && c.eq_ignore_ascii_case(&'c') && !repeat => return Some(Answer::Copy),
            KeyName::Tab => self.focus = if self.focus == Hit::Copy { Hit::Cancel } else { Hit::Copy },
            k => { self.scroll.key(k.clone(), mods); }
        }
        None
    }

    /// The wheel (the host's sign: positive moves the content down or right).
    pub fn wheel(&mut self, dx: f32, dy: f32) -> bool { self.scroll.wheel(dx as f64, dy as f64, false) }

    /// The pointer moved: the button under it lights, a dragged thumb follows. True: redraw.
    pub fn pointer(&mut self, x: f32, y: f32) -> bool {
        let Some(g) = self.geo else { return false };
        if let Some(d) = self.drag {
            let (down, across) = self.scroll.bars(g.code);
            let (cw, ch) = self.scroll.content();
            let (vw, vh) = self.scroll.view();
            let (ox, oy) = self.scroll.offset();
            if d.down {
                if let Some((track, thumb)) = down {
                    let to = scroll::offset_for_thumb(track, thumb.h, y - d.grab, ch as f32, vh as f32);
                    return self.scroll.set_offset((ox, to as f64));
                }
            } else if let Some((track, thumb)) = across {
                let to = scroll::offset_for_hthumb(track, thumb.w, x - d.grab, cw as f32, vw as f32);
                return self.scroll.set_offset((to as f64, oy));
            }
            return false;
        }
        let h = hit(&g, x, y);
        let changed = h != self.hover;
        self.hover = h;
        changed
    }

    /// A press: on a button it is held until the release; on a scrollbar it takes the thumb (on
    /// the track it moves the thumb there first).
    pub fn press(&mut self, x: f32, y: f32) {
        let Some(g) = self.geo else { return };
        self.pressed = hit(&g, x, y);
        if self.pressed.is_some() { return; }
        let (down, across) = self.scroll.bars(g.code);
        let (cw, ch) = self.scroll.content();
        let (vw, vh) = self.scroll.view();
        let (ox, oy) = self.scroll.offset();
        let grow = |t: Rect| t.inset(-3.0);
        if let Some((track, thumb)) = down.filter(|(t, _)| grow(*t).contains(x, y)) {
            let grab = if thumb.contains(x, y) { y - thumb.y } else {
                let to = scroll::offset_for_thumb(track, thumb.h, y - thumb.h / 2.0, ch as f32, vh as f32);
                self.scroll.set_offset((ox, to as f64));
                thumb.h / 2.0
            };
            self.drag = Some(Drag { down: true, grab });
        } else if let Some((track, thumb)) = across.filter(|(t, _)| grow(*t).contains(x, y)) {
            let grab = if thumb.contains(x, y) { x - thumb.x } else {
                let to = scroll::offset_for_hthumb(track, thumb.w, x - thumb.w / 2.0, cw as f32, vw as f32);
                self.scroll.set_offset((to as f64, oy));
                thumb.w / 2.0
            };
            self.drag = Some(Drag { down: false, grab });
        }
    }

    /// A release: the button it was pressed on, if it is still over it, answers.
    pub fn release(&mut self, x: f32, y: f32) -> Option<Answer> {
        self.drag = None;
        let p = self.pressed.take()?;
        let g = self.geo?;
        (hit(&g, x, y) == Some(p)).then_some(if p == Hit::Copy { Answer::Copy } else { Answer::Cancel })
    }

    /// Draws the dialog over the window `win` (backdrop, card, text, buttons). `hc`: high or
    /// more contrast (the system's, or Settings > Accessibility > Contrast): marks and the
    /// muted lines in the text colour, framed instead of only tinted.
    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, win: Rect, hc: bool) {
        let muted = if hc { pal.text } else { pal.muted };
        p.fill_a(win, [0, 0, 0], if pal.dark { 0.45 } else { 0.28 });
        if self.cell <= 0.0 { self.cell = p.measure(Face::Mono, FONT, "0").max(1.0); }
        let warning = self.preview.warning();
        // the mockup's card (docs/mockups/mail-code-preview.html): 760 x 520, smaller in a smaller window
        let cw = (win.w - 48.0).clamp(320.0, 760.0);
        let ch = (win.h - 48.0).clamp(280.0, 520.0);
        let c = overlay::dialog_card(cw, ch, win.w, win.h);
        let card = Rect::new(c.x + win.x, c.y + win.y, c.w, c.h);
        let foot = super::elevation::dialog_card(p, pal, card);
        let pad = overlay::DIALOG_PAD;
        let x = card.x + pad;
        let w = card.w - 2.0 * pad;
        p.text(Face::Semibold, 17.0, x, card.y + 34.0, TITLE, pal.text, w);
        p.text(Face::Ui, 13.0, x, card.y + 60.0, &self.preview.summary(), muted, w);
        let mut y = card.y + 76.0;
        if let Some(text) = &warning {
            let r = Rect::new(x, y, w, 28.0);
            if hc { p.frame(r, 5.0, pal.warn_bg, pal.text); } else { p.rbox(r, 5.0, pal.warn_bg); }
            p.text(Face::Semibold, 12.5, r.x + 10.0, r.cy(), text, pal.text, r.w - 20.0);
            y += 36.0;
        }
        p.text(Face::Ui, 12.0, x, y + 8.0, LEGEND, muted, w);
        y += 22.0;
        let frame = Rect::new(x, y, w, (foot.y - 16.0 - y).max(LINE_H * 2.0));
        p.frame(frame, 6.0, pal.field, if hc { pal.text } else { pal.line });
        let digits = self.preview.rows.last().map(|r| r.last).unwrap_or(1).to_string().len().max(2);
        let gw = (digits as f32 * self.cell + 20.0).round();
        let gutter = Rect::new(frame.x + 1.0, frame.y + 1.0, gw, frame.h - 2.0);
        p.fill(Rect::new(gutter.right(), gutter.y, 1.0, gutter.h), pal.line);
        let code = Rect::new(gutter.right() + 1.0, frame.y + 1.0, frame.right() - 1.0 - gutter.right() - 1.0, frame.h - 2.0);
        // the content: every row's columns, a little room around the text
        let content_w = self.preview.cols as f32 * self.cell + 24.0;
        let content_h = self.preview.rows.len() as f32 * LINE_H + 12.0;
        self.scroll.set_view((code.w as f64, code.h as f64));
        self.scroll.set_content((content_w as f64, content_h as f64));
        let (ox, oy) = self.scroll.offset();
        let (ox, oy) = (ox as f32, oy as f32);
        let first = ((oy - 6.0) / LINE_H).floor().max(0.0) as usize;
        let last = (((oy + code.h) / LINE_H).ceil() as usize + 1).min(self.preview.rows.len());
        // the gutter's line numbers (a folded stretch of blank lines names its first and last)
        let gclip = p.clip(gutter);
        for i in first..last {
            let r = &self.preview.rows[i];
            let cy = gutter.y + 6.0 + i as f32 * LINE_H - oy + LINE_H / 2.0;
            let n = if r.first == r.last { r.first.to_string() } else { format!("{}\u{2013}{}", r.first, r.last) };
            let size = if r.first == r.last { FONT } else { 11.0 };
            p.text_right(Face::Mono, size, gutter.right() - 8.0, cy, &n, muted);
        }
        p.restore(gclip);
        let saved = self.scroll.scrolled(p, code);
        for i in first..last {
            let r = &self.preview.rows[i];
            let cy = 6.0 + i as f32 * LINE_H + LINE_H / 2.0;
            for s in &r.segs {
                let sx = 12.0 + s.col as f32 * self.cell;
                let sw = s.width as f32 * self.cell;
                if sx + sw < ox - self.cell || sx > ox + code.w + self.cell { continue; }
                match s.look {
                    Look::Text => { p.text(Face::Mono, FONT, sx, cy, &s.text, pal.text, f32::INFINITY); }
                    Look::Space => { p.text(Face::Mono, FONT, sx, cy, &s.text, muted, f32::INFINITY); }
                    Look::Hidden => {
                        let r = Rect::new(sx, cy - 8.0, sw, 16.0);
                        if hc { p.frame(r, 3.0, pal.warn_bg, pal.text); } else { p.rbox(r, 3.0, pal.warn_bg); }
                        p.text(Face::Mono, FONT, sx, cy, &s.text, if hc { pal.text } else { pal.warn }, f32::INFINITY);
                    }
                }
            }
        }
        saved.restore(p);
        // rows that go on past either edge of the view say so at that edge
        let rclip = p.clip(code);
        for i in first..last {
            let r = &self.preview.rows[i];
            let cy = code.y + 6.0 + i as f32 * LINE_H - oy + LINE_H / 2.0;
            let right = 12.0 + r.cols as f32 * self.cell - ox;
            if right > code.w - 4.0 {
                let m = Rect::new(code.right() - 16.0, cy - 9.0, 14.0, 18.0);
                p.rbox(m, 3.0, pal.accent);
                p.text_center(Face::Semibold, 13.0, m, "\u{203a}", pal.on_accent);
            }
            if ox > 4.0 && r.cols > 0 {
                let m = Rect::new(code.x + 2.0, cy - 9.0, 14.0, 18.0);
                p.rbox(m, 3.0, pal.accent);
                p.text_center(Face::Semibold, 13.0, m, "\u{2039}", pal.on_accent);
            }
        }
        p.restore(rclip);
        scrollarea::draw_bars(p, pal, code, &self.scroll, self.drag.is_some());
        // the buttons: Cancel, then Copy (the default)
        let by = foot.y + (overlay::DIALOG_FOOTER - 32.0) / 2.0;
        let copy_w = overlay::dialog_button_w(p, "Copy");
        let copy = Rect::new(foot.right() - pad - copy_w, by, copy_w, 32.0);
        let cancel_w = overlay::dialog_button_w(p, "Cancel");
        let cancel = Rect::new(copy.x - 8.0 - cancel_w, by, cancel_w, 32.0);
        p.text(Face::Ui, 12.0, x, foot.y + overlay::DIALOG_FOOTER / 2.0, "Copy puts exactly this text on the clipboard.", muted, (cancel.x - 12.0 - x).max(0.0));
        overlay::draw_dialog_button(p, pal, cancel, "Cancel", false, self.hover == Some(Hit::Cancel), self.pressed == Some(Hit::Cancel));
        overlay::draw_dialog_button(p, pal, copy, "Copy", true, self.hover == Some(Hit::Copy), self.pressed == Some(Hit::Copy));
        focus::draw_ring(p, pal, if self.focus == Hit::Copy { copy } else { cancel }, 6.0);
        self.geo = Some(Geo { card, frame, gutter, code, cancel, copy });
    }
}

fn hit(g: &Geo, x: f32, y: f32) -> Option<Hit> {
    if g.copy.contains(x, y) { Some(Hit::Copy) } else if g.cancel.contains(x, y) { Some(Hit::Cancel) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_preview::preview;

    fn dialog(text: &str) -> CodeDialog { CodeDialog::new(preview(text.into()).unwrap(), false, None) }

    #[test]
    fn copy_is_the_default_and_escape_cancels() {
        let mut d = dialog("echo hi");
        let none = Mods::default();
        assert_eq!(d.key(&KeyName::Enter, none, false), Some(Answer::Copy));
        assert_eq!(d.key(&KeyName::Enter, none, true), None, "a held Enter is not an answer");
        assert_eq!(d.key(&KeyName::Escape, none, false), Some(Answer::Cancel));
        assert_eq!(d.key(&KeyName::Tab, none, false), None);
        assert_eq!(d.focus, Hit::Cancel);
        assert_eq!(d.key(&KeyName::Space, none, false), Some(Answer::Cancel));
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        assert_eq!(d.key(&KeyName::Char('c'), ctrl, false), Some(Answer::Copy));
        assert_eq!(d.key(&KeyName::Char('c'), none, false), None);
    }

    #[test]
    fn keys_scroll_the_code_both_ways() {
        let long: String = (0..200).map(|i| format!("line {i} {}\n", "x".repeat(300))).collect();
        let mut d = dialog(&long);
        d.scroll.set_view((400.0, 200.0));
        d.scroll.set_content((300.0 * 8.0, 200.0 * LINE_H as f64));
        let none = Mods::default();
        d.key(&KeyName::PageDown, none, false);
        d.key(&KeyName::Right, none, false);
        let (x, y) = d.scroll.offset();
        assert!(x > 0.0 && y > 0.0, "{x} {y}");
        d.key(&KeyName::End, Mods { ctrl: true, ..none }, false);
        assert_eq!(d.scroll.offset(), d.scroll.max());
        assert!(d.wheel(0.0, 120.0));
    }

    #[test]
    fn a_click_answers_only_on_the_button_it_was_pressed_on() {
        let mut d = dialog("x");
        d.geo = Some(Geo { cancel: Rect::new(0.0, 0.0, 50.0, 30.0), copy: Rect::new(60.0, 0.0, 50.0, 30.0), ..Geo::default() });
        d.press(70.0, 10.0);
        assert_eq!(d.release(70.0, 10.0), Some(Answer::Copy));
        d.press(70.0, 10.0);
        assert_eq!(d.release(10.0, 10.0), None, "released on another button");
        d.press(10.0, 10.0);
        assert_eq!(d.release(10.0, 10.0), Some(Answer::Cancel));
        assert_eq!(d.release(70.0, 10.0), None, "no press, no answer");
    }
    #[test]
    fn the_dialog_draws_marks_where_the_hidden_characters_are() {
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let pal = mdshared_ui::theme::LIGHT;
        for hc in [false, true] {
            let mut d = dialog("echo ok\u{200b}\n\tdone  ");
            let mut bmp = mdshared_text::Bitmap::new(1280, 800);
            {
                let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
                d.draw(&mut p, &pal, Rect::new(0.0, 0.0, 1280.0, 800.0), hc);
            }
            let g = d.geo.expect("drawn");
            assert!(g.card.w <= 760.0 && g.code.w > 400.0 && g.copy.x > g.cancel.right(), "{g:?}");
            // the hidden mark is tinted after "echo ok" (7 columns in from the text's start)
            let x = (g.code.x + 12.0 + 7.5 * d.cell) as u32;
            let y = (g.code.y + 6.0 + LINE_H / 2.0) as u32;
            let at = |x: u32, y: u32| { let i = ((y * 1280 + x) * 4) as usize; [bmp.pixels[i + 2], bmp.pixels[i + 1], bmp.pixels[i]] };
            let tinted = (x..x + (8.0 * d.cell) as u32).any(|x| at(x, y - 6) == pal.warn_bg);
            assert!(tinted, "hc={hc}: no mark tint at {x},{y}");
            // the text before it is not
            assert!(!(g.code.x as u32 + 14..g.code.x as u32 + 12 + (6.0 * d.cell) as u32).any(|x| at(x, y - 6) == pal.warn_bg));
        }
    }
}
