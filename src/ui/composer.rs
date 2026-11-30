//! The composer (U6): a new message, a reply, reply all or forward in the content area, where
//! the list and the reader were (`docs/mockups/compose-new.html`; one window, no pop-out).
//!
//! What it holds is the form (From, To, Cc, Bcc, Subject) and the body, a plain-text
//! `textarea::TextArea` (toolkit K9). Everything else is `compose`'s, as it was in the old app:
//! the identities, the threading, the attachments, the draft id, the checks before sending and
//! the body as an `rte` document (`sync_body` copies the text area into it before a key, a save
//! or a send). Rich text (the format bar, inline images) is a later step; a composer opens in
//! plain text.

use super::icons;
use super::metrics::Metrics;
use crate::compose::{self, Fields};
use mdshared_ui::controls::button;
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::textarea::{Area, AreaColors, TabKey, TextArea};
use mdshared_ui::textfield::FieldInput;
use mdshared_ui::theme::Palette;

/// The form's fields, in tab order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fld { To = 0, Cc = 1, Bcc = 2, Subject = 3 }

impl Fld {
    pub const ALL: [Fld; 4] = [Fld::To, Fld::Cc, Fld::Bcc, Fld::Subject];
    pub fn label(self) -> &'static str {
        match self { Fld::To => "To", Fld::Cc => "Cc", Fld::Bcc => "Bcc", Fld::Subject => "Subject" }
    }
}

/// A part of the composer, for the pointer and the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Field(Fld),
    Body,
    From,
    CcBcc,
    Send,
    Attach,
    Discard,
    Close,
    /// An attachment's remove button.
    AttRemove(u16),
}

/// The composer's state on screen.
pub struct Composer {
    /// "New message", "Reply", "Reply all", "Forward", "Draft".
    pub title: String,
    /// The message it answers or forwards (empty for a new one).
    pub of: String,
    pub fields: [(FramedField, FieldInput); 4],
    pub show_cc: bool,
    pub body: TextArea,
    /// Where From is in `compose::from_list()`.
    pub from_index: usize,
    /// What runs now ("Sending…", "Saving…"): the buttons wait.
    pub busy: Option<&'static str>,
    /// A line under the buttons: a warning to confirm, what is wrong, "Draft saved".
    pub note: String,
    pub note_error: bool,
    /// The body changed since it was last copied into `rte` (`sync_body`).
    pub body_dirty: bool,
    /// From as a name and an address of its own (a catch-all reply, a draft's sender).
    pub from_override: Option<(String, String)>,
    /// The user picked From: identities read late do not change it.
    pub from_chosen: bool,
    /// The autosave generation it opened in (late answers for another composer are dropped).
    pub gen: u64,
    parts: Vec<(Part, Rect)>,
    body_rect: Rect,
}

impl Composer {
    /// A composer for `title` with the opening `compose::start` (or `start_draft`) made; the body
    /// is what `compose` put into the editor (the quote, a draft's text).
    pub fn new(title: &str, of: &str, o: &compose::Opening) -> Composer {
        let mk = |ph: &str| (FramedField::new().with_placeholder(ph), FieldInput::new());
        let mut fields = [mk(""), mk(""), mk(""), mk("Subject")];
        for (f, t) in [(Fld::To, &o.to), (Fld::Cc, &o.cc), (Fld::Bcc, &o.bcc), (Fld::Subject, &o.subject)] {
            fields[f as usize].0.field_mut().set_text(t);
        }
        let mut body = TextArea::with_text(&crate::rte::to_text()).tab_key(TabKey::MoveFocus).placeholder("Write your message");
        body.set_caret(0);
        Composer {
            title: title.to_string(),
            of: of.to_string(),
            show_cc: !o.cc.is_empty() || !o.bcc.is_empty(),
            fields,
            body,
            from_index: 0,
            busy: None,
            note: String::new(),
            note_error: false,
            body_dirty: false,
            from_override: None,
            from_chosen: false,
            gen: 0,
            parts: Vec::new(),
            body_rect: Rect::default(),
        }
    }

    pub fn text(&self, f: Fld) -> &str { self.fields[f as usize].0.text() }

    pub fn set_text(&mut self, f: Fld, t: &str) { self.fields[f as usize].0.field_mut().set_text(t); }

    /// The fields `compose` checks, saves and sends (plain text for now).
    pub fn form(&self) -> Fields {
        Fields {
            to: self.text(Fld::To).to_string(),
            cc: self.text(Fld::Cc).to_string(),
            bcc: self.text(Fld::Bcc).to_string(),
            subject: self.text(Fld::Subject).to_string(),
            from_index: self.from_index as i32,
            plain: true,
            from_custom: self.from_override.is_some(),
            from_name: self.from_override.as_ref().map(|o| o.0.clone()).unwrap_or_default(),
            from_email: self.from_override.as_ref().map(|o| o.1.clone()).unwrap_or_default(),
            ..Fields::default()
        }
    }

    /// Puts back what `check_send` changed in the fields (typed recipients committed).
    pub fn show_form(&mut self, f: &Fields) {
        for (fld, t) in [(Fld::To, &f.to), (Fld::Cc, &f.cc), (Fld::Bcc, &f.bcc), (Fld::Subject, &f.subject)] {
            if self.text(fld) != t.as_str() { self.set_text(fld, t); }
        }
    }

    /// Copies the body into `compose`'s document, when it changed.
    pub fn sync_body(&mut self) {
        if !self.body_dirty { return; }
        crate::rte::set_doc(crate::rte::model::Doc::from_text(self.body.text()));
        self.body_dirty = false;
    }

    /// The fields shown, in tab order.
    pub fn shown_fields(&self) -> Vec<Fld> {
        Fld::ALL.into_iter().filter(|f| self.show_cc || !matches!(f, Fld::Cc | Fld::Bcc)).collect()
    }

    /// The focus stops, in tab order.
    pub fn stops(&self) -> Vec<Part> {
        let mut v = Vec::new();
        if compose::from_list().len() > 1 { v.push(Part::From); }
        v.extend(self.shown_fields().into_iter().map(Part::Field));
        if !self.show_cc { v.push(Part::CcBcc); }
        v.push(Part::Body);
        v.extend([Part::Send, Part::Attach, Part::Discard, Part::Close]);
        v
    }

    pub fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        self.parts.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(p, _)| *p)
    }

    pub fn rect(&self, part: Part) -> Option<Rect> {
        if part == Part::Body { return Some(self.body_rect); }
        self.parts.iter().find(|(p, _)| *p == part).map(|(_, r)| *r)
    }

    /// The body's area for the toolkit (also between frames: the last one drawn).
    pub fn body_area(&self, m: &Metrics, scale: f32) -> Area {
        Area::new(self.body_rect, Face::Ui, m.text_body, scale)
    }

    pub fn any_menu_open(&self) -> bool {
        self.body.menu_open() || self.fields.iter().any(|(_, i)| i.menu_open())
    }

    /// Whether anything is typed (closing an untouched composer keeps nothing).
    pub fn is_blank(&self) -> bool {
        Fld::ALL.iter().all(|f| self.text(*f).trim().is_empty()) && self.body.text().trim().is_empty()
            && compose::attachment_rows().is_empty()
    }
}

/// How it is drawn this frame.
pub struct Look {
    pub focus: Option<Part>,
    pub ring: bool,
    pub hover: Option<Part>,
    pub pressed: Option<Part>,
    pub caret_on: bool,
    pub high_contrast: bool,
}

const LABEL_W: f32 = 64.0;

/// Draws the composer in `area` and lays out its parts. Returns the body's caret (for the
/// input method) when the body has the keyboard.
pub fn draw(p: &mut Painter, pal: &Palette, m: &Metrics, area: Rect, c: &mut Composer, look: &Look) -> Option<Rect> {
    p.fill(area, pal.page);
    c.parts.clear();
    let pad = 20.0;
    let x = area.x + pad;
    let w = (area.w - 2.0 * pad).max(120.0);
    let mut y = area.y + 14.0;
    let hot = |part: Part| look.hover == Some(part);
    let lk = |part: Part| button::Look {
        hovered: hot(part),
        pressed: look.pressed == Some(part) && hot(part),
        disabled: c.busy.is_some() && !matches!(part, Part::Close),
        ..Default::default()
    };
    // the head: what it is, and the way out
    p.text(Face::Semibold, 16.0, x, y + 16.0, &c.title, pal.text, w - 220.0);
    let mut bx = x + w;
    for (part, label) in [(Part::Close, "Close"), (Part::Discard, "Discard")] {
        let bw = button::width(p, label, button::Kind::Subtle);
        bx -= bw;
        let r = Rect::new(bx, y, bw, button::HEIGHT);
        button::draw(p, pal, r, label, button::Kind::Subtle, lk(part));
        c.parts.push((part, r));
        bx -= 6.0;
    }
    y += button::HEIGHT + 10.0;
    // From, when there is a choice
    let from = compose::from_list();
    if from.len() > 1 {
        let r = Rect::new(x, y, w, 30.0);
        p.text(Face::Ui, m.text_small, x, r.cy(), "From", pal.muted, LABEL_W);
        let fr = Rect::new(x + LABEL_W, y, w - LABEL_W, 30.0);
        if hot(Part::From) { p.rbox(fr, m.radius, pal.hover); }
        let label = from.get(c.from_index).cloned().unwrap_or_default();
        let tw = p.text(Face::Ui, m.text, fr.x + 8.0, fr.cy(), &label, pal.text, fr.w - 30.0);
        p.icon(icons::DOWN, 12.0, (fr.x + 8.0 + tw + 12.0).min(fr.right() - 12.0), fr.cy(), pal.muted);
        c.parts.push((Part::From, fr));
        y += 36.0;
    }
    // the form
    for fld in c.shown_fields() {
        p.text(Face::Ui, m.text_small, x, y + 16.0, fld.label(), pal.muted, LABEL_W);
        let mut fw = w - LABEL_W;
        if fld == Fld::To && !c.show_cc {
            let lw = p.measure(Face::Ui, m.text_small, "Cc Bcc") + 16.0;
            let lr = Rect::new(x + w - lw, y + 2.0, lw, 28.0);
            if hot(Part::CcBcc) { p.rbox(lr, m.radius, pal.hover); }
            p.text_center(Face::Ui, m.text_small, lr, "Cc Bcc", pal.accent);
            c.parts.push((Part::CcBcc, lr));
            fw -= lw + 6.0;
        }
        let r = Rect::new(x + LABEL_W, y, fw, 32.0);
        let fl = field::Look { focused: look.focus == Some(Part::Field(fld)), high_contrast: look.high_contrast, disabled: c.busy.is_some(), ..field::Look::default() };
        let caret = look.caret_on && fl.focused;
        field::draw(p, pal, r, &mut c.fields[fld as usize].0, fl, caret);
        c.parts.push((Part::Field(fld), r));
        y += 38.0;
    }
    y += 4.0;
    // the foot: Send, Attach, the note; the attachments over it
    let atts = compose::attachment_rows();
    let foot_h = button::HEIGHT + 24.0;
    let att_h = if atts.is_empty() { 0.0 } else { 34.0 };
    let body_bottom = area.bottom() - foot_h - att_h - 8.0;
    let body_r = Rect::new(x, y, w, (body_bottom - y).max(60.0));
    p.frame(body_r, m.radius, pal.pane, if look.focus == Some(Part::Body) { pal.accent } else { pal.line });
    let inner = Rect::new(body_r.x + 10.0, body_r.y + 6.0, (body_r.w - 14.0).max(1.0), (body_r.h - 8.0).max(1.0));
    c.body_rect = inner;
    let colors = AreaColors::from_palette(pal);
    let body_area = Area::new(inner, Face::Ui, m.text_body, p.scale);
    let focused = look.focus == Some(Part::Body);
    let caret = c.body.draw(p, body_area, &colors, focused, look.caret_on && focused);
    c.body.draw_bars(p, pal, body_area, hot(Part::Body));
    let mut ay = body_r.bottom() + 8.0;
    if !atts.is_empty() {
        let mut ax = x;
        for (i, (name, size, _)) in atts.iter().enumerate() {
            let label = format!("{name}  {size}");
            let cw = (p.measure(Face::Ui, m.text_small, &label) + 52.0).min(260.0);
            if ax + cw > x + w && ax > x { break; }
            let r = Rect::new(ax, ay, cw, 28.0);
            p.frame(r, m.radius, pal.pane, pal.line);
            p.icon(icons::CLIP, 12.0, r.x + 12.0, r.cy(), pal.muted);
            p.text(Face::Ui, m.text_small, r.x + 24.0, r.cy(), &label, pal.text, cw - 50.0);
            let xr = Rect::new(r.right() - 24.0, r.y + 4.0, 20.0, 20.0);
            if hot(Part::AttRemove(i as u16)) { p.rbox(xr, 4.0, pal.hover); }
            p.icon(icons::DELETE, 11.0, xr.cx(), xr.cy(), pal.muted);
            c.parts.push((Part::AttRemove(i as u16), xr));
            ax += cw + 8.0;
        }
        ay += att_h;
    }
    let send_label = c.busy.unwrap_or("Send");
    let sw = button::width(p, send_label, button::Kind::Primary).max(88.0);
    let sr = Rect::new(x, ay, sw, button::HEIGHT);
    button::draw(p, pal, sr, send_label, button::Kind::Primary, lk(Part::Send));
    c.parts.push((Part::Send, sr));
    let aw = button::width(p, "Attach", button::Kind::Secondary);
    let ar = Rect::new(sr.right() + 8.0, ay, aw, button::HEIGHT);
    button::draw(p, pal, ar, "Attach", button::Kind::Secondary, lk(Part::Attach));
    c.parts.push((Part::Attach, ar));
    if !c.note.is_empty() {
        let ink = if c.note_error { pal.danger } else { pal.muted };
        p.text(Face::Ui, m.text_small, ar.right() + 14.0, ar.cy(), &c.note, ink, (x + w - ar.right() - 14.0).max(0.0));
    }
    // the keyboard's place on the buttons
    if look.ring {
        if let Some(r) = look.focus.filter(|f| !matches!(f, Part::Field(_) | Part::Body)).and_then(|f| c.rect(f)) {
            mdshared_ui::focus::draw_ring(p, pal, r, m.radius);
        }
    }
    caret.map(|r| Rect::new(r.x + inner.x, r.y + inner.y, r.w, r.h)).filter(|_| focused)
}

/// Draws the fields' and the body's edit menus (last, over everything).
pub fn draw_menus(p: &mut Painter, pal: &Palette, window: Rect, c: &mut Composer) {
    for (_, i) in c.fields.iter_mut() { i.draw_menu(p, pal, window); }
    c.body.draw_menu(p, pal, window);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opening(to: &str, cc: &str, subject: &str) -> compose::Opening {
        compose::Opening { to: to.into(), cc: cc.into(), subject: subject.into(), ..Default::default() }
    }

    #[test]
    fn the_form_carries_the_opening_and_is_plain() {
        crate::rte::set_doc(crate::rte::model::Doc::from_text("hello\n\n> quoted"));
        let c = Composer::new("Reply", "m1", &opening("ada@example.org", "", "Re: plans"));
        let f = c.form();
        assert_eq!((f.to.as_str(), f.subject.as_str(), f.plain), ("ada@example.org", "Re: plans", true));
        assert_eq!(c.body.text(), "hello\n\n> quoted");
        assert!(!c.show_cc);
        assert_eq!(c.of, "m1");
    }

    #[test]
    fn cc_shows_when_the_opening_has_one() {
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let c = Composer::new("Reply all", "m1", &opening("a@example.org", "b@example.org", "Re: x"));
        assert!(c.show_cc);
        assert_eq!(c.shown_fields(), Fld::ALL.to_vec());
        let stops = c.stops();
        assert!(!stops.contains(&Part::CcBcc));
        assert_eq!(stops.iter().position(|p| *p == Part::Body), stops.iter().position(|p| *p == Part::Field(Fld::Subject)).map(|i| i + 1));
    }

    #[test]
    fn the_body_reaches_compose_only_when_it_changed() {
        crate::rte::set_doc(crate::rte::model::Doc::from_text("first"));
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        c.body.set_text("second line\nthird");
        c.sync_body();
        // not marked dirty: compose still has the old text
        assert_eq!(crate::rte::to_text().trim_end(), "first");
        c.body_dirty = true;
        c.sync_body();
        assert_eq!(crate::rte::to_text().trim_end(), "second line\nthird");
        assert!(!c.body_dirty);
    }

    #[test]
    fn blank_until_something_is_typed() {
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        assert!(c.is_blank());
        c.set_text(Fld::Subject, "Hello");
        assert!(!c.is_blank());
    }
}
