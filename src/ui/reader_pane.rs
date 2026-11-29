//! The reader pane, read-only (U4b; the HTML view, the actions and the banners come in U5): the
//! open message's header (subject, sender, To, Cc, date), its body as plain text in the
//! toolkit's `seltext` inside a `scrollarea`, and its attachments listed (name, size, a glyph
//! for the kind; not openable yet). An HTML message shows its text part, or the text stripped
//! from its HTML, under a note that the HTML view comes in U5.
//!
//! Two safety rules of the old reader are kept here (PLAN.md, "What U2/U3 must rebuild"):
//! * the open-sequence guard (OLD msgload.rs OPEN_SEQ): every open takes the next number, and a
//!   load that lands for an earlier open, or for a message that is no longer the one open, is
//!   dropped, so a slow fetch never shows one message under another's header;
//! * the mark-as-read delay (OLD msgload.rs mark_read, Bulwark markAsReadDelay): 0 marks the
//!   message read at once, N ms marks it only if it is still the one open after N ms, -1 never;
//!   a message that was read already is not marked again.
use super::icons;
use super::list::draw_tile;
use super::metrics::{Colours, Metrics};
use mdshared_ui::gfx::{Face, Line, Painter, Rect, Rgb};
use mdshared_ui::scrollarea::ScrollArea;
use mdshared_ui::seltext::{self, SelectableText};
use serde_json::Value;
use std::time::{Duration, Instant};

// ---------------- the open-sequence guard ----------------

/// Which open is the current one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpenGuard {
    seq: u64,
    current: Option<String>,
}

impl OpenGuard {
    /// Message `id` is being opened: its number, which the load must bring back.
    pub fn begin(&mut self, id: &str) -> u64 {
        self.seq += 1;
        self.current = Some(id.to_string());
        self.seq
    }

    /// Whether a load for open `seq` of message `id` may be shown: it is the last open and that
    /// message is still the one open.
    pub fn accepts(&self, seq: u64, id: &str) -> bool {
        self.seq == seq && self.current.as_deref() == Some(id)
    }

    /// Nothing is open now (another list, a selection of several, sign-out): every load still
    /// on its way is dropped.
    pub fn close(&mut self) {
        self.seq += 1;
        self.current = None;
    }

    pub fn current(&self) -> Option<&str> { self.current.as_deref() }

    /// Whether `id` is the message open.
    pub fn is_open(&self, id: &str) -> bool { self.current.as_deref() == Some(id) }
}

// ---------------- mark as read ----------------

/// When an opened message is marked read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkRead {
    Now,
    /// After this long, if it is still the one open.
    After(Duration),
    Never,
}

/// The rule for a message opened with the setting at `delay_ms` (Bulwark markAsReadDelay: 0 at
/// once, N ms, -1 never) that was unread (`unseen`) when it was opened.
pub fn mark_plan(delay_ms: i64, unseen: bool) -> MarkRead {
    match delay_ms {
        _ if !unseen => MarkRead::Never,
        d if d < 0 => MarkRead::Never,
        0 => MarkRead::Now,
        d => MarkRead::After(Duration::from_millis(d as u64)),
    }
}

/// A delayed mark waiting for its timer: the message it is for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PendingMark(pub Option<String>);

impl PendingMark {
    pub fn arm(&mut self, id: &str) { self.0 = Some(id.to_string()); }

    /// The timer fired: the message to mark, when it is still the one open.
    pub fn fired(&mut self, guard: &OpenGuard) -> Option<String> {
        self.0.take().filter(|id| guard.is_open(id))
    }
}

// ---------------- what is shown ----------------

/// The header of the open message.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Head {
    pub from: String,
    pub email: String,
    pub initials: String,
    pub to: String,
    pub cc: String,
    pub date: String,
    pub subject: String,
    pub flagged: bool,
}

fn names(m: &Value, k: &str, me: &[String]) -> String {
    m[k].as_array().map(|a| a.iter().map(|x| {
        let e = x["email"].as_str().unwrap_or("");
        if !e.is_empty() && me.iter().any(|x| x.eq_ignore_ascii_case(e)) { "me".to_string() } else { x["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(e).to_string() }
    }).collect::<Vec<_>>().join(", ")).unwrap_or_default()
}

/// The header of message `m`; `me` are the user's own addresses (shown as "me").
pub fn head_of(m: &Value, me: &[String]) -> Head {
    let from = crate::mail::sender(m);
    Head {
        email: m["from"][0]["email"].as_str().unwrap_or("").to_string(),
        initials: initials(&from),
        from,
        to: names(m, "to", me),
        cc: names(m, "cc", me),
        date: crate::mail::parse_time(&m["receivedAt"]).map(|t| t.format("%a %d %b %Y, %H:%M").to_string()).unwrap_or_default(),
        subject: m["subject"].as_str().filter(|s| !s.is_empty()).unwrap_or("(no subject)").to_string(),
        flagged: m["keywords"]["$flagged"].as_bool() == Some(true),
    }
}

/// An avatar's letters: the first letters of the first two words, else two of one.
pub fn initials(name: &str) -> String {
    let words: Vec<char> = name.split_whitespace().filter_map(|w| w.chars().find(|c| c.is_alphanumeric())).take(2).collect();
    if words.len() == 2 { words.iter().flat_map(|c| c.to_uppercase()).collect() } else { crate::app::initials(name) }
}

/// The kind of an attachment, for its glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttKind { Pdf, Sheet, Image, Archive, Doc }

impl AttKind {
    pub fn of(name: &str, mime: &str) -> AttKind {
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        if mime == "application/pdf" || ext == "pdf" { AttKind::Pdf }
        else if mime.starts_with("image/") { AttKind::Image }
        else if mime.contains("spreadsheet") || mime.contains("excel") || ["xlsx", "xls", "csv", "ods"].contains(&ext.as_str()) { AttKind::Sheet }
        else if mime.contains("zip") || mime.contains("compressed") || ["zip", "7z", "rar", "gz", "tar"].contains(&ext.as_str()) { AttKind::Archive }
        else { AttKind::Doc }
    }

    fn icon(self) -> &'static str {
        match self { AttKind::Pdf => icons::PDF, AttKind::Sheet => icons::SHEET, AttKind::Image => icons::IMAGE, AttKind::Archive => icons::ZIP, AttKind::Doc => icons::DOC }
    }

    fn colour(self) -> Rgb {
        match self { AttKind::Pdf => [0xc4, 0x31, 0x4b], AttKind::Sheet => [0x49, 0x82, 0x05], AttKind::Image => [0x0f, 0x6c, 0xbd], AttKind::Archive => [0x98, 0x6f, 0x0b], AttKind::Doc => [0x60, 0x60, 0x60] }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AttRow {
    pub name: String,
    pub size: String,
    pub bytes: u64,
    pub kind: AttKind,
}

/// The attachments the reader lists (inline pictures left out when `hide_inline`).
pub fn atts_of(m: &Value, hide_inline: bool) -> Vec<AttRow> {
    m["attachments"].as_array().map(|a| a.iter().filter(|x| !(hide_inline && crate::mail::is_inline_image(x))).map(|x| {
        let name = x["name"].as_str().filter(|n| !n.is_empty()).unwrap_or("attachment").to_string();
        let bytes = x["size"].as_u64().unwrap_or(0);
        AttRow { kind: AttKind::of(&name, x["type"].as_str().unwrap_or("")), size: crate::human_size(bytes), bytes, name }
    }).collect()).unwrap_or_default()
}

/// The text the reader shows for message `m`, and whether it came from HTML: its plain-text
/// parts when it has them (the text body that is `text/plain`), else the text of its HTML.
pub fn body_of(m: &Value) -> (String, bool) {
    let parts = |key: &str, ty: Option<&str>| -> Vec<String> {
        m[key].as_array().map(|a| a.iter().filter(|p| ty.is_none_or(|t| p["type"] == t)).filter_map(|p| {
            m["bodyValues"][p["partId"].as_str()?]["value"].as_str().map(String::from)
        }).collect()).unwrap_or_default()
    };
    let plain = parts("textBody", Some("text/plain"));
    if !plain.is_empty() { return (plain.join("\n"), false); }
    let html = parts("htmlBody", Some("text/html"));
    let html = if html.is_empty() { parts("textBody", Some("text/html")) } else { html };
    if !html.is_empty() { return (crate::html_to_text(&html.join("\n")), true); }
    (m["preview"].as_str().unwrap_or("").to_string(), false)
}

/// What the pane shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    /// Nothing open.
    Empty,
    /// Several messages selected.
    Many(usize),
    /// A message is opening: its header from the list, the body still coming.
    Loading,
    Ready,
    Failed(String),
}

/// The toolbar's buttons, in order. Only Back (the pane off), Newer and Older work in U4b.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool { Back, Reply, ReplyAll, Forward, Archive, Delete, Spam, Move, Tag, Unread, Star, Newer, Older, More }

impl Tool {
    fn icon(self) -> &'static str {
        match self {
            Tool::Back => icons::BACK, Tool::Reply => icons::REPLY, Tool::ReplyAll => icons::REPLY_ALL, Tool::Forward => icons::FWD,
            Tool::Archive => icons::ARCHIVE, Tool::Delete => icons::DELETE, Tool::Spam => icons::SPAM, Tool::Move => icons::MOVE_TO,
            Tool::Tag => icons::TAG, Tool::Unread => icons::UNREAD, Tool::Star => icons::STAR, Tool::Newer => icons::UP,
            Tool::Older => icons::DOWN, Tool::More => icons::MORE,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::Back => "Back", Tool::Reply => "Reply", Tool::ReplyAll => "Reply all", Tool::Forward => "Forward", Tool::Archive => "Archive",
            Tool::Delete => "Delete", Tool::Spam => "Report spam", Tool::Move => "Move", Tool::Tag => "Tag", Tool::Unread => "Mark as unread",
            Tool::Star => "Star", Tool::Newer => "Newer", Tool::Older => "Older", Tool::More => "More actions",
        }
    }

    /// Whether it works in this read-only reader.
    pub fn works(self) -> bool { matches!(self, Tool::Back | Tool::Newer | Tool::Older) }

    /// The label drawn beside the icon (the mockups label Reply and Move).
    fn shown_label(self) -> Option<&'static str> {
        match self { Tool::Back => Some("Back"), Tool::Reply => Some("Reply"), Tool::Move => Some("Move"), _ => None }
    }
}

/// Where the toolbar goes (Settings > Toolbar position).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarAt { Top, BelowSubject }

impl ToolbarAt {
    pub fn from_setting(v: &str) -> ToolbarAt { if v == "below-subject" { ToolbarAt::BelowSubject } else { ToolbarAt::Top } }
    pub fn setting(self) -> &'static str { match self { ToolbarAt::Top => "top", ToolbarAt::BelowSubject => "below-subject" } }
}

/// Where the parts went in the last frame drawn (events hit-test against it).
#[derive(Clone, Debug, Default)]
struct Geo {
    tools: Vec<(Tool, Rect)>,
    /// The scrolled view, on screen.
    view: Rect,
    /// The body's paragraph, in content px.
    body: Rect,
    lines: Vec<Line>,
    /// The width and text the lines were made for (a long body is laid out once, not every
    /// frame: the toolkit caches the shaping, but the lines' stops are one per char).
    lines_for: Option<(u32, usize)>,
}

pub struct Reader {
    pub guard: OpenGuard,
    pub mark: PendingMark,
    pub shown: Shown,
    pub head: Option<Head>,
    pub atts: Vec<AttRow>,
    pub from_html: bool,
    pub body: SelectableText,
    pub scroll: ScrollArea,
    geo: Geo,
    /// The body text was set and has not been laid out yet.
    fresh: bool,
    /// How long the last new body took to lay out, and the last frame of the pane, ms.
    pub layout_ms: Option<f64>,
    pub draw_ms: Option<f64>,
    pub hover: Option<Tool>,
    pub selecting: bool,
}

impl Default for Reader {
    fn default() -> Reader { Reader::new() }
}

impl Reader {
    pub fn new() -> Reader {
        Reader {
            guard: OpenGuard::default(),
            mark: PendingMark::default(),
            shown: Shown::Empty,
            head: None,
            atts: Vec::new(),
            from_html: false,
            body: SelectableText::new(),
            scroll: ScrollArea::new(),
            geo: Geo::default(),
            fresh: false,
            layout_ms: None,
            draw_ms: None,
            hover: None,
            selecting: false,
        }
    }

    /// Nothing open (or `n` messages selected).
    pub fn clear(&mut self, many: usize) {
        self.guard.close();
        self.mark = PendingMark::default();
        self.shown = if many > 1 { Shown::Many(many) } else { Shown::Empty };
        self.head = None;
        self.atts.clear();
        self.from_html = false;
        self.body.set_text("");
        self.geo.lines_for = None;
        self.scroll.set_offset((0.0, 0.0));
    }

    /// Message `id` is opening; `listed` is the list's copy (the header shows at once). Answers
    /// the open's number for the load to bring back.
    pub fn opening(&mut self, id: &str, listed: Option<&Value>, me: &[String]) -> u64 {
        let seq = self.guard.begin(id);
        self.mark = PendingMark::default();
        self.head = listed.map(|m| head_of(m, me));
        self.atts.clear();
        self.from_html = false;
        self.body.set_text("");
        self.geo.lines_for = None;
        self.shown = Shown::Loading;
        self.scroll.set_offset((0.0, 0.0));
        seq
    }

    /// The load for open `seq` of `id` landed. False: it is not the current open (dropped).
    pub fn landed(&mut self, seq: u64, id: &str, res: Result<&Value, String>, me: &[String], hide_inline: bool) -> bool {
        if !self.guard.accepts(seq, id) { return false; }
        match res {
            Ok(m) => {
                self.head = Some(head_of(m, me));
                self.atts = atts_of(m, hide_inline);
                let (text, html) = body_of(m);
                self.from_html = html;
                self.body.set_text(&text);
                self.geo.lines_for = None;
                self.fresh = true;
                self.shown = Shown::Ready;
            }
            Err(e) => {
                self.shown = Shown::Failed(e);
                self.atts.clear();
                self.body.set_text("");
            }
        }
        true
    }

    /// The open message's body is loaded and shown.
    pub fn is_ready(&self) -> bool { matches!(self.shown, Shown::Ready) }

    pub fn is_empty(&self) -> bool { matches!(self.shown, Shown::Empty | Shown::Many(_)) }

    /// The toolbar button at a point.
    pub fn tool_at(&self, x: f32, y: f32) -> Option<Tool> {
        self.geo.tools.iter().find(|(_, r)| r.contains(x, y)).map(|(t, _)| *t)
    }

    pub fn tool_rect(&self, t: Tool) -> Option<Rect> { self.geo.tools.iter().find(|(x, _)| *x == t).map(|(_, r)| *r) }

    pub fn view(&self) -> Rect { self.geo.view }

    /// A point on screen in the body's own px, when it is over the scrolled view.
    fn in_body(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let (cx, cy) = self.scroll.to_content(self.geo.view, x, y)?;
        Some((cx as f32 - self.geo.body.x, cy as f32 - self.geo.body.y))
    }

    /// A press in the view: starts a selection in the body. True when it was the body's.
    pub fn press(&mut self, x: f32, y: f32, mods: mdshared_ui::keys::Mods, clicks: u32) -> bool {
        if self.shown != Shown::Ready || self.geo.lines.is_empty() { return false; }
        let Some((bx, by)) = self.in_body(x, y) else { return false };
        self.body.press(&self.geo.lines, bx, by, mods, clicks.min(3) as u8);
        self.selecting = true;
        true
    }

    pub fn drag(&mut self, x: f32, y: f32) -> bool {
        if !self.selecting { return false; }
        let Some((cx, cy)) = self.scroll.viewport().to_content_clamped(self.geo.view, x, y) else { return false };
        let (bx, by) = (cx as f32 - self.geo.body.x, cy as f32 - self.geo.body.y);
        self.body.drag(&self.geo.lines, bx, by);
        true
    }

    pub fn release(&mut self) -> bool {
        let was = self.selecting;
        self.selecting = false;
        self.body.release();
        was
    }

    pub fn wheel(&mut self, dx: f32, dy: f32) -> bool { self.scroll.wheel(f64::from(dx), f64::from(dy), false) }
}

/// Clamps a point to a view and turns it into content px (a drag past the view's edge keeps
/// selecting along it).
trait Clamped {
    fn to_content_clamped(&self, area: Rect, x: f32, y: f32) -> Option<(f64, f64)>;
}

impl Clamped for mdshared_ui::viewport::Viewport {
    fn to_content_clamped(&self, area: Rect, x: f32, y: f32) -> Option<(f64, f64)> {
        if area.w <= 0.0 || area.h <= 0.0 { return None; }
        let x = x.clamp(area.x, area.right() - 0.5);
        let y = y.clamp(area.y, area.bottom() - 0.5);
        self.to_content(area, x, y)
    }
}

// ---------------- drawing ----------------

/// How the pane is drawn just now.
pub struct Look {
    pub toolbar: ToolbarAt,
    /// The pane is off and the message took the list's place: a Back button leads the toolbar.
    pub back: bool,
    pub focused: bool,
    pub pointer_in: bool,
    pub high_contrast: bool,
}

const TOOLS: [Tool; 13] = [Tool::Reply, Tool::ReplyAll, Tool::Forward, Tool::Archive, Tool::Delete, Tool::Spam, Tool::Move, Tool::Tag, Tool::Unread, Tool::Star, Tool::Newer, Tool::Older, Tool::More];

/// Lays the toolbar out in `bar`: the buttons from the left, Newer, Older and More at the right.
fn toolbar(p: &mut Painter, m: &Metrics, bar: Rect, back: bool) -> Vec<(Tool, Rect)> {
    let mut out = Vec::new();
    let btn = 32.0;
    let y = bar.cy() - btn / 2.0;
    let mut x = bar.x + 12.0;
    let width = |p: &mut Painter, t: Tool| match t.shown_label() {
        Some(l) => 34.0 + p.measure(Face::Ui, m.text, l),
        None => btn,
    };
    let tools: Vec<Tool> = back.then_some(Tool::Back).into_iter().chain(TOOLS.iter().copied().take(10)).collect();
    for t in tools {
        let w = width(p, t);
        if matches!(t, Tool::Reply | Tool::Archive | Tool::Move) && x > bar.x + 12.0 { x += 9.0; }
        out.push((t, Rect::new(x, y, w, btn)));
        x += w + 2.0;
    }
    let mut rx = bar.right() - 12.0;
    for t in [Tool::More, Tool::Older, Tool::Newer] {
        rx -= btn;
        out.push((t, Rect::new(rx, y, btn, btn)));
        rx -= 2.0;
    }
    // what does not fit before the right group is left out (a narrow pane)
    out.retain(|(t, r)| matches!(t, Tool::Newer | Tool::Older | Tool::More) || r.right() <= rx - 4.0);
    out
}

fn draw_tools(p: &mut Painter, cols: &Colours, m: &Metrics, tools: &[(Tool, Rect)], hover: Option<Tool>) {
    let pal = cols.pal;
    for (t, r) in tools {
        let ink = if t.works() { pal.text } else { pal.faint };
        if t.works() && hover == Some(*t) { p.rbox(*r, m.radius, pal.hover); }
        match t.shown_label() {
            Some(l) => {
                p.icon(t.icon(), m.icon, r.x + 16.0, r.cy(), ink);
                p.text(Face::Ui, m.text, r.x + 28.0, r.cy(), l, ink, r.w - 30.0);
            }
            None => p.icon(t.icon(), m.icon, r.cx(), r.cy(), ink),
        }
    }
}

/// Draws the pane in `area`.
pub fn draw(p: &mut Painter, cols: &Colours, m: &Metrics, area: Rect, rd: &mut Reader, look: &Look) {
    let t0 = Instant::now();
    let fresh = rd.fresh;
    draw_pane(p, cols, m, area, rd, look);
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    rd.draw_ms = Some(ms);
    // a new body's first frame: shaping, its lines and the paint (the long-mail timing)
    if fresh && !rd.fresh { rd.layout_ms = Some(ms); }
}

fn draw_pane(p: &mut Painter, cols: &Colours, m: &Metrics, area: Rect, rd: &mut Reader, look: &Look) {
    let pal = cols.pal;
    let clip = p.clip(area);
    p.fill(area, pal.page);
    let centre = |p: &mut Painter, lines: &[(&str, Face, Rgb)]| {
        let mut y = area.cy() - (lines.len() as f32 - 1.0) * 11.0;
        for (t, face, c) in lines {
            p.text_center(*face, m.text, Rect::new(area.x + 12.0, y - 10.0, (area.w - 24.0).max(0.0), 20.0), t, *c);
            y += 22.0;
        }
    };
    match rd.shown.clone() {
        Shown::Empty => {
            rd.geo = Geo::default();
            centre(p, &[("Nothing open", Face::Semibold, pal.muted), ("Select a message to read it.", Face::Ui, pal.faint)]);
            p.restore(clip);
            return;
        }
        Shown::Many(n) => {
            rd.geo = Geo::default();
            let t = format!("{n} messages selected");
            centre(p, &[(&t, Face::Semibold, pal.text), ("Actions on a selection come with U5.", Face::Ui, pal.muted)]);
            p.restore(clip);
            return;
        }
        _ => {}
    }
    // the toolbar on top, or under the subject
    let top = look.toolbar == ToolbarAt::Top;
    let mut view = area;
    if top {
        let bar = Rect::new(area.x, area.y, area.w, m.toolbar_h);
        rd.geo.tools = toolbar(p, m, bar, look.back);
        draw_tools(p, cols, m, &rd.geo.tools, rd.hover);
        p.fill(Rect::new(area.x, bar.bottom() - 1.0, area.w, 1.0), pal.line);
        view = Rect::new(area.x, bar.bottom(), area.w, (area.h - m.toolbar_h).max(0.0));
    }
    rd.geo.view = view;
    // the content, in its own px: subject, (toolbar), sender, note, body, attachments
    let w = view.w;
    let pad = 24.0;
    let mut y = 16.0;
    let subject_y = y;
    y += 34.0;
    let bar_y = y;
    if !top { y += m.toolbar_h + 4.0; }
    let from_y = y;
    let head = rd.head.clone().unwrap_or_default();
    let mut lines_h: f32 = 20.0 + 18.0;
    if !head.cc.is_empty() { lines_h += 18.0; }
    y += lines_h.max(m.reader_avatar) + 16.0;
    let note_y = y;
    if rd.from_html && rd.shown == Shown::Ready { y += 40.0; }
    let body_x = m.body_x.min((w / 4.0).max(pad));
    let body_w = (w - body_x - pad).max(40.0);
    let body_y = y;
    let face = Face::Ui;
    let body_h = match rd.shown {
        Shown::Ready if !rd.body.text().is_empty() => {
            rd.fresh = false;
            p.paragraph_height(face, m.text_body, body_w, rd.body.text())
        }
        _ => 22.0,
    };
    y += body_h + 20.0;
    let att_y = y;
    let cols_n = (((w - body_x - pad) + 12.0) / (m.att_w + 12.0)).floor().max(1.0) as usize;
    if !rd.atts.is_empty() {
        let rows = rd.atts.len().div_ceil(cols_n);
        y += 30.0 + rows as f32 * (m.att_h + 10.0);
    }
    let content_h = y + 16.0;
    rd.scroll.set_view((f64::from(view.w), f64::from(view.h)));
    rd.scroll.set_content((f64::from(view.w), f64::from(content_h)));
    rd.geo.body = Rect::new(body_x, body_y, body_w, body_h);

    let s = rd.scroll.scrolled(p, view);
    // subject (one line, elided) and the flag
    let star_w = if head.flagged { 28.0 } else { 0.0 };
    p.text(Face::Semibold, m.text_subject, pad, subject_y + 14.0, &head.subject, pal.text, w - 2.0 * pad - star_w);
    if head.flagged { p.icon(icons::STAR, 16.0, w - pad - 10.0, subject_y + 14.0, [0xc2, 0x8a, 0x00]); }
    if !top {
        let (ox, oy) = rd.scroll.offset();
        let bar = Rect::new(0.0, bar_y, w, m.toolbar_h);
        let tools = toolbar(p, m, bar, look.back);
        draw_tools(p, cols, m, &tools, rd.hover);
        // on screen for the hits
        rd.geo.tools = tools.into_iter().map(|(t, r)| (t, Rect::new(r.x + view.x - ox as f32, r.y + view.y - oy as f32, r.w, r.h))).collect();
    }
    // the sender's row
    let av = Rect::new(pad, from_y, m.reader_avatar, m.reader_avatar);
    draw_tile(p, cols, av, &head.from, &head.initials);
    let tx = body_x;
    let date_w = p.measure(Face::Ui, m.text_small, &head.date);
    let tw = (w - tx - pad - date_w - 12.0).max(40.0);
    let nw = p.text(Face::Semibold, m.text, tx, from_y + 10.0, &head.from, pal.text, tw);
    if !head.email.is_empty() && head.email != head.from {
        p.text(Face::Ui, m.text_small, tx + nw + 8.0, from_y + 10.0, &format!("<{}>", head.email), pal.muted, tw - nw - 8.0);
    }
    p.text_right(Face::Ui, m.text_small, w - pad, from_y + 10.0, &head.date, pal.muted);
    if !head.to.is_empty() { p.text(Face::Ui, m.text_small, tx, from_y + 29.0, &format!("to {}", head.to), pal.muted, w - tx - pad); }
    if !head.cc.is_empty() { p.text(Face::Ui, m.text_small, tx, from_y + 47.0, &format!("cc {}", head.cc), pal.muted, w - tx - pad); }
    // the note over a message shown from its HTML
    if rd.from_html && rd.shown == Shown::Ready {
        let r = Rect::new(body_x, note_y, w - body_x - pad, 30.0);
        p.rbox(r, m.radius, pal.bar);
        p.icon(icons::INFO, 14.0, r.x + 16.0, r.cy(), pal.accent);
        p.text(Face::Ui, m.text_small, r.x + 30.0, r.cy(), "This message is HTML: its text is shown here. The HTML view comes in U5.", pal.muted, r.w - 38.0);
    }
    // the body
    let body_r = rd.geo.body;
    match &rd.shown {
        Shown::Ready => {
            if rd.body.text().is_empty() {
                p.text(Face::Ui, m.text, body_x, body_y + 10.0, "This message has no text.", pal.muted, body_w);
            } else {
                seltext::draw(p, &pal, body_r, face, m.text_body, &rd.body, look.focused);
                let key = (body_w.to_bits(), rd.body.text().len());
                if rd.geo.lines_for != Some(key) {
                    rd.geo.lines = seltext::lines(p, &pal, body_w, face, m.text_body, &rd.body);
                    rd.body.set_lines(&rd.geo.lines);
                    rd.geo.lines_for = Some(key);
                }
            }
        }
        Shown::Loading => { p.text(Face::Ui, m.text, body_x, body_y + 10.0, "Loading\u{2026}", pal.muted, body_w); }
        Shown::Failed(e) => { p.text(Face::Ui, m.text, body_x, body_y + 10.0, &format!("Could not load the message: {e}"), pal.danger, body_w); }
        _ => {}
    }
    // the attachments
    if !rd.atts.is_empty() {
        let total: u64 = rd.atts.iter().map(|a| a.bytes).sum();
        let n = rd.atts.len();
        p.icon(icons::CLIP, 14.0, body_x + 7.0, att_y + 10.0, pal.muted);
        let label = if n == 1 { "1 attachment".to_string() } else { format!("{n} attachments") };
        let lw = p.text(Face::Semibold, m.text, body_x + 20.0, att_y + 10.0, &label, pal.text, 200.0);
        p.text(Face::Ui, m.text_small, body_x + 28.0 + lw, att_y + 10.0, &crate::human_size(total), pal.muted, 120.0);
        for (i, a) in rd.atts.iter().enumerate() {
            let (c, r) = (i % cols_n, i / cols_n);
            let card = Rect::new(body_x + c as f32 * (m.att_w + 12.0), att_y + 30.0 + r as f32 * (m.att_h + 10.0), m.att_w, m.att_h);
            p.frame(card, m.radius + 2.0, pal.pane, pal.line);
            let tile = Rect::new(card.x + 10.0, card.cy() - 14.0, 28.0, 28.0);
            p.rbox(tile, 6.0, a.kind.colour());
            p.icon(a.kind.icon(), 16.0, tile.cx(), tile.cy(), [255, 255, 255]);
            p.text(Face::Ui, m.text, tile.right() + 10.0, card.cy() - 8.0, &a.name, pal.text, card.right() - tile.right() - 18.0);
            p.text(Face::Ui, m.text_small, tile.right() + 10.0, card.cy() + 9.0, &a.size, pal.muted, card.right() - tile.right() - 18.0);
        }
    }
    s.restore(p);
    p.restore(clip);
    mdshared_ui::scrollarea::draw_bars(p, &pal, view, &rd.scroll, look.pointer_in);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_late_load_never_shows_under_another_message() {
        let mut rd = Reader::new();
        let m1 = json!({"id": "1", "subject": "First", "from": [{"name": "Ada", "email": "ada@example.com"}], "textBody": [{"partId": "a", "type": "text/plain"}], "bodyValues": {"a": {"value": "one"}}});
        let m2 = json!({"id": "2", "subject": "Second", "from": [{"name": "Hana", "email": "hana@example.com"}], "textBody": [{"partId": "a", "type": "text/plain"}], "bodyValues": {"a": {"value": "two"}}});
        let s1 = rd.opening("1", Some(&m1), &[]);
        let s2 = rd.opening("2", Some(&m2), &[]);
        assert_eq!(rd.head.as_ref().map(|h| h.subject.as_str()), Some("Second"), "the header follows the open at once");
        // the first message's fetch lands after the second was opened: dropped
        assert!(!rd.landed(s1, "1", Ok(&m1), &[], true));
        assert_eq!(rd.shown, Shown::Loading);
        assert_eq!(rd.head.as_ref().unwrap().subject, "Second");
        assert!(rd.landed(s2, "2", Ok(&m2), &[], true));
        assert_eq!(rd.body.text(), "two");
        // the same message opened again: only the last open's load counts
        let s3 = rd.opening("2", Some(&m2), &[]);
        assert!(!rd.landed(s2, "2", Ok(&m2), &[], true), "an earlier open of the same message");
        assert!(rd.landed(s3, "2", Err("gone".into()), &[], true));
        assert_eq!(rd.shown, Shown::Failed("gone".into()));
        // closed (another folder): nothing lands
        let s4 = rd.opening("1", None, &[]);
        rd.clear(0);
        assert!(!rd.landed(s4, "1", Ok(&m1), &[], true));
        assert_eq!(rd.shown, Shown::Empty);
        rd.clear(3);
        assert_eq!(rd.shown, Shown::Many(3));
    }

    #[test]
    fn the_mark_as_read_delay_is_honoured() {
        assert_eq!(mark_plan(0, true), MarkRead::Now);
        assert_eq!(mark_plan(3000, true), MarkRead::After(Duration::from_secs(3)));
        assert_eq!(mark_plan(-1, true), MarkRead::Never);
        assert_eq!(mark_plan(0, false), MarkRead::Never, "a read message is not marked again");
        assert_eq!(mark_plan(5000, false), MarkRead::Never);
        // a delayed mark applies only to the message still open when its time comes
        let mut g = OpenGuard::default();
        let mut pm = PendingMark::default();
        g.begin("a");
        pm.arm("a");
        assert_eq!(pm.fired(&g), Some("a".into()));
        assert_eq!(pm.fired(&g), None, "spent");
        pm.arm("a");
        g.begin("b");
        assert_eq!(pm.fired(&g), None, "the user moved on before the delay ran out");
        pm.arm("b");
        g.close();
        assert_eq!(pm.fired(&g), None);
        // reopened meanwhile: still open, so marked
        g.begin("c");
        pm.arm("c");
        g.begin("d");
        g.begin("c");
        assert_eq!(pm.fired(&g), Some("c".into()));
    }

    #[test]
    fn html_mail_shows_its_text() {
        let plain = json!({"textBody": [{"partId": "1", "type": "text/plain"}], "htmlBody": [{"partId": "2", "type": "text/html"}],
            "bodyValues": {"1": {"value": "Plain words"}, "2": {"value": "<p>Rich words</p>"}}});
        assert_eq!(body_of(&plain), ("Plain words".into(), false), "the text part when there is one");
        let html = json!({"textBody": [{"partId": "2", "type": "text/html"}], "htmlBody": [{"partId": "2", "type": "text/html"}],
            "bodyValues": {"2": {"value": "<html><style>p{color:red}</style><p>Rich &amp; bold</p><p>Two</p></html>"}}});
        let (t, from_html) = body_of(&html);
        assert!(from_html);
        assert_eq!(t, "Rich & bold\nTwo");
        assert_eq!(body_of(&json!({"preview": "only this"})), ("only this".into(), false));
    }

    #[test]
    fn the_header_names_me_and_lists_the_files() {
        let m = json!({"from": [{"name": "Ada Fernwood", "email": "ada@example.com"}], "to": [{"name": "Robin", "email": "robin@example.com"}, {"name": "", "email": "basil@example.org"}],
            "cc": [{"name": "Delia Marsh", "email": "delia@example.org"}], "subject": "", "keywords": {"$flagged": true},
            "attachments": [{"name": "a.pdf", "type": "application/pdf", "size": 2048}, {"name": "p.png", "type": "image/png", "cid": "<x>", "size": 10}, {"name": "b.xlsx", "type": "", "size": 1}]});
        let h = head_of(&m, &["ROBIN@example.com".into()]);
        assert_eq!(h.to, "me, basil@example.org");
        assert_eq!(h.cc, "Delia Marsh");
        assert_eq!(h.subject, "(no subject)");
        assert_eq!(h.initials, "AF");
        assert!(h.flagged);
        let a = atts_of(&m, true);
        assert_eq!(a.iter().map(|a| (a.name.as_str(), a.kind)).collect::<Vec<_>>(), vec![("a.pdf", AttKind::Pdf), ("b.xlsx", AttKind::Sheet)], "the inline picture is left out");
        assert_eq!(atts_of(&m, false).len(), 3);
        assert_eq!(AttKind::of("x.zip", "application/zip"), AttKind::Archive);
        assert_eq!(ToolbarAt::from_setting("below-subject"), ToolbarAt::BelowSubject);
        assert_eq!(ToolbarAt::from_setting("anything"), ToolbarAt::Top);
    }
}
