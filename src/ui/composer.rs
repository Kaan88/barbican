//! The composer (U6): a new message, a reply, reply all or forward in the content area, where
//! the list and the reader were (`docs/mockups/compose-new.html`; one window, no pop-out).
//!
//! What it holds is the form (From, To, Cc, Bcc, Subject) and the body, a plain-text
//! `textarea::TextArea` (toolkit K9). Everything else is `compose`'s, as it was in the old app:
//! the identities, the threading, the attachments, the draft id, the checks before sending and
//! the body as an `rte` document (`sync_body` copies the text area into it before a key, a save
//! or a send).
//!
//! U6b: To, Cc and Bcc are recipient chips with suggestions (`chips`, `recipients`: the committed
//! list is a comma list, the field holds what is still typed), a find bar over the body (Ctrl+F)
//! and a schedule arrow beside Send. Rich text and inline images wait for the toolkit (its text
//! area is plain text only; PLAN.md U6b has the ask), so every composer is plain text.

use super::icons;
use super::metrics::Metrics;
use crate::compose::{self, Fields};
use crate::recipients::{Sources, Suggestion};
use mdshared_ui::controls::button;
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::textarea::{Area, AreaColors, FindOptions, TabKey, TextArea};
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
    /// Attach from Files (Bulwark file-picker-dialog): a file of the file storage, its blob reused.
    FromFiles,
    Discard,
    Close,
    /// An attachment's remove button.
    AttRemove(u16),
    /// A recipient chip, and its remove button.
    Chip(Fld, u16),
    ChipX(Fld, u16),
    /// A row of the suggestion list.
    Sugg(u16),
    /// The arrow beside Send: the schedule menu.
    Schedule,
    /// The find bar: its field, previous, next, close.
    Find,
    FindPrev,
    FindNext,
    FindClose,
}

/// The suggestion list under a recipient field.
#[derive(Clone, Debug)]
pub struct Sugg {
    pub fld: Fld,
    pub list: Vec<Suggestion>,
    /// The text the list was made for.
    pub query: String,
    /// Where the arrows moved the highlight.
    pub moved: Option<i32>,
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
    /// The committed recipients of To, Cc and Bcc (a comma list, groups in RFC 5322 group
    /// syntax); the fields hold what is still typed.
    pub recip: [String; 3],
    /// The chip Backspace selected (the next Backspace removes it).
    pub armed: Option<(Fld, usize)>,
    pub sugg: Option<Sugg>,
    /// The find bar over the body (Ctrl+F).
    pub find: Option<(FramedField, FieldInput)>,
    /// The send in flight (its autosave generation): an answer after the wait ran out is not
    /// this composer's.
    pub sending: Option<u64>,
    /// The part that had the keyboard in the last frame (leaving a recipient field commits it).
    pub last_focus: Option<Part>,
    /// The own domains, for the external-recipient mark.
    pub own_domains: Vec<String>,
    parts: Vec<(Part, Rect)>,
    body_rect: Rect,
}

impl Composer {
    /// A composer for `title` with the opening `compose::start` (or `start_draft`) made; the body
    /// is what `compose` put into the editor (the quote, a draft's text).
    pub fn new(title: &str, of: &str, o: &compose::Opening) -> Composer {
        let mk = |ph: &str| (FramedField::new().with_placeholder(ph), FieldInput::new());
        let mut fields = [mk(""), mk(""), mk(""), mk("Subject")];
        fields[Fld::Subject as usize].0.field_mut().set_text(&o.subject);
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
            recip: [crate::chips::commit("", &o.to), crate::chips::commit("", &o.cc), crate::chips::commit("", &o.bcc)],
            armed: None,
            sugg: None,
            find: None,
            sending: None,
            last_focus: None,
            own_domains: crate::trust::own_domains(&crate::own_addresses()),
            parts: Vec::new(),
            body_rect: Rect::default(),
        }
    }

    /// What is typed in a field (for a recipient field: not a chip yet).
    pub fn input(&self, f: Fld) -> &str { self.fields[f as usize].0.text() }

    /// The field's whole content: the subject, or the recipients with what is typed committed.
    pub fn text(&self, f: Fld) -> String {
        match f {
            Fld::Subject => self.input(f).to_string(),
            _ => crate::chips::commit(&self.recip[f as usize], self.input(f)),
        }
    }

    /// Sets a field's whole content (recipients become chips).
    pub fn set_text(&mut self, f: Fld, t: &str) {
        if f == Fld::Subject { return self.fields[f as usize].0.field_mut().set_text(t); }
        self.recip[f as usize] = crate::chips::commit("", t);
        self.fields[f as usize].0.field_mut().set_text("");
        self.sugg = None;
        self.armed = None;
    }

    /// The chips of a recipient field.
    pub fn chips(&self, f: Fld) -> Vec<crate::chips::RChip> {
        let armed = self.armed.filter(|a| a.0 == f).map(|a| a.1);
        crate::chips::chips(&self.recip[f as usize], armed)
    }

    /// A chip's address is outside the own domains (Bulwark marks external recipients).
    pub fn external(&self, chip: &crate::chips::RChip) -> bool {
        if chip.kind != 0 || self.own_domains.is_empty() { return false; }
        let (_, email) = crate::recipients::split_mailbox(&chip.full);
        let d = email.rsplit_once('@').map(|x| x.1.to_lowercase()).unwrap_or_default();
        !d.is_empty() && !crate::trust::domain_matches(&d, &self.own_domains)
    }

    /// What was typed in recipient field `f` changed: a separator or a pasted list makes chips,
    /// anything else asks for suggestions.
    pub fn recip_edited(&mut self, f: Fld, src: Option<&Sources>) {
        if f == Fld::Subject { return; }
        self.armed = None;
        let i = f as usize;
        let input = self.input(f).to_string();
        if crate::chips::is_pasted_list(&input) {
            if let Some((list, rest)) = crate::chips::paste(&self.recip[i], &input) {
                self.recip[i] = list;
                self.fields[i].0.field_mut().set_text(&rest);
                self.sugg = None;
                return;
            }
        }
        if input.ends_with([',', ';']) {
            self.recip[i] = crate::chips::commit(&self.recip[i], input.trim_end_matches([',', ';']));
            self.fields[i].0.field_mut().set_text("");
            self.sugg = None;
            return;
        }
        let list = src.map(|s| crate::chips::suggestions(s, &self.recip[i], &input)).unwrap_or_default();
        self.sugg = (!list.is_empty()).then(|| Sugg { fld: f, list, query: input.trim().to_string(), moved: None });
    }

    /// The highlighted suggestion (-1: none).
    pub fn highlight(&self) -> i32 {
        let Some(s) = &self.sugg else { return -1 };
        crate::chips::highlight(&s.list, s.moved, &s.query, self.input(s.fld))
    }

    /// Moves the highlight down (or up).
    pub fn step_sugg(&mut self, down: bool) {
        let h = self.highlight();
        let Some(s) = self.sugg.as_mut() else { return };
        let n = s.list.len() as i32;
        if n == 0 { return; }
        s.moved = Some(if down { (h + 1).rem_euclid(n) } else if h <= 0 { n - 1 } else { h - 1 });
    }

    /// Suggestion `i` taken into its field.
    pub fn take_sugg(&mut self, i: usize, src: Option<&Sources>) -> bool {
        let Some(s) = self.sugg.take() else { return false };
        let Some(x) = s.list.get(i) else { return false };
        let empty = Sources::default();
        let Some(list) = crate::chips::insert(&self.recip[s.fld as usize], x, src.unwrap_or(&empty)) else { return false };
        self.recip[s.fld as usize] = list;
        self.fields[s.fld as usize].0.field_mut().set_text("");
        true
    }

    /// Backspace in an empty recipient field: the first selects the last chip, the next removes
    /// it. False when there is text to erase.
    pub fn backspace(&mut self, f: Fld) -> bool {
        if f == Fld::Subject || !self.input(f).is_empty() { return false; }
        let n = self.chips(f).len();
        match self.armed {
            Some((g, i)) if g == f => self.remove_chip(f, i),
            _ if n > 0 => self.armed = Some((f, n - 1)),
            _ => return false,
        }
        true
    }

    pub fn remove_chip(&mut self, f: Fld, i: usize) {
        self.recip[f as usize] = crate::chips::remove(&self.recip[f as usize], i);
        self.armed = None;
    }

    /// Double click on a chip: a group opens into its members, a person goes back to be edited.
    pub fn edit_chip(&mut self, f: Fld, i: usize) {
        let input = self.input(f).to_string();
        if let Some((list, typed)) = crate::chips::edit_chip(&self.recip[f as usize], &input, i) {
            self.recip[f as usize] = list;
            if let Some(t) = typed { self.fields[f as usize].0.field_mut().set_text(&t); }
        }
        self.armed = None;
    }

    /// The keyboard left recipient field `f`: an address typed there becomes a chip (partial
    /// text stays while suggestions were open, Bulwark).
    pub fn blur(&mut self, f: Fld) {
        if f == Fld::Subject { return; }
        let open = self.sugg.as_ref().is_some_and(|s| s.fld == f && !s.list.is_empty());
        let input = self.input(f).to_string();
        if crate::chips::blur_commits(&input, open) {
            self.recip[f as usize] = crate::chips::commit(&self.recip[f as usize], &input);
            self.fields[f as usize].0.field_mut().set_text("");
        }
        if self.sugg.as_ref().is_some_and(|s| s.fld == f) { self.sugg = None; }
        if self.armed.is_some_and(|a| a.0 == f) { self.armed = None; }
    }

    // ---------------- find in the body ----------------

    /// Opens the find bar, seeded with the body's selection when it is on one line.
    pub fn open_find(&mut self) {
        let seed = self.body.find_seed().map(str::to_string);
        let (ff, _) = self.find.get_or_insert_with(|| (FramedField::new().with_placeholder("Find in message"), FieldInput::new()));
        if let Some(t) = seed { ff.field_mut().set_text(&t); }
        let q = ff.text().to_string();
        self.body.set_find(&q, FindOptions::default());
    }

    /// The find query changed: the first match after the caret is selected.
    pub fn find_edited(&mut self) {
        let q = self.find.as_ref().map(|f| f.0.text().to_string()).unwrap_or_default();
        self.body.set_find(&q, FindOptions::default());
        if !q.is_empty() { self.body.find_next(); }
    }

    pub fn find_step(&mut self, forward: bool) {
        if self.find.is_none() { return; }
        if forward { self.body.find_next(); } else { self.body.find_previous(); }
    }

    pub fn close_find(&mut self) {
        self.find = None;
        self.body.clear_find();
    }

    /// "3 of 17", "No results", or nothing while the query is empty.
    pub fn find_label(&self) -> String {
        let q = self.find.as_ref().map(|f| f.0.text()).unwrap_or("");
        if q.is_empty() { return String::new(); }
        let st = self.body.find_status();
        match (st.total, st.current) {
            (0, _) => "No results".into(),
            (n, Some(c)) => format!("{} of {n}", c + 1),
            (n, None) => format!("{n} found"),
        }
    }

    /// The fields `compose` checks, saves and sends (plain text: the text area has no rich text).
    pub fn form(&self) -> Fields {
        Fields {
            to: self.recip[0].clone(),
            cc: self.recip[1].clone(),
            bcc: self.recip[2].clone(),
            subject: self.input(Fld::Subject).to_string(),
            typed: [self.input(Fld::To).to_string(), self.input(Fld::Cc).to_string(), self.input(Fld::Bcc).to_string()],
            from_index: self.from_index as i32,
            plain: true,
            from_custom: self.from_override.is_some(),
            from_name: self.from_override.as_ref().map(|o| o.0.clone()).unwrap_or_default(),
            from_email: self.from_override.as_ref().map(|o| o.1.clone()).unwrap_or_default(),
            ..Fields::default()
        }
    }

    /// The form with what is typed in the recipient fields counted (what a draft keeps).
    pub fn saved_form(&self) -> Fields {
        let mut f = self.form();
        for (field, typed) in [&mut f.to, &mut f.cc, &mut f.bcc].into_iter().zip(f.typed.iter_mut()) {
            *field = crate::chips::commit(field, typed);
            typed.clear();
        }
        f
    }

    /// Puts back what `check_send` changed in the fields (typed recipients committed).
    pub fn show_form(&mut self, f: &Fields) {
        for (i, t) in [&f.to, &f.cc, &f.bcc].into_iter().enumerate() {
            self.recip[i] = t.clone();
            if self.fields[i].0.text() != f.typed[i] { self.fields[i].0.field_mut().set_text(&f.typed[i]); }
        }
        if self.input(Fld::Subject) != f.subject { self.fields[Fld::Subject as usize].0.field_mut().set_text(&f.subject); }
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
        if self.find.is_some() { v.extend([Part::Find, Part::FindPrev, Part::FindNext, Part::FindClose]); }
        v.push(Part::Body);
        v.extend([Part::Send, Part::Schedule, Part::Attach, Part::FromFiles, Part::Discard, Part::Close]);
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
            || self.find.as_ref().is_some_and(|f| f.1.menu_open())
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
const CHIP_H: f32 = 26.0;
/// The narrowest the typing field gets beside the chips before it goes to a line of its own.
const INPUT_MIN: f32 = 140.0;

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
    // the form: chips, then the field for what is typed
    let mut sugg_anchor: Option<Rect> = None;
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
        // one box holds the chips and the field for what is typed: its edge, the accent and the
        // halo while the keyboard is in it (see fieldstyle), and nothing of the inner field's own
        let x0 = x + LABEL_W;
        let top = y;
        let (cl, cr) = (x0 + 4.0, x0 + fw - 4.0);
        let mut cx = cl;
        let mut placed = Vec::new();
        if fld != Fld::Subject {
            for (i, chip) in c.chips(fld).iter().enumerate() {
                let tw = p.measure(Face::Ui, m.text_small, &chip.label).min(220.0);
                let cw = tw + 40.0;
                if cx + cw > cr && cx > cl { cx = cl; y += CHIP_H + 6.0; }
                placed.push((i, Rect::new(cx, y + 3.0, cw.min(cr - cl), CHIP_H)));
                cx += cw.min(cr - cl) + 6.0;
            }
            if cx + INPUT_MIN > cr && cx > cl { cx = cl; y += CHIP_H + 6.0; }
        }
        // no chip on its line: the field starts at the box's edge, as a plain field's text does
        let fx = if cx == cl { x0 + 1.0 } else { cx };
        let r = Rect::new(fx, y + 1.0, (x0 + fw - 1.0 - fx).max(INPUT_MIN.min(fw)), 30.0);
        let fl = field::Look { focused: look.focus == Some(Part::Field(fld)), high_contrast: look.high_contrast, disabled: c.busy.is_some(), ..field::Look::default() };
        let boxr = Rect::new(x0, top, fw, r.bottom() + 1.0 - top);
        let on = fl.focused && !fl.disabled;
        let strong = super::fieldstyle::strong(look.ring, look.high_contrast);
        if on { super::fieldstyle::before(p, pal, boxr, field::RADIUS, strong); }
        p.frame(boxr, field::RADIUS, pal.field, super::fieldstyle::rest_edge(pal, look.high_contrast));
        // the input's rect first (what `rect` finds), then the box: a press on its padding or
        // between the chips is the input's (`part_at` takes the last that holds the point)
        c.parts.push((Part::Field(fld), r));
        c.parts.push((Part::Field(fld), boxr));
        for (i, r) in placed {
            let chip = &c.chips(fld)[i];
            let ext = c.external(chip);
            let (bg, edge) = match () {
                _ if chip.selected => (pal.selection, pal.accent),
                _ if chip.kind == 2 => (pal.pane, pal.danger),
                _ if ext => (pal.warn_bg, pal.warn),
                _ if chip.kind == 1 => (pal.pane, pal.accent),
                _ => (if hot(Part::Chip(fld, i as u16)) { pal.hover } else { pal.pane }, pal.line),
            };
            p.frame(r, CHIP_H / 2.0, bg, edge);
            let ink = if chip.kind == 2 { pal.danger } else { pal.text };
            p.text(Face::Ui, m.text_small, r.x + 10.0, r.cy(), &chip.label, ink, r.w - 34.0);
            let xr = Rect::new(r.right() - 22.0, r.y + 4.0, 18.0, 18.0);
            if hot(Part::ChipX(fld, i as u16)) { p.rbox(xr, 9.0, pal.hover); }
            p.icon(icons::CROSS, 9.0, xr.cx(), xr.cy(), pal.muted);
            c.parts.push((Part::Chip(fld, i as u16), r));
            c.parts.push((Part::ChipX(fld, i as u16), xr));
        }
        let caret = look.caret_on && fl.focused;
        super::fieldstyle::draw_bare(p, pal, r, &mut c.fields[fld as usize].0, fl, caret);
        // the edge last: the inner field's fill would cover the strong edge's inner pixel
        if on { super::fieldstyle::edge(p, pal, boxr, field::RADIUS, strong); }
        if c.sugg.as_ref().is_some_and(|s| s.fld == fld) { sugg_anchor = Some(Rect::new(x0, r.y - 1.0, fw, 32.0)); }
        y += 38.0;
    }
    y += 4.0;
    // the find bar (Ctrl+F)
    if c.find.is_some() {
        let fr = Rect::new(x, y, 260.0f32.min(w - 160.0).max(120.0), 32.0);
        let fl = field::Look { focused: look.focus == Some(Part::Find), high_contrast: look.high_contrast, ..field::Look::default() };
        let caret = look.caret_on && fl.focused;
        if let Some((ff, _)) = c.find.as_mut() { super::fieldstyle::draw(p, pal, fr, ff, fl, look.ring, caret); }
        c.parts.push((Part::Find, fr));
        let label = c.find_label();
        let lw = p.text(Face::Ui, m.text_small, fr.right() + 10.0, fr.cy(), &label, if label == "No results" { pal.danger } else { pal.muted }, 90.0);
        let mut bx = fr.right() + 10.0 + lw.max(60.0) + 8.0;
        for (part, icon) in [(Part::FindPrev, icons::UP), (Part::FindNext, icons::DOWN), (Part::FindClose, icons::CROSS)] {
            let br = Rect::new(bx, fr.y + 2.0, 28.0, 28.0);
            if hot(part) { p.rbox(br, m.radius, pal.hover); }
            p.icon(icon, 12.0, br.cx(), br.cy(), pal.text);
            c.parts.push((part, br));
            bx += 32.0;
        }
        y += 38.0;
    }
    // the foot: Send, Attach, the note; the attachments over it
    let atts = compose::attachment_rows();
    let foot_h = button::HEIGHT + 24.0;
    let att_h = if atts.is_empty() { 0.0 } else { 34.0 };
    let body_bottom = area.bottom() - foot_h - att_h - 8.0;
    let body_r = Rect::new(x, y, w, (body_bottom - y).max(60.0));
    let body_on = look.focus == Some(Part::Body);
    let strong = super::fieldstyle::strong(look.ring, look.high_contrast);
    if body_on { super::fieldstyle::before(p, pal, body_r, m.radius, strong); }
    p.frame(body_r, m.radius, pal.pane, pal.line);
    if body_on { super::fieldstyle::edge(p, pal, body_r, m.radius, strong); }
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
    // the schedule arrow joined to Send (Bulwark's split Send button)
    let dr = Rect::new(sr.right() + 1.0, ay, 28.0, button::HEIGHT);
    button::draw(p, pal, dr, "", button::Kind::Primary, lk(Part::Schedule));
    p.icon(icons::CLOCK, 13.0, dr.cx(), dr.cy(), pal.on_accent);
    c.parts.push((Part::Schedule, dr));
    let aw = button::width(p, "Attach", button::Kind::Secondary);
    let ar = Rect::new(dr.right() + 8.0, ay, aw, button::HEIGHT);
    button::draw(p, pal, ar, "Attach", button::Kind::Secondary, lk(Part::Attach));
    c.parts.push((Part::Attach, ar));
    let fw = button::width(p, "From Files", button::Kind::Secondary);
    let ar = Rect::new(ar.right() + 8.0, ay, fw, button::HEIGHT);
    button::draw(p, pal, ar, "From Files", button::Kind::Secondary, lk(Part::FromFiles));
    c.parts.push((Part::FromFiles, ar));
    if !c.note.is_empty() {
        let ink = if c.note_error { pal.danger } else { pal.muted };
        p.text(Face::Ui, m.text_small, ar.right() + 14.0, ar.cy(), &c.note, ink, (x + w - ar.right() - 14.0).max(0.0));
    }
    // the suggestions, over the body
    if let (Some(anchor), Some(s)) = (sugg_anchor, c.sugg.clone()) {
        let hl = c.highlight();
        let row_h = 40.0;
        let lr = Rect::new(anchor.x, anchor.bottom() + 2.0, anchor.w.min(420.0), row_h * s.list.len() as f32 + 8.0);
        p.shadow(lr, 8.0, pal.dark);
        p.frame(lr, m.radius, pal.popup, pal.popup_line);
        for (i, x) in s.list.iter().enumerate() {
            let row = crate::chips::suggestion_row(x);
            let rr = Rect::new(lr.x + 4.0, lr.y + 4.0 + i as f32 * row_h, lr.w - 8.0, row_h);
            if i as i32 == hl || hot(Part::Sugg(i as u16)) { p.rbox(rr, m.radius, pal.hover); }
            let icon_x = rr.x + 16.0;
            p.icon(if row.group { icons::PEOPLE } else { icons::USER }, 14.0, icon_x, rr.cy(), pal.muted);
            if row.detail.is_empty() {
                p.text(Face::Ui, m.text, rr.x + 34.0, rr.cy(), &row.name, pal.text, rr.w - 40.0);
            } else {
                p.text(Face::Ui, m.text, rr.x + 34.0, rr.y + 13.0, &row.name, pal.text, rr.w - 40.0);
                p.text(Face::Ui, m.text_small, rr.x + 34.0, rr.y + 29.0, &row.detail, pal.muted, rr.w - 40.0);
            }
            c.parts.push((Part::Sugg(i as u16), rr));
        }
    }
    // the keyboard's place on the buttons
    if look.ring {
        if let Some(r) = look.focus.filter(|f| !matches!(f, Part::Field(_) | Part::Body | Part::Find)).and_then(|f| c.rect(f)) {
            mdshared_ui::focus::draw_ring(p, pal, r, m.radius);
        }
    }
    caret.map(|r| Rect::new(r.x + inner.x, r.y + inner.y, r.w, r.h)).filter(|_| focused)
}

/// Draws the fields' and the body's edit menus (last, over everything).
pub fn draw_menus(p: &mut Painter, pal: &Palette, window: Rect, c: &mut Composer) {
    for (_, i) in c.fields.iter_mut() { i.draw_menu(p, pal, window); }
    if let Some((_, i)) = c.find.as_mut() { i.draw_menu(p, pal, window); }
    c.body.draw_menu(p, pal, window);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opening(to: &str, cc: &str, subject: &str) -> compose::Opening {
        compose::Opening { to: to.into(), cc: cc.into(), subject: subject.into(), ..Default::default() }
    }

    fn src() -> Sources {
        Sources {
            contacts: vec![("Ada Fernwood".into(), "ada@example.com".into()), ("Delia Marsh".into(), "delia@example.org".into())],
            groups: vec![],
            recent: vec![("".into(), "adam@other.test".into())],
        }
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
        assert_eq!(c.chips(Fld::To).len(), 1);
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

    fn typed(c: &mut Composer, f: Fld, t: &str, s: &Sources) {
        c.fields[f as usize].0.field_mut().set_text(t);
        c.recip_edited(f, Some(s));
    }

    #[test]
    fn typing_suggests_and_a_pick_becomes_a_chip() {
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let s = src();
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        typed(&mut c, Fld::To, "ad", &s);
        let list = c.sugg.as_ref().map(|x| x.list.len()).unwrap_or(0);
        assert_eq!(list, 2, "the contact and the recent address");
        assert_eq!(c.highlight(), 0);
        c.step_sugg(true);
        assert_eq!(c.highlight(), 1);
        c.step_sugg(true);
        assert_eq!(c.highlight(), 0, "wraps");
        assert!(c.take_sugg(0, Some(&s)));
        assert_eq!(c.input(Fld::To), "");
        assert_eq!(c.chips(Fld::To)[0].label, "Ada Fernwood");
        // already a chip: not offered again
        typed(&mut c, Fld::To, "ada", &s);
        let left: Vec<String> = c.sugg.as_ref().map(|x| x.list.iter().map(|y| y.email.clone()).collect()).unwrap_or_default();
        assert_eq!(left, vec!["adam@other.test".to_string()]);
    }

    #[test]
    fn a_comma_commits_and_backspace_selects_then_removes() {
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let s = src();
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        typed(&mut c, Fld::To, "x@example.com,", &s);
        typed(&mut c, Fld::To, "y@example.com;", &s);
        assert_eq!(c.chips(Fld::To).len(), 2);
        assert!(c.backspace(Fld::To));
        assert!(c.chips(Fld::To)[1].selected);
        assert!(c.backspace(Fld::To));
        assert_eq!(c.chips(Fld::To).len(), 1);
        typed(&mut c, Fld::To, "a@b.com c@d.com", &s);
        assert_eq!(c.chips(Fld::To).len(), 3, "a pasted list");
    }

    #[test]
    fn typed_text_goes_out_committed_and_blur_keeps_partial_text() {
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let s = src();
        let mut c = Composer::new("New message", "", &opening("ada@example.com", "", ""));
        typed(&mut c, Fld::To, "de", &s);
        assert_eq!(c.form().typed[0], "de");
        assert!(c.saved_form().to.contains("de"));
        c.blur(Fld::To);
        assert_eq!(c.input(Fld::To), "de", "partial text with suggestions open stays");
        typed(&mut c, Fld::To, "zed@example.net", &s);
        c.blur(Fld::To);
        assert_eq!(c.chips(Fld::To).len(), 2);
    }

    #[test]
    fn external_recipients_are_marked() {
        crate::rte::set_doc(crate::rte::model::Doc::default());
        let mut c = Composer::new("New message", "", &opening("a@example.com, b@other.test", "", ""));
        c.own_domains = vec!["example.com".into()];
        let ch = c.chips(Fld::To);
        assert!(!c.external(&ch[0]));
        assert!(c.external(&ch[1]));
    }

    #[test]
    fn find_counts_matches() {
        crate::rte::set_doc(crate::rte::model::Doc::from_text("one two one three one"));
        let mut c = Composer::new("New message", "", &opening("", "", ""));
        c.open_find();
        assert_eq!(c.find_label(), "");
        c.find.as_mut().unwrap().0.field_mut().set_text("one");
        c.find_edited();
        assert_eq!(c.find_label(), "1 of 3");
        c.find_step(true);
        assert_eq!(c.find_label(), "2 of 3");
        c.find.as_mut().unwrap().0.field_mut().set_text("zzz");
        c.find_edited();
        assert_eq!(c.find_label(), "No results");
        c.close_find();
        assert!(c.find.is_none());
    }
}
