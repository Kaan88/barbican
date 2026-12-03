//! Layout and paint the core's Markdown block tree with the toolkit's native rich text.
use super::*;
use ai::markdown::{self, Align, Block, Inline};
use mdshared_ui::gfx::Brush;
use parley_panel::{Alignment, AlignmentOptions, FontFamily, FontStyle, FontWeight, Layout, LayoutContext, LineHeight, StyleProperty};
use std::ops::Range;

thread_local! {
    static SHAPER: std::cell::RefCell<(parley_panel::FontContext, LayoutContext<Brush>)> =
        std::cell::RefCell::new((mdshared_text::shared_fonts(), LayoutContext::new()));
}

#[derive(Clone, Default)]
struct Style<'a> {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    href: Option<&'a str>,
}

#[derive(Default)]
struct Rich<'a> {
    text: String,
    spans: Vec<(Range<usize>, Style<'a>)>,
}

impl<'a> Rich<'a> {
    fn run(&mut self, text: &str, style: Style<'a>) {
        let start = self.text.len();
        self.text.push_str(text);
        self.spans.push((start..self.text.len(), style));
    }

    fn inlines(&mut self, content: &'a [Inline], style: Style<'a>) {
        for part in content {
            match part {
                Inline::Text(s) => self.run(s, style.clone()),
                Inline::Code(s) => self.run(s, Style { code: true, ..style.clone() }),
                Inline::Strong(children) => self.inlines(children, Style { bold: true, ..style.clone() }),
                Inline::Emph(children) => self.inlines(children, Style { italic: true, ..style.clone() }),
                Inline::Strike(children) => self.inlines(children, Style { strike: true, ..style.clone() }),
                Inline::Link { href, content } => self.inlines(content, Style { href: Some(href), ..style.clone() }),
                Inline::Image { alt, href } => self.run(&format!("[img] {alt}"), Style { href: Some(href), ..style.clone() }),
                Inline::Break => self.run("\n", style.clone()),
            }
        }
    }

    fn shape(self, scale: f32, font: Font, width: Option<f32>, align: Alignment, accent: Rgb) -> Text {
        let rgb = |c: Rgb| [c[0], c[1], c[2], 0];
        let layout = SHAPER.with_borrow_mut(|(fonts, cx)| {
            let mut b = cx.ranged_builder(fonts, &self.text, scale, true);
            let family = if font.mono { crate::rte::layout::MONO_FONT } else { crate::rte::layout::BODY_FONT };
            b.push_default(StyleProperty::FontFamily(FontFamily::named(family)));
            b.push_default(StyleProperty::FontSize(font.size));
            b.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(1.4)));
            b.push_default(StyleProperty::Brush(rgb(font.ink)));
            if font.bold { b.push_default(StyleProperty::FontWeight(FontWeight::SEMI_BOLD)); }
            for (range, style) in &self.spans {
                if style.bold { b.push(StyleProperty::FontWeight(FontWeight::BOLD), range.clone()); }
                if style.italic { b.push(StyleProperty::FontStyle(FontStyle::Italic), range.clone()); }
                if style.strike { b.push(StyleProperty::Strikethrough(true), range.clone()); }
                if style.code { b.push(StyleProperty::FontFamily(FontFamily::named(crate::rte::layout::MONO_FONT)), range.clone()); }
                if style.href.is_some() {
                    b.push(StyleProperty::Brush(rgb(accent)), range.clone());
                    b.push(StyleProperty::Underline(true), range.clone());
                }
            }
            let mut layout = b.build(&self.text);
            layout.break_all_lines(width.map(|w| w.max(1.0) * scale));
            layout.align(align, AlignmentOptions::default());
            layout
        });
        let links = self.spans.into_iter().filter_map(|(range, style)| Some((range, style.href?.to_owned()))).collect();
        Text { layout, text: self.text, links }
    }
}

#[derive(Clone, Copy)]
struct Font {
    size: f32,
    ink: Rgb,
    bold: bool,
    mono: bool,
}

pub(super) struct Text {
    pub layout: Layout<Brush>,
    pub text: String,
    pub links: Vec<(Range<usize>, String)>,
}

pub(super) enum Shape {
    Text(Text),
    Fill(Rgb),
    Bubble,
    Frame { radius: f32, fill: Rgb, line: Rgb },
    Control { hit: Hit, label: String, kind: button::Kind, enabled: bool },
    Scroll { children: Vec<Item>, extent: f32, horizontal: bool },
}

pub(super) struct Item {
    pub rect: Rect,
    pub shape: Shape,
}

#[derive(Clone, Copy, Default)]
struct Prefix {
    bytes: usize,
    shapes: usize,
    height: f32,
    drafts: usize,
}

pub(super) struct Page {
    pub items: Vec<Item>,
    pub height: f32,
    prefix: Prefix,
    answer_len: usize,
}

impl Page {
    fn new() -> Self { Self { items: vec![], height: 0.0, prefix: Prefix::default(), answer_len: 0 } }

    fn push(&mut self, rect: Rect, shape: Shape) {
        self.items.push(Item { rect, shape });
        self.height = self.height.max(rect.bottom());
    }

    fn background(&mut self, rect: Rect, radius: f32, fill: Rgb, line: Rgb) {
        self.items.insert(0, Item { rect, shape: Shape::Frame { radius, fill, line } });
        self.height = self.height.max(rect.bottom());
    }

    fn control(&mut self, rect: Rect, hit: Hit, label: impl Into<String>, kind: button::Kind, enabled: bool) {
        self.push(rect, Shape::Control { hit, label: label.into(), kind, enabled });
    }
}

struct Flow<'a, 'p> {
    p: &'a mut Painter<'p>,
    pal: Palette,
    size: f32,
    row: usize,
    high_contrast: bool,
    draft_count: usize,
    reply: Option<&'a ReplyTarget>,
    draft_failure: Option<(usize, DraftAction, &'a str)>,
}

impl Flow<'_, '_> {
    fn font(&self, size: f32, ink: Rgb) -> Font { Font { size, ink, bold: false, mono: false } }

    fn text(&self, page: &mut Page, x: f32, y: f32, w: f32, content: &str, font: Font) {
        let mut rich = Rich::default();
        rich.run(content, Style::default());
        self.rich(page, x, y, Some(w), rich, font, Alignment::Start);
    }

    fn rich(&self, page: &mut Page, x: f32, y: f32, w: Option<f32>, rich: Rich<'_>, font: Font, align: Alignment) {
        let scale = self.p.scale;
        let text = rich.shape(scale, font, w, align, self.pal.accent);
        let height = (text.layout.height() / scale).ceil();
        let width = w.unwrap_or_else(|| (text.layout.full_width() / scale).ceil());
        page.push(Rect::new(x, y, width, height), Shape::Text(text));
    }

    fn prose(&self, page: &mut Page, x: f32, y: f32, w: f32, runs: &[Inline], font: Font, align: Alignment) {
        let mut rich = Rich::default();
        rich.inlines(runs, Style::default());
        self.rich(page, x, y, Some(w), rich, font, align);
    }

    fn blocks(&mut self, page: &mut Page, x: f32, mut y: f32, w: f32, blocks: &[Block]) {
        for block in blocks {
            let font = self.font(self.size, self.pal.text);
            match block {
                Block::Paragraph(runs) | Block::Text(runs) => self.prose(page, x, y, w, runs, font, Alignment::Start),
                Block::Plain(text) => self.text(page, x, y, w, text, font),
                Block::Heading { level, content } => {
                    let size = self.size + f32::from(7 - level);
                    self.prose(page, x, y, w, content, Font { size, bold: true, ..font }, Alignment::Start);
                }
                Block::Quote(body) => {
                    self.blocks(page, x + 12.0, y + 2.0, w - 12.0, body);
                    page.push(Rect::new(x, y, 2.0, page.height - y + 2.0), Shape::Fill(self.pal.line));
                }
                Block::Rule => page.push(Rect::new(x, y + 4.0, w, 1.0), Shape::Fill(self.pal.line)),
                Block::List { ordered, start, items, .. } => {
                    let indent = (if *ordered { 32.0_f32 } else { 22.0 }).min((w - 70.0).max(4.0));
                    let mut top = y;
                    for (i, item) in items.iter().enumerate() {
                        let marker = match (item.task, ordered) {
                            (Some(true), _) => "☑".into(),
                            (Some(false), _) => "☐".into(),
                            (None, true) => format!("{}.", start.saturating_add(i as u64)),
                            _ => "•".into(),
                        };
                        self.text(page, x + 1.0, top, indent, &marker, font);
                        self.blocks(page, x + indent, top, w - indent, &item.content);
                        top = page.height + 2.0;
                    }
                }
                Block::Code { lang, text } => self.code(page, x, y, w, lang, text),
                Block::Table { aligns, head, rows } => self.table(page, x, y, w, aligns, head, rows),
                Block::Email(text) => self.draft(page, x, y, w, text),
            }
            y = page.height + 8.0;
        }
    }

    fn code(&self, page: &mut Page, x: f32, y: f32, w: f32, lang: &str, text: &str) {
        let mut content = Page::new();
        let mut top = 6.0;
        if !lang.is_empty() {
            self.text(&mut content, 8.0, top, (w - 16.0).max(1.0), lang, self.font(self.size - 2.0, self.pal.muted));
            top = content.height + 3.0;
        }
        let mut rich = Rich::default();
        rich.run(text, Style::default());
        self.rich(&mut content, 8.0, top, None, rich, Font { mono: true, ..self.font(self.size - 1.0, self.pal.text) }, Alignment::Start);
        let extent = content.items.iter().map(|i| i.rect.right() + 8.0).fold(w, f32::max);
        self.scroller(page, x, y, w, content.height + 6.0, content, extent, true);
    }

    fn table(&mut self, page: &mut Page, x: f32, y: f32, w: f32, aligns: &[Align], head: &[Vec<Inline>], rows: &[Vec<Vec<Inline>>]) {
        let all = || std::iter::once(head).chain(rows.iter().map(Vec::as_slice));
        let widths: Vec<_> = (0..head.len()).map(|col| {
            all().filter_map(|r| r.get(col))
                .map(|cell| self.p.measure(Face::Ui, self.size, &markdown::inline_text(cell)) + 16.0)
                .fold(72.0, f32::max).min(320.0)
        }).collect();
        let extent: f32 = widths.iter().sum();
        let mut content = Page::new();
        for (i, cells) in all().enumerate() {
            let top = content.height;
            let mut left = 0.0;
            let first = content.items.len();
            for ((cell, width), align) in cells.iter().zip(&widths).zip(aligns) {
                let a = match align { Align::Center => Alignment::Center, Align::Right => Alignment::Right, _ => Alignment::Left };
                self.prose(&mut content, left + 8.0, top + 5.0, width - 16.0, cell,
                    Font { bold: i == 0, ..self.font(self.size, self.pal.text) }, a);
                left += width;
            }
            let bottom = content.height + 5.0;
            if i == 0 {
                content.items.insert(first, Item { rect: Rect::new(0.0, top, extent, bottom - top), shape: Shape::Fill(self.pal.bar) });
            }
            content.push(Rect::new(0.0, bottom, extent, 1.0), Shape::Fill(self.pal.line));
        }
        let mut left = 0.0;
        for width in widths.iter().take(widths.len().saturating_sub(1)) {
            left += width;
            content.push(Rect::new(left, 0.0, 1.0, content.height), Shape::Fill(self.pal.line));
        }
        self.scroller(page, x, y, w.min(extent), content.height, content, extent, true);
    }

    #[allow(clippy::too_many_arguments)]
    fn scroller(&self, page: &mut Page, x: f32, y: f32, w: f32, h: f32, content: Page, extent: f32, horizontal: bool) {
        let r = Rect::new(x, y, w, h + if horizontal && extent > w { 9.0 } else { 0.0 });
        page.push(r, Shape::Frame { radius: 5.0, fill: self.pal.field, line: self.pal.line });
        page.push(r, Shape::Scroll { children: content.items, extent, horizontal });
    }

    fn draft(&mut self, page: &mut Page, x: f32, y: f32, w: f32, text: &str) {
        let n = self.draft_count;
        self.draft_count += 1;
        let first_item = page.items.len();
        let mut body_y = y + 8.0;
        if let Some(target) = self.reply {
            let action = if target.forward { "Forward" } else { "Reply" };
            let sender = if target.sender.is_empty() { "(unknown sender)" } else { &target.sender };
            let label = format!("{action} to: {}\nFrom: {sender}\nAccount: {}", target.subject, target.account_name);
            self.text(page, x + 10.0, body_y, w - 20.0, &label, self.font(self.size - 1.0, self.pal.muted));
            body_y = page.height + 8.0;
        }
        self.text(page, x + 10.0, body_y, w - 20.0, text, self.font(self.size, self.pal.text));
        let split = page.height + 8.0;
        let mut top = split + 6.0;
        let mut left = x + 8.0;
        for (action, title, primary) in [
            (DraftAction::Reply, "Open as reply", true), (DraftAction::ReplyAll, "Reply all", false),
            (DraftAction::Forward, "Open as forward", true),
            (DraftAction::New, "New message", self.reply.is_none()), (DraftAction::Copy, "Copy", false),
        ] {
            match action {
                DraftAction::Reply | DraftAction::ReplyAll if !self.reply.is_some_and(|t| !t.forward) => continue,
                DraftAction::Forward if !self.reply.is_some_and(|t| t.forward) => continue,
                _ => {}
            }
            let failure = self.draft_failure.filter(|(which, button, _)| *which == n && *button == action);
            let label = failure.map_or_else(|| title.to_owned(), |(_, _, msg)| format!("Failed: {msg}"));
            let kind = if primary { button::Kind::Primary } else { button::Kind::Subtle };
            let width = (self.p.measure(Face::Semibold, 12.0, &label) + 18.0).min(w - 16.0);
            if left + width > x + w - 8.0 { left = x + 8.0; top += 29.0; }
            page.control(Rect::new(left, top, width, 26.0), Hit::Draft(self.row, n, action), label, kind, true);
            left += width + 4.0;
        }
        page.push(Rect::new(x + 1.0, split, w - 2.0, 1.0), Shape::Fill(self.pal.line));
        let rect = Rect::new(x, y, w, page.height - y + 6.0);
        page.items.insert(first_item, Item { rect, shape: Shape::Frame { radius: 8.0, fill: self.pal.field, line: self.pal.line } });
        page.height = rect.bottom();
    }

    fn approval(&mut self, page: &mut Page, w: f32, card: &Approval, approved: Option<bool>, automatic: bool) {
        let pal = self.pal;
        let pending = !automatic && approved.is_none();
        let (fill, line) = if pending {
            (if self.high_contrast { pal.page } else { pal.on }, if card.danger { pal.danger } else { pal.accent })
        } else { (pal.page, pal.line) };
        let label = if automatic { format!("Did: {}", card.description) } else { card.description.clone() };
        self.text(page, 10.0, 8.0, w - 20.0, &label, self.font(self.size, if automatic { pal.muted } else { pal.text }));
        if let Some(details) = &card.details {
            let mut content = Page::new();
            self.text(&mut content, 6.0, 5.0, w - 34.0, details, self.font(self.size - 1.0, pal.text));
            let extent = content.height + 5.0;
            self.scroller(page, 10.0, page.height + 7.0, w - 20.0, extent.min(240.0), content, extent, false);
        }
        if pending {
            let kind = if card.danger { button::Kind::Destructive } else { button::Kind::Primary };
            let label = if card.confirm_label.is_empty() { "Do it" } else { &card.confirm_label };
            let width = (self.p.measure(Face::Semibold, 12.0, label) + 22.0).min(w - 80.0);
            let y = page.height + 8.0;
            page.control(Rect::new(10.0, y, width, 28.0), Hit::Approve(self.row), label, kind, true);
            page.control(Rect::new(16.0 + width, y, 50.0, 28.0), Hit::Skip(self.row), "Skip", button::Kind::Subtle, true);
        } else if let Some(approved) = approved {
            self.text(page, 10.0, page.height + 6.0, w - 20.0, if approved { "Approved" } else { "Skipped" }, self.font(self.size - 1.0, pal.muted));
        }
        page.background(Rect::new(0.0, 0.0, w, page.height + 8.0), 8.0, fill, line);
    }
}

fn step_argument(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(step_argument).collect::<Vec<_>>().join(", "),
        v => v.to_string(),
    }
}

pub(super) fn blocks(text: &str) -> Vec<Block> { markdown::parse(&visible_text(text)) }

// Match the line breaks that the Markdown parser normalizes.
fn after_lines(text: &str, lines: usize) -> usize {
    let bytes = text.as_bytes();
    let mut breaks = bytes.iter().enumerate().filter_map(|(i, byte)| match byte {
        b'\n' => Some(i + 1),
        b'\r' if bytes.get(i + 1) != Some(&b'\n') => Some(i + 1),
        _ => None,
    });
    lines.checked_sub(1).and_then(|n| breaks.nth(n)).unwrap_or(0)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn update_answer(p: &mut Painter, pal: Palette, i: usize, page: &mut Page, row: &Row,
    w: f32, size: f32, hc: bool, draft_failure: Option<(usize, DraftAction, &str)>) {
    let Row::Answer { text, reply } = row else { return; };
    if page.answer_len == text.len() { return; }
    let start = page.prefix;
    page.items.truncate(start.shapes);
    page.height = start.height;
    let tail = &text[start.bytes..];
    let (blocks, stable_lines, stable_blocks) = markdown::parse_committed(&visible_text(tail));
    let stable_bytes = start.bytes + after_lines(tail, stable_lines);
    let mut flow = Flow { p, pal, size, row: i, high_contrast: hc, draft_count: start.drafts, reply: reply.as_ref(), draft_failure };
    for (n, block) in blocks.iter().enumerate() {
        let top = if page.items.is_empty() { 0.0 } else { page.height + 8.0 };
        flow.blocks(page, 0.0, top, w, std::slice::from_ref(block));
        if n + 1 == stable_blocks {
            page.prefix = Prefix { bytes: stable_bytes, shapes: page.items.len(), height: page.height, drafts: flow.draft_count };
        }
    }
    page.answer_len = text.len();
}

pub(super) fn draft_text(text: &str, index: usize) -> Option<String> {
    fn gather(blocks: Vec<Block>, drafts: &mut Vec<String>) {
        for block in blocks {
            match block {
                Block::Email(text) => drafts.push(text),
                Block::Quote(body) => gather(body, drafts),
                Block::List { items, .. } => for item in items { gather(item.content, drafts); },
                _ => {}
            }
        }
    }
    let mut drafts = vec![];
    gather(blocks(text), &mut drafts);
    drafts.into_iter().nth(index)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn row(p: &mut Painter, pal: Palette, i: usize, row: &Row, w: f32, size: f32, hc: bool,
    draft_failure: Option<(usize, DraftAction, &str)>) -> Page {
    let mut page = Page::new();
    if matches!(row, Row::Answer { .. }) {
        update_answer(p, pal, i, &mut page, row, w, size, hc, draft_failure);
        return page;
    }
    let mut flow = Flow { p, pal, size, row: i, high_contrast: hc, draft_count: 0, reply: None, draft_failure };
    let font = flow.font(size, pal.text);
    let small = flow.font(size - 1.0, pal.muted);
    match row {
        Row::User { text, passage } => {
            let max = w * 0.88;
            let measured = text.lines().map(|line| flow.p.measure(Face::Ui, size, line)).fold(0.0, f32::max);
            let width = if passage.is_empty() { (measured + 21.0).clamp(48.0, max) } else { max };
            let x = w - width;
            if !passage.is_empty() {
                let sample = context::one_line(passage);
                let short = sample.chars().take(80).collect::<String>();
                let label = format!("About: “{short}{}”", if short.len() < sample.len() { "…" } else { "" });
                let label = flow.p.elide(Face::Ui, small.size, &label, width - 20.0);
                flow.text(&mut page, x + 10.0, 6.0, width - 20.0, &label, small);
            }
            let y = if passage.is_empty() { 6.0 } else { page.height + 2.0 };
            flow.text(&mut page, x + 10.0, y, width - 20.0, text, font);
            page.height += 6.0;
            page.items.insert(0, Item { rect: Rect::new(x, 0.0, width, page.height), shape: Shape::Bubble });
        }
        Row::Answer { .. } => unreachable!("answer rows have an incremental layout"),
        Row::Step { call, result, expanded } => {
            let name = step_label(&call.name);
            let mut label = if call.name == "search_mail" && !result.is_error { format!("{name} · {} found", result.found.len()) } else { name.into() };
            if result.is_error { label.push_str(" · failed"); }
            page.control(Rect::new(0.0, 0.0, w, 23.0), Hit::Step(i), format!("{}  {label}", if *expanded { "⌄" } else { "›" }), button::Kind::Subtle, true);
            if *expanded {
                if result.found.is_empty() {
                    let mut details = call.args.as_object().map_or_else(|| call.args.to_string(), |args| {
                        args.iter().map(|(key, v)| format!("{key}: {}", step_argument(v))).collect::<Vec<_>>().join(" · ")
                    });
                    details = visible_text(&details);
                    if result.is_error {
                        details.push('\n');
                        details.push_str(&visible_text(&result.content));
                    }
                    let y = page.height + 2.0;
                    flow.text(&mut page, 15.0, y, w - 15.0, &details, if result.is_error { Font { ink: pal.danger, ..small } } else { small });
                } else {
                    for (n, found) in result.found.iter().take(20).enumerate() {
                        let subject = found.header["subject"].as_str().filter(|s| !s.is_empty()).unwrap_or("(no subject)");
                        let from = &found.header["from"][0];
                        let sender = from["name"].as_str().filter(|s| !s.is_empty()).or_else(|| from["email"].as_str()).unwrap_or("");
                        let label = if sender.is_empty() { subject.to_owned() } else { format!("{subject} — {sender}") };
                        page.control(Rect::new(15.0, page.height, w - 15.0, 23.0), Hit::Found(i, n), visible_text(&label), button::Kind::Subtle, true);
                    }
                }
            }
        }
        Row::Approval { card, approved, automatic } => flow.approval(&mut page, w, card, *approved, *automatic),
        Row::Error(error) => {
            flow.text(&mut page, 10.0, 6.0, w - 20.0, error, Font { ink: pal.danger, ..small });
            page.background(Rect::new(0.0, 0.0, w, page.height + 6.0), 8.0, pal.page, pal.danger);
        }
        Row::Copy { .. } => page.control(Rect::new(0.0, 0.0, 64.0, 23.0), Hit::Copy(i), "Copy", button::Kind::Subtle, true),
    }
    page
}


#[cfg(test)]
#[test]
fn chunk_append_preserves_shaped_prefix_and_extends_only_the_open_block() {
    let mut bitmap = mdshared_text::Bitmap::new(420, 380);
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut p = Painter::new(&mut bitmap, &mut gfx, 1.0);
    let pal = mdshared_ui::theme::LIGHT;
    let first = "Finished paragraph.\r\n\r\n~~~rust\r\nlet value =";
    let mut row = Row::Answer { text: first.into(), reply: None };
    let mut page = row_page(&mut p, &row);
    assert_eq!(page.prefix.shapes, 1);
    assert_eq!(page.prefix.bytes, "Finished paragraph.\r\n\r\n".len());
    let Shape::Text(prefix) = &mut page.items[0].shape else { panic!("plain paragraph"); };
    prefix.text = "retained shape".into();
    let Row::Answer { text, .. } = &mut row else { unreachable!() };
    text.push_str(" 42;\r\n~~~\r\n\r\nNext block.");
    update_answer(&mut p, pal, 0, &mut page, &row, 356.0, 13.0, false, None);
    assert!(matches!(&page.items[0].shape, Shape::Text(t) if t.text == "retained shape"));
    assert!(page.prefix.shapes > 1);
    assert_eq!(page.height, row_page(&mut p, &row).height);

    fn row_page(p: &mut Painter, answer: &Row) -> Page {
        self::row(p, mdshared_ui::theme::LIGHT, 0, answer, 356.0, 13.0, false, None)
    }
}
