//! Dock chrome, native input and hit geometry. Transcript layouts are cached per row.
use super::*;
use crate::ui::icons::SPARKLE;
use mdshared_ui::{cursor::Cursor, menu, scroll, textarea::AreaColors, tooltip::Over};
use parley_panel::{Affinity, Cursor as TextCursor, Selection};
use std::time::Instant;
use crate::ui::code_dialog::{self, FrameSample, InputTime};

fn card_delay() -> Duration {
    code_dialog::answer_delay(mdshared_ui::platform::double_click_time().as_millis() as u32)
}

struct CardFrame {
    rect: Rect,
    first: bool,
    since: Option<InputTime>,
}

const RESET: &str = "M2.5 6a5.8 5.8 0 1 1 0 4M2.5 2.5V6H6";
const SETTINGS: &str = "M6.8 2h2.4l.4 1.7 1.2.7 1.7-.5 1.2 2.1-1.2 1.2v1.5l1.2 1.2-1.2 2.1-1.7-.5-1.2.7-.4 1.8H6.8l-.4-1.8-1.2-.7-1.7.5-1.2-2.1 1.2-1.2V7.2L2.3 6l1.2-2.1 1.7.5 1.2-.7z M10 8a2 2 0 1 1-4 0 2 2 0 0 1 4 0z";
const CHEVRON: &str = "M4 6l4 4 4-4";
const SEND: &str = "M8 13V3M3.5 7.5L8 3l4.5 4.5";
const STOP: &str = "M4 4h8v8H4z";
const TICK: &str = "mdmail.assistant.tick";
const EFFORT: [(&str, &str); 5] = [("", "Auto"), ("low", "Low"), ("medium", "Medium"), ("high", "High"), ("max", "Max")];

#[derive(Clone)]
pub(super) enum Choice { Prompt(MenuItem), Provider(String), Effort(&'static str), Heading }

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, PartialOrd, Ord)]
pub(super) struct Piece(usize, usize, usize);

#[derive(Clone, Copy)]
struct TextSelection {
    anchor: (Piece, usize),
    end: (Piece, usize),
}

impl TextSelection {
    fn range(self, piece: Piece, len: usize) -> Option<std::ops::Range<usize>> {
        let (first, start) = self.anchor.min(self.end);
        let (last, end) = self.anchor.max(self.end);
        if piece.0 != first.0 || piece.1 != first.1 || piece < first || piece > last { return None; }
        Some((if piece == first { start.min(len) } else { 0 })..(if piece == last { end.min(len) } else { len }))
    }

    fn copy<'a>(self, mut text: impl FnMut(Piece) -> Option<&'a str>) -> String {
        let first = self.anchor.min(self.end).0;
        let last = self.anchor.max(self.end).0;
        (first.2..=last.2).filter_map(|i| {
            let piece = Piece(first.0, first.1, i);
            let text = text(piece)?;
            text.get(self.range(piece, text.len())?)
        }).collect::<Vec<_>>().join("\n")
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum ScrollId { Log, Item(usize, usize) }

#[derive(Clone, Copy)]
struct Scrollbar {
    id: ScrollId,
    area: Rect,
    track: Rect,
    thumb: Rect,
    extent: f32,
    max: f32,
    horizontal: bool,
}

#[derive(Clone, Copy)]
struct Grip { offset: f32, width: Option<f32> }

#[derive(Default)]
pub(super) struct View {
    pub focus: Option<Hit>,
    pub pressed: Option<Hit>,
    pub reveal_pending: bool,
    pub close_confirmation: Option<usize>,
    presented: Option<Rect>,
    pub(super) focus_after_draw: bool,
    card_painted: HashMap<Hit, CardFrame>,
    card_samples: Vec<(Hit, Rect, Option<FrameSample>)>,
    covered: Vec<Rect>,
    pub menu: Option<menu::Menu<Choice>>,
    menu_press: bool,
    hit_rects: Vec<(Hit, Rect)>,
    context: Option<(String, Rect)>,
    selection_tip: Option<(String, Rect)>,
    links: Vec<(Hit, String)>,
    text: Vec<(Piece, Rect, Rect)>,
    selected: Option<TextSelection>,
    selecting: bool,
    bars: Vec<Scrollbar>,
    offsets: HashMap<ScrollId, f32>,
    bar_drag: Option<(ScrollId, f32)>,
    input: Option<Area>,
    pub caret: Option<Rect>,
    body: Rect,
    grip: Option<Grip>,
    ime: bool,
    style: Option<(f32, f32, f32, Palette, bool)>,
    copied: Option<(Hit, Instant)>,
    draft_failure: Option<(usize, usize, DraftAction, String)>,
    draft_load: Option<Arc<()>>,
    typing_visible: bool,
}

impl View {
    pub fn blur(&mut self) {
        self.focus = None;
        self.reveal_pending = false;
        self.close_confirmation = None;
        self.pressed = None;
        self.menu = None;
        self.selecting = false;
        self.bar_drag = None;
        self.ime = false;
        self.caret = None;

    }

    pub fn offer_close(&mut self, pending: Option<usize>) {
        self.close_confirmation = pending;
        self.hit_rects.retain(|(hit, _)| *hit != Hit::ConfirmClose);
    }

    pub fn request_close(&mut self, pending: Option<usize>) -> bool {
        if pending.is_none() { return true; }
        if self.close_confirmation == pending && self.control_visible(Hit::ConfirmClose) { return true; }
        self.offer_close(pending);
        false
    }

    fn handles_escape(&self, prompt: &TextArea) -> bool {
        !prompt.menu_open() && (self.focus != Some(Hit::Prompt) || prompt.preedit().is_none())
    }

    pub(super) fn escape(&mut self, pending: bool) -> bool {
        let dismissed_confirmation = self.close_confirmation.is_some();
        self.offer_close(None);
        if self.focus == Some(Hit::Transcript) && !pending && !dismissed_confirmation { return true; }
        self.focus = Some(Hit::Transcript);
        self.pressed = None;
        self.ime = false;
        self.caret = None;
        false
    }

    pub fn cancel_draft_load(&mut self) { self.draft_load = None; }

    pub fn invalidate_geometry(&mut self) {
        self.pressed = None;
        self.hit_rects.clear();
        self.card_painted.clear();
        self.card_samples.clear();
        self.links.clear();
        self.text.clear();
        self.bars.clear();
        self.input = None;
        self.caret = None;
        self.context = None;
        self.selection_tip = None;
        self.selecting = false;
        self.bar_drag = None;
        self.menu = None;
    }

    pub fn hide(&mut self) {
        self.presented = None;
        self.covered.clear();
        self.focus_after_draw = false;
        self.blur();
        self.invalidate_geometry();
        self.cancel_draft_load();
        self.grip = None;
    }

    pub(super) fn forget_unplaced_panel(&mut self, panel: Rect) -> bool {
        if panel.w > 0.0 && panel.h > 0.0 { return false; }
        let had_panel = self.is_presented() || self.focus.is_some() || self.focus_after_draw;
        if had_panel { self.hide(); }
        had_panel
    }

    pub(super) fn details_scrolled(&self) -> bool {
        self.offsets.iter().any(|(id, offset)| matches!(id, ScrollId::Item(..)) && *offset > 0.0)
    }

    pub fn drag_width(&self) -> Option<f32> { self.grip.and_then(|g| g.width) }

    fn finish_drag(&mut self, released: bool) -> Option<f32> {
        self.grip.take().and_then(|g| g.width.filter(|_| released))
    }

    pub(super) fn is_presented(&self) -> bool { self.presented.is_some() }

    pub(super) fn presented_in(&self, panel: Rect) -> bool { self.presented == Some(panel) }

    fn record_geometry(&mut self, panel: Rect, damage: Rect, covered: Vec<Rect>,
        prompt_menu: bool) -> (bool, Vec<(Hit, Rect)>) {
        if !self.presented_in(panel) {
            self.pressed = None;
            self.card_painted.clear();
            self.presented = covers(damage, panel).then_some(panel);
        }
        self.covered = covered;
        let mut samples = Vec::new();
        if !self.is_presented() { return (true, samples); }
        let transcript_menu = self.menu.is_some() || prompt_menu;
        let visible = |r| covers(panel, r) && !self.covered.iter().any(|overlay| meets(*overlay, r));
        self.card_painted.retain(|hit, frame| !transcript_menu && visible(frame.rect)
            && self.hit_rects.contains(&(*hit, frame.rect)));
        self.pressed = self.pressed.filter(|hit| self.rect(*hit).is_some_and(visible)
            && (!card_action(*hit) || self.card_painted.contains_key(hit)));
        let mut repaint = false;
        for &(hit, rect) in &self.hit_rects {
            if transcript_menu || !card_action(hit) || !visible(rect) { continue; }
            let frame = self.card_painted.entry(hit).or_insert(CardFrame { rect, first: false, since: None });
            if covers(damage, rect) { samples.push((hit, rect)); }
            else if frame.since.is_none() { repaint = true; }
        }
        (repaint, samples)
    }

    fn card_presented(&mut self, visible: bool, samples: impl IntoIterator<Item = (Hit, Rect, bool)>, input: InputTime) -> bool {
        if !visible {
            self.card_painted.clear();
            self.pressed = self.pressed.filter(|hit| !card_action(*hit));
            return false;
        }
        let mut next = false;
        for (hit, rect, verified) in samples {
            let Some(frame) = self.card_painted.get_mut(&hit).filter(|frame| frame.rect == rect) else { continue; };
            if !verified {
                self.card_painted.remove(&hit);
                if self.pressed == Some(hit) { self.pressed = None; }
            } else if frame.since.is_none() {
                if frame.first { frame.since = Some(input); }
                else { frame.first = true; next = true; }
            }
        }
        next
    }

    #[cfg(test)]
    fn record_draw(&mut self, panel: Rect, damage: Rect, now: Instant, covered: Vec<Rect>, prompt_menu: bool) -> bool {
        let (repaint, samples) = self.record_geometry(panel, damage, covered, prompt_menu);
        let input = InputTime::new(now, None);
        for _ in 0..2 { self.card_presented(true, samples.iter().map(|&(hit, rect)| (hit, rect, true)), input); }
        repaint
    }

    fn pointer_covered(&self, event: &Event, pointer: (f32, f32)) -> bool {
        popup::event_point(event, pointer).is_some_and(|(x, y)| self.covered.iter().any(|rect| rect.contains(x, y)))
    }

    fn control_visible(&self, hit: Hit) -> bool {
        self.is_presented() && self.rect(hit).is_some_and(|r| !self.covered.iter().any(|overlay| meets(*overlay, r)))
    }

    fn action_ready(&self, hit: Hit, input: Option<InputTime>, guard_time: Duration) -> bool {
        self.control_visible(hit) && (!card_action(hit) || input.is_some_and(|input| self.card_painted.get(&hit)
            .and_then(|frame| frame.since).is_some_and(|since| input.settled_after(since, guard_time))))
    }

    fn keyboard_action(&self, k: &KeyPress, input: Option<InputTime>, guard_time: Duration) -> Option<Hit> {
        if k.repeat || !k.name.as_ref().is_some_and(|key| button::key(key, k.mods)) { return None; }
        self.focus.filter(|hit| *hit != Hit::Prompt && self.action_ready(*hit, input, guard_time))
    }

    fn press_hit(&mut self, hit: Option<Hit>, clicks: u32, input: Option<InputTime>, guard_time: Duration) {
        self.pressed = None;
        if !self.is_presented() || hit.is_some_and(|h| !self.action_ready(h, input, guard_time)) { return; }
        self.pressed = hit.filter(|_| clicks == 1);
        self.focus = hit.or(Some(Hit::Transcript));
    }

    fn release_hit(&mut self, x: f32, y: f32, input: Option<InputTime>, guard_time: Duration) -> Option<Hit> {
        let pressed = self.pressed.take()?;
        let selected = self.selected.is_some_and(|s| s.anchor != s.end);
        (!selected && self.hit(x, y) == Some(pressed) && self.action_ready(pressed, input, guard_time)).then_some(pressed)
    }

    pub fn clear_log(&mut self) {
        self.blur();
        self.invalidate_geometry();
        self.grip = None;
        self.selected = None;
        self.offsets.clear();
        self.copied = None;
        self.draft_failure = None;
        self.draft_load = None;
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hit_rects.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h)
    }

    fn rect(&self, hit: Hit) -> Option<Rect> {
        self.hit_rects.iter().find(|(h, _)| *h == hit).map(|(_, r)| *r)
    }

    fn add(&mut self, hit: Hit, r: Rect, enabled: bool) {
        if enabled && r.w > 0.0 && r.h > 0.0 { self.hit_rects.push((hit, r)); }
    }

    fn ring(&self, p: &mut Painter, pal: &Palette, hit: Hit, r: Rect) {
        if self.focus == Some(hit) { focus::draw_ring(p, pal, r, 6.0); }
    }
}

fn assistant_escape(focus: Option<Fid>, event: &Event) -> Option<bool> {
    match event {
        Event::Key(key) if focus == Some(Fid::Assistant) && key.name == Some(KeyName::Escape) => Some(key.repeat),
        _ => None,
    }
}

fn card_action(hit: Hit) -> bool {
    matches!(hit, Hit::Approve(_) | Hit::Skip(_) | Hit::Step(_) | Hit::Found(..)
        | Hit::Navigate(_) | Hit::Copy(_) | Hit::HtmlLinks(_) | Hit::Undo(_) | Hit::Draft(..) | Hit::Link(..))
}

fn covers(outer: Rect, inner: Rect) -> bool {
    let eps = 0.01;
    outer.x <= inner.x + eps && outer.y <= inner.y + eps
        && outer.right() >= inner.right() - eps && outer.bottom() >= inner.bottom() - eps
}

fn card_on_screen(rect: Rect, scale: f32, origin: (i32, i32), size: (u32, u32),
    monitors: impl IntoIterator<Item = (i32, i32, u32, u32)>) -> bool {
    let scaled = |v: f32| f64::from(v) * f64::from(scale);
    let (left, top, right, bottom) = (scaled(rect.x).floor(), scaled(rect.y).floor(),
        scaled(rect.right()).ceil(), scaled(rect.bottom()).ceil());
    if !(0.0 <= left && left < right && right <= f64::from(size.0)
        && 0.0 <= top && top < bottom && bottom <= f64::from(size.1)) { return false; }
    let (x, y) = (i64::from(origin.0), i64::from(origin.1));
    let (left, top, right, bottom) = (left as i64 + x, top as i64 + y, right as i64 + x, bottom as i64 + y);
    monitors.into_iter().any(|(x, y, w, h)| {
        let (x, y) = (i64::from(x), i64::from(y));
        left >= x && top >= y && right <= x + i64::from(w) && bottom <= y + i64::from(h)
    })
}

fn window_card_on_screen(window: &winit::window::Window, rect: Rect, scale: f32) -> bool {
    let Ok(origin) = window.inner_position() else { return false; };
    let size = window.inner_size();
    card_on_screen(rect, scale, (origin.x, origin.y), (size.width, size.height), window.available_monitors().map(|monitor| {
        let origin = monitor.position();
        let size = monitor.size();
        (origin.x, origin.y, size.width, size.height)
    }))
}

fn intersection(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    Rect::new(x, y, (a.right().min(b.right()) - x).max(0.0), (a.bottom().min(b.bottom()) - y).max(0.0))
}

fn translated(r: Rect, x: f32, y: f32) -> Rect { Rect::new(x + r.x, y + r.y, r.w, r.h) }

fn provider_label(provider: &config::Provider) -> &str {
    provider.title.as_deref().unwrap_or(provider.label)
}

fn effort_applies(provider: &config::Provider) -> bool {
    provider.kind != config::Kind::OpenAi && ai::anthropic::supports_effort(&provider.model)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Enter { Send, Newline, Composing, Ignore }

fn input_enter(mods: Mods, ime: bool, repeat: bool) -> Enter {
    if ime { Enter::Composing }
    else if mods.ctrl || mods.control || mods.alt { Enter::Ignore }
    else if mods.shift { Enter::Newline }
    else if repeat { Enter::Ignore }
    else { Enter::Send }
}

struct Paint<'a, 'p> {
    p: &'a mut Painter<'p>,
    pal: Palette,
    view: &'a mut View,
    pointer: (f32, f32),
    size: f32,
    busy: bool,
    high_contrast: bool,
    now: Instant,
}

impl Paint<'_, '_> {
    fn label(&mut self, r: Rect, s: &str, face: Face, size: f32, ink: Rgb) {
        self.p.text(face, size, r.x, r.cy(), s, ink, r.w);
    }

    fn frame_button(&mut self, hit: Hit, r: Rect, label: &str, kind: button::Kind, enabled: bool) {
        self.view.add(hit, r, enabled);
        button::draw(self.p, &self.pal, r, label, kind, button::Look {
            hovered: enabled && r.contains(self.pointer.0, self.pointer.1),
            pressed: enabled && self.view.pressed == Some(hit),
            disabled: !enabled, high_contrast: self.high_contrast, ..Default::default()
        });
        self.view.ring(self.p, &self.pal, hit, r);
    }

    fn icon(&mut self, hit: Hit, r: Rect, icon: &str, enabled: bool, primary: bool) {
        self.view.add(hit, r, enabled);
        let over = enabled && r.contains(self.pointer.0, self.pointer.1);
        let pal = self.pal;
        if primary {
            let color = if enabled { pal.accent } else { pal.on };
            self.p.frame(r, r.h * 0.5, color, color);
        } else if over {
            let color = if self.view.pressed == Some(hit) { pal.press } else { pal.hover };
            self.p.frame(r, 6.0, color, color);
        }
        let ink = if primary && enabled { pal.on_accent } else if enabled { pal.text } else { pal.muted };
        self.p.icon(icon, 15.0, r.cx(), r.cy(), ink);
        self.view.ring(self.p, &pal, hit, r);
    }

    fn combo(&mut self, hit: Hit, r: Rect, label: &str) {
        self.view.add(hit, r, true);
        let pal = self.pal;
        let fill = if r.contains(self.pointer.0, self.pointer.1) { pal.hover } else { pal.field };
        self.p.frame(r, 6.0, fill, pal.line);
        self.label(Rect::new(r.x + 7.0, r.y + 3.0, r.w - 22.0, r.h), label, Face::Ui, self.size - 1.0, pal.text);
        self.p.icon(CHEVRON, 11.0, r.right() - 9.0, r.cy(), pal.muted);
        self.view.ring(self.p, &pal, hit, r);
    }

    fn header(&mut self, panel: Rect, provider: Option<&config::Provider>, multiple: bool, effort: &str, subject: Option<&str>) -> f32 {
        let pal = self.pal;
        let head = Rect::new(panel.x, panel.y, panel.w, 42.0);
        self.p.fill(head, pal.bar);
        self.p.fill(Rect::new(head.x, head.bottom() - 1.0, head.w, 1.0), pal.line);
        self.p.icon(SPARKLE, 18.0, head.x + 20.0, head.cy(), pal.accent);
        if panel.w >= 400.0 {
            self.label(Rect::new(head.x + 34.0, head.y + 11.0, 92.0, 20.0), "AI assistant", Face::Semibold, self.size, pal.text);
        }
        let mut right = head.right() - 8.0;
        for (hit, glyph) in [(Hit::Close, mdshared_ui::glyph::CLOSE), (Hit::Settings, SETTINGS), (Hit::Reset, RESET)] {
            right -= 26.0;
            self.icon(hit, Rect::new(right, head.y + 7.0, 26.0, 28.0), glyph, true, false);
        }
        if let Some(provider) = provider {
            let show_effort = effort_applies(provider);
            if show_effort {
                right -= 69.0;
                let label = EFFORT.iter().find(|(id, _)| *id == effort).map_or("Auto", |(_, label)| *label);
                self.combo(Hit::Effort, Rect::new(right, head.y + 8.0, 65.0, 26.0), label);
            }
            if multiple {
                let left = head.x + if panel.w >= 400.0 { 123.0 } else { 34.0 };
                let w = 130.0_f32.min(right - left - 4.0);
                self.combo(Hit::Provider, Rect::new(right - 4.0 - w, head.y + 8.0, w, 26.0), provider_label(provider));
            }
        }
        self.view.context = subject.map(|subject| {
            let subject = if subject.trim().is_empty() { "(no subject)" } else { subject };
            let full = format!("Now about: {}", context::one_line(subject));
            let r = Rect::new(panel.x + 12.0, head.bottom() + 5.0, panel.w - 24.0, 18.0);
            self.label(r, &full, Face::Ui, self.size - 1.0, pal.muted);
            (full, r)
        });
        head.bottom() + if subject.is_some() { 24.0 } else { 0.0 }
    }

    fn close_question(&mut self, panel: Rect, y: f32) -> f32 {
        const PROMPT: &str = "Closing will deny the pending action.";
        let pal = self.pal;
        let width = panel.w - 118.0;
        let height = (self.p.paragraph_height(Face::Ui, self.size, width, PROMPT) + 12.0).max(36.0);
        self.p.fill(Rect::new(panel.x, y, panel.w, height), pal.bar);
        self.p.paragraph(Face::Ui, self.size, panel.x + 12.0, y + 6.0, width, PROMPT, pal.danger);
        self.frame_button(Hit::ConfirmClose, Rect::new(panel.right() - 96.0, y + (height - 26.0) / 2.0, 84.0, 26.0),
            "Close panel", button::Kind::Destructive, true);
        y + height
    }

    fn composer(&mut self, panel: Rect, prompt: &mut TextArea, passage: Option<&str>, about: bool, usable: bool, hc: bool, active: bool) -> f32 {
        let pal = self.pal;
        let width = panel.w - 16.0;
        let text_width = width - 18.0;
        let height = self.p.paragraph_height(Face::Ui, self.size, text_width, prompt.text())
            .clamp((self.size * 2.8).ceil(), (panel.h - 186.0).clamp(38.0, 160.0));
        let top = panel.bottom() - height - 52.0 - if passage.is_some() { 24.0 } else { 0.0 };
        self.p.fill(Rect::new(panel.x, top, panel.w, panel.bottom() - top), pal.bar);
        self.p.fill(Rect::new(panel.x, top, panel.w, 1.0), pal.line);
        self.view.selection_tip = passage.map(|text| {
            let row = Rect::new(panel.x + 9.0, top + 3.0, width, 23.0);
            let preview = format!("“{}”", context::one_line(text));
            self.label(row, "Highlighted:", Face::Semibold, self.size - 1.0, pal.accent);
            let start = self.p.measure(Face::Semibold, self.size - 1.0, "Highlighted:") + 5.0;
            self.label(Rect::new(row.x + start, row.y, row.w - start - 25.0, row.h), &preview, Face::Ui, self.size - 1.0, pal.muted);
            self.icon(Hit::ClearSelection, Rect::new(row.right() - 22.0, row.y, 22.0, 22.0), mdshared_ui::glyph::CLOSE, true, false);
            (text.to_owned(), row)
        });
        let box_y = top + if passage.is_some() { 32.0 } else { 8.0 };
        let frame = Rect::new(panel.x + 8.0, box_y, width, height + 36.0);
        let edit_focus = active && self.view.focus == Some(Hit::Prompt);
        self.p.frame(frame, 12.0, pal.field, if edit_focus { pal.accent } else if hc { pal.text } else { pal.line });
        let area = Area::new(Rect::new(frame.x + 9.0, frame.y + 4.0, text_width, height), Face::Ui, self.size, self.p.scale);
        self.view.add(Hit::Prompt, area.rect, true);
        self.view.input = Some(area);
        prompt.set_placeholder(if passage.is_some() { "Ask about the highlighted passage…" } else if about { "Ask about this message…" } else { "Ask anything or search your mail…" });
        self.view.caret = prompt.draw(self.p, area, &AreaColors::from_palette(&pal), edit_focus,
            edit_focus && crate::ui::caret::on(edit_focus, area.rect));
        prompt.draw_bars(self.p, &pal, area, area.rect.contains(self.pointer.0, self.pointer.1));
        let button_y = frame.bottom() - 32.0;
        let actions = Rect::new(frame.x + 4.0, button_y, 93.0, 28.0);
        self.view.add(Hit::Actions, actions, true);
        if actions.contains(self.pointer.0, self.pointer.1) || self.view.menu.is_some() && self.view.focus == Some(Hit::Actions) {
            self.p.frame(actions, 6.0, pal.hover, pal.hover);
        }
        self.p.icon(SPARKLE, 15.0, actions.x + 11.0, actions.cy(), pal.accent);
        self.label(Rect::new(actions.x + 22.0, actions.y + 5.0, 54.0, 18.0), "Actions", Face::Ui, self.size - 1.0, pal.text);
        self.p.icon(CHEVRON, 10.0, actions.right() - 10.0, actions.cy(), pal.muted);
        self.view.ring(self.p, &pal, Hit::Actions, actions);
        let action = if self.busy { (Hit::Stop, STOP) } else { (Hit::Send, SEND) };
        self.icon(action.0, Rect::new(frame.right() - 34.0, button_y, 28.0, 28.0), action.1, self.busy || usable, true);
        top
    }

    fn empty(&mut self, body: Rect, message: bool, usable: bool, lookups: bool) {
        let pal = self.pal;
        let x = body.x + 12.0;
        let w = body.w - 24.0;
        let mut y = body.y + 12.0;
        let intro = if message {
            "Pick an action from the Actions menu, or ask about this message. Highlight a passage to ask about that part."
        } else {
            "Open a message to work on it, or ask anything: the assistant can look in your mail, calendar and contacts."
        };
        y += self.p.paragraph(Face::Ui, self.size, x, y, w, intro, pal.muted) + 12.0;
        if message || lookups {
            let mut left = x;
            for (i, item) in prompts::chips(message).iter().enumerate() {
                let width = (self.p.measure(Face::Ui, self.size - 1.0, item.label) + 20.0).min(w);
                if left + width > x + w { left = x; y += 32.0; }
                let r = Rect::new(left, y, width, 26.0);
                self.view.add(Hit::Chip(i), intersection(r, body), usable);
                let fill = if usable && r.contains(self.pointer.0, self.pointer.1) { pal.hover } else { pal.field };
                self.p.frame(r, 13.0, fill, pal.line);
                self.p.text_center(Face::Ui, self.size - 1.0, r, item.label, if usable { pal.text } else { pal.muted });
                self.view.ring(self.p, &pal, Hit::Chip(i), r);
                left += width + 6.0;
            }
            y += 38.0;
        }
        if !usable {
            let text = "Set up an AI service first: an OpenAI-compatible one (OpenAI, Ollama, …) or Anthropic.";
            y += self.p.paragraph(Face::Ui, self.size, x, y, w, text, pal.muted) + 8.0;
            self.frame_button(Hit::Settings, Rect::new(x, y, 124.0, 30.0), "Open settings", button::Kind::Primary, y + 30.0 <= body.bottom());
        }
    }

    fn scrollbar(&mut self, area: Rect, extent: f32, offset: f32, axis_x: bool, id: ScrollId) {
        let view = if axis_x { area.w } else { area.h };
        let rects = if axis_x { scroll::hscrollbar(area, extent, view, offset) } else { scroll::scrollbar(area, extent, view, offset) };
        if let Some((track, thumb)) = rects {
            let active = area.contains(self.pointer.0, self.pointer.1) || self.view.bar_drag.is_some_and(|(which, _)| which == id);
            if axis_x { scroll::draw_hscrollbar(self.p, &self.pal, track, thumb, active); }
            else { scroll::draw_scrollbar(self.p, &self.pal, track, thumb, active); }
            self.view.bars.push(Scrollbar { id, area, track, thumb, extent, max: (extent - view).max(0.0), horizontal: axis_x });
        }
    }

    fn items(&mut self, items: &[render::Item], row: usize, region: usize, origin: (f32, f32), viewport: Rect, failed: bool, ordered_lines: bool) {
        use render::Shape::*;
        let first = if ordered_lines { items.partition_point(|i| origin.1 + i.rect.bottom() <= viewport.y) } else { 0 };
        for (i, item) in items.iter().enumerate().skip(first) {
            let r = translated(item.rect, origin.0, origin.1);
            if ordered_lines && r.y >= viewport.bottom() { break; }
            let visible = intersection(r, viewport);
            if visible.h <= 0.0 || visible.w <= 0.0 { continue; }
            match &item.shape {
                Fill(c) => self.p.fill(r, *c),
                Bubble => {
                    let (x, y, right, bottom) = (r.x, r.y, r.right(), r.bottom());
                    let path = mdshared_ui::gfx::Path::new().move_to(x + 12.0, y)
                        .line_to(right - 12.0, y).quad_to(right, y, right, y + 12.0)
                        .line_to(right, bottom - 2.0).quad_to(right, bottom, right - 2.0, bottom)
                        .line_to(x + 12.0, bottom).quad_to(x, bottom, x, bottom - 12.0)
                        .line_to(x, y + 12.0).quad_to(x, y, x + 12.0, y).close();
                    self.p.fill_path(&path, self.pal.on, 1.0);
                    if self.high_contrast { self.p.stroke_path(&path, 1.0, self.pal.text, 1.0); }
                }
                Frame { radius, fill, line } => self.p.frame(r, *radius, *fill, *line),
                Text(text) => {
                    let piece = Piece(row, region, i);
                    self.view.text.push((piece, r, visible));
                    let selection = |a: usize, b: usize| Selection::from_byte_index(&text.layout, a, Affinity::Downstream)
                        .extend(TextCursor::from_byte_index(&text.layout, b, Affinity::Upstream));
                    let scale = self.p.scale;
                    let rect = |b: parley_panel::BoundingBox| Rect::new(r.x + b.x0 as f32 / scale, r.y + b.y0 as f32 / scale,
                        (b.x1 - b.x0) as f32 / scale, (b.y1 - b.y0) as f32 / scale);
                    if let Some(range) = self.view.selected.and_then(|s| s.range(piece, text.text.len())) {
                        for (box_, _) in selection(range.start, range.end).geometry(&text.layout) {
                            self.p.fill(rect(box_), self.pal.selection);
                        }
                    }
                    self.p.rich_text(&text.layout, r.x, r.y);
                    for (range, href) in &text.links {
                        if !safe_link(href) { continue; }
                        for (index, (box_, _)) in selection(range.start, range.end).geometry(&text.layout).into_iter().enumerate() {
                            let part = intersection(rect(box_), viewport);
                            let hit = Hit::Link(piece, range.start, index);
                            self.view.links.push((hit, href.clone()));
                            self.view.add(hit, part, true);
                            self.view.ring(self.p, &self.pal, hit, part);
                        }
                    }
                }
                Control { hit, label, kind, enabled } => {
                    let enabled = *enabled;
                    let label = if self.view.copied.is_some_and(|(id, until)| id == *hit && self.now < until) { "Copied" } else { label };
                    if matches!(hit, Hit::Step(_) | Hit::Found(..) | Hit::Navigate(_) | Hit::Copy(_)) {
                        self.view.add(*hit, visible, enabled);
                        if visible.contains(self.pointer.0, self.pointer.1) {
                            self.p.frame(r, 5.0, self.pal.hover, self.pal.hover);
                        }
                        let ink = if matches!(hit, Hit::Step(_)) && failed { self.pal.danger }
                            else if matches!(hit, Hit::Found(..) | Hit::Navigate(_)) { self.pal.accent } else { self.pal.muted };
                        let size = self.size - if matches!(hit, Hit::Copy(_)) { 2.0 } else { 1.0 };
                        self.label(Rect::new(r.x + 4.0, r.y + 3.0, r.w - 8.0, r.h), label, Face::Ui, size, ink);
                        self.view.ring(self.p, &self.pal, *hit, r);
                    } else {
                        // Keep focus and hit-testing on the visible part of a scrolled card.
                        let clickable = enabled && (!matches!(hit, Hit::Approve(_) | Hit::Skip(_)) || covers(visible, r));
                        self.frame_button(*hit, r, label, *kind, clickable);
                        if clickable { if let Some(last) = self.view.hit_rects.last_mut() { last.1 = visible; } }
                    }
                }
                Scroll { children, extent, horizontal, ordered_lines } => {
                    let id = ScrollId::Item(row, i);
                    let view = if *horizontal { r.w } else { r.h };
                    let offset = self.view.offsets.get(&id).copied().unwrap_or(0.0).clamp(0.0, (*extent - view).max(0.0));
                    let area = if *horizontal && *extent > r.w { Rect::new(r.x, r.y, r.w, r.h - 9.0) } else { r };
                    let clip = intersection(area, viewport);
                    let save = self.p.clip(clip);
                    let origin = if *horizontal { (r.x - offset, r.y) } else { (r.x, r.y - offset) };
                    self.items(children, row, i + 1, origin, clip, failed, *ordered_lines);
                    self.p.restore(save);
                    let save = self.p.clip(viewport);
                    self.scrollbar(r, *extent, offset, *horizontal, id);
                    self.p.restore(save);
                }
            }
        }
    }
}

fn safe_link(s: &str) -> bool {
    reqwest::Url::parse(s).is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
}



impl Shell {
    pub(in crate::ui::window) fn ai_redraw(&self, cx: &mut Cx<'_, Msg>) {
        let panel = self.frame(cx).assistant;
        if panel.w > 0.0 && panel.h > 0.0 { cx.request_redraw(panel); }
    }

    pub(in crate::ui::window) fn ai_wake(&self, cx: &mut Cx<'_, Msg>) {
        cx.timer_at(TICK, cx.now() + Duration::from_millis(100));
    }

    pub(in crate::ui::window) fn draw_ai(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame) {
        let panel = f.assistant;
        if panel.w <= 0.0 { return; }
        let row = self.reader.guard.current();
        let subject = row.map(|_| self.reader.head.as_ref().map_or("", |h| h.subject.as_str()));
        let pal = self.col.pal;
        let hc = cx.high_contrast();
        let pointer = self.content_pointer();
        let busy = self.ai.run.is_some();
        let size = self.m.text;
        let provider = self.ai.provider();
        let ai = &mut self.ai;
        let passage = ai.selection.as_ref().filter(|p| Some(p.reader_row.as_str()) == row);
        let selection = passage.map(|p| ai.log.safe_text(&p.text));
        let subject = Panel::context_subject(passage, ai.run.as_ref(), subject).map(|text| ai.log.safe_text(text));
        let log = &mut ai.log;
        let view = &mut ai.view;
        view.hit_rects.clear();
        view.text.clear();
        view.links.clear();
        view.bars.clear();
        if !view.is_presented() && log.pending.is_some() { view.reveal_pending = true; }

        p.fill(panel, pal.page);
        let cut = if view.grip.is_some() || f.assistant_grip.contains(pointer.0, pointer.1) { pal.accent } else { pal.line };
        p.fill(Rect::new(panel.x, panel.y, 1.0, panel.h), cut);
        let panel = Rect::new(panel.x + 1.0, panel.y, panel.w - 1.0, panel.h);
        let clip = p.clip(panel);
        let mut paint = Paint { p, pal, view, pointer, size, busy, high_contrast: hc, now: cx.now() };
        let mut log_top = paint.header(panel, provider.as_ref(), ai.providers.len() > 1, &ai.settings.effort, subject.as_deref());
        if log.pending.is_some() && paint.view.close_confirmation == log.pending {
            log_top = paint.close_question(panel, log_top);
        }
        let log_bottom = paint.composer(panel, &mut ai.prompt, selection.as_deref(), subject.is_some(), provider.is_some(), hc,
            cx.focused() || self.background);
        let body = Rect::new(panel.x, log_top, panel.w, (log_bottom - log_top).max(0.0));
        paint.view.body = body;
        let log_clip = paint.p.clip(body);
        if log.rows.is_empty() {
            paint.empty(body, subject.is_some(), provider.is_some(), ai.settings.lookups);
        } else {
            let width = body.w - 24.0;
            let style = (width, size, paint.p.scale, pal, hc);
            if paint.view.style != Some(style) {
                paint.view.style = Some(style);
                for entry in &mut log.rows { entry.page = None; }
                log.dirty = Some(0);
            }
            if let Some(first) = log.dirty.take() {
                let mut y = first.checked_sub(1).map_or(12.0, |i| {
                    let previous = &log.rows[i];
                    previous.top + previous.page.as_ref().map_or(0.0, |p| p.height) + log::GAP
                });
                for (i, entry) in log.rows.iter_mut().enumerate().skip(first) {
                    let failure = paint.view.draft_failure.as_ref().filter(|(row, ..)| *row == i)
                        .map(|(_, n, action, message)| (*n, *action, message.as_str()));
                    let page = if matches!(entry.row, Row::Answer { .. }) {
                        let page = entry.page.get_or_insert_with(render::Page::new);
                        render::update_answer(paint.p, pal, i, page, &entry.row, width, size, hc, log.streaming == Some(i), failure);
                        page
                    } else {
                        entry.page.get_or_insert_with(|| render::row(paint.p, pal, i, &entry.row, width, size, hc, failure))
                    };
                    entry.top = y;
                    y += page.height + log::GAP;
                }
                log.end = y;
            }
            let typing = busy && log.pending.is_none();
            let extent = log.end + if typing { 20.0 } else { 0.0 };
            log.resize_view(extent, body.h);
            if std::mem::take(&mut paint.view.reveal_pending) { log.reveal_pending(body.h); }
            let first = log.rows.partition_point(|entry| entry.top + entry.page.as_ref().map_or(0.0, |p| p.height) < log.scroll);
            for (i, entry) in log.rows.iter().enumerate().skip(first) {
                let y = body.y + entry.top - log.scroll;
                if y >= body.bottom() { break; }
                let failed = matches!(&entry.row, Row::Step { result, .. } if result.is_error);
                if let Some(page) = &entry.page {
                    paint.items(&page.items, i, 0, (body.x + 12.0, y), body, failed, false);
                }
            }
            if typing && (paint.view.typing_visible || self.background || !cx.anim().animates()) {
                paint.p.text(Face::Semibold, size + 2.0, body.x + 12.0, body.y + log.end - log.scroll + 5.0, "…", pal.muted, 40.0);
            }
            paint.scrollbar(body, extent, log.scroll, false, ScrollId::Log);

        }
        paint.p.restore(log_clip);
        if self.background || cx.focused() {
            let ring = Rect::new(body.x + 4.0, body.y + 4.0, (body.w - 8.0).max(0.0), (body.h - 8.0).max(0.0));
            paint.view.ring(paint.p, &pal, Hit::Transcript, ring);
        }
        paint.p.restore(clip);
        if let Some(menu) = paint.view.menu.as_mut() {
            let from_actions = paint.view.focus == Some(Hit::Actions);
            let menu_area = if from_actions {
                let bottom = paint.view.input.map_or(panel.bottom(), |input| input.rect.bottom() + 7.0);
                let height = (panel.h * 0.6).min(bottom - panel.y);
                Rect::new(panel.x, bottom - height, panel.w, height)
            } else { panel };
            menu.set_high_contrast(hc);
            menu.draw_in(paint.p, &pal, menu_area);
        }
        let (w, h) = cx.size();
        ai.prompt.draw_menu(paint.p, &pal, Rect::new(0.0, 0.0, w, h));
    }

    /// Record the controls after the shell has painted every layer above the assistant.
    pub(in crate::ui::window) fn finish_ai_frame(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame, damage: Rect, covered: Vec<Rect>) {
        let was_ready = self.ai_presented_in(f);
        let (repaint, samples) = self.ai.view.record_geometry(f.assistant, damage, covered, self.ai.prompt.menu_open());
        let hardware = !self.demo_approval_automation();
        self.ai.view.card_samples = samples.into_iter().map(|(hit, rect)| {
            let sample = hardware.then(|| FrameSample::paint_at(p, rect.x + rect.w.min(6.0) / 2.0,
                rect.cy(), cx.scale(), self.col.pal.field));
            (hit, rect, sample)
        }).collect();
        if repaint { cx.request_redraw(f.assistant); }
        if !self.ai_presented_in(f) { return; }
        if std::mem::take(&mut self.ai.view.focus_after_draw) {
            self.ai_focus_pane(cx);
        } else if !was_ready {
            // The shell declares the stops before drawing the content. Register a restored
            // assistant now, before the next F6 can use that earlier order.
            self.declare_focus(f);
        }
        self.sync_ime(cx);
    }

    pub(in crate::ui::window) fn ai_frame_presented(&mut self, cx: &mut Cx<'_, Msg>, report: &mdshared_ui::host::Presented) {
        let visible = report.ok && report.on_screen && !cx.hidden() && !cx.window().is_minimized().unwrap_or(false);
        if report.repeat && visible { return; }
        let demo = self.demo_approval_automation();
        let samples = std::mem::take(&mut self.ai.view.card_samples);
        let verified = samples.into_iter().map(|(hit, rect, sample)| {
            let verified = window_card_on_screen(cx.window(), rect, cx.scale())
                && sample.as_ref().map_or(demo, |sample| sample.verified(cx.window()));
            (hit, rect, verified)
        });
        if self.ai.view.card_presented(visible, verified, InputTime::frame(Instant::now())) { self.ai_redraw(cx); }
    }

    pub(in crate::ui::window) fn ai_window_moved(&mut self, cx: &mut Cx<'_, Msg>) {
        self.ai.view.card_samples.clear();
        self.ai.view.card_presented(false, [], InputTime::frame(Instant::now()));
        if self.ai.open { self.ai_redraw(cx); }
    }

    pub(in crate::ui::window) fn ai_cancel_press(&mut self) { self.ai.view.pressed = None; }

    pub(in crate::ui::window) fn ai_tip(&self, x: f32, y: f32) -> Option<Over<String>> {
        if !self.ai.view.is_presented() { return None; }
        let v = &self.ai.view;
        if v.menu.is_some() || self.ai.prompt.menu_open() || v.covered.iter().any(|r| r.contains(x, y)) { return None; }
        if let Some(hit) = v.hit(x, y) {
            let text = match hit {
                Hit::Close => "Close", Hit::Settings => "Settings", Hit::Reset => "New chat",
                Hit::Provider => "AI service and model", Hit::Effort => "Effort: how long the model may think",
                Hit::Stop => "Stop", Hit::Send => "Send (Enter)", Hit::ClearSelection => "Don't use the highlighted passage",
                Hit::Link(..) => v.links.iter().find(|(key, _)| *key == hit)?.1.as_str(),
                Hit::Navigate(i) => {
                    let Row::Step { result, .. } = &self.ai.log.rows.get(i)?.row else { return None; };
                    result.navigation.as_ref()?.1.as_str()
                }
                _ => "",
            };
            if !text.is_empty() { return Some(Over { key: format!("assistant:{hit:?}"), text: text.into(), anchor: v.rect(hit)? }); }
            if let Hit::Found(row, index) = hit {
                let Row::Step { result, .. } = &self.ai.log.rows.get(row)?.row else { return None; };
                let header = &result.found.get(index)?.header;
                let from = &header["from"][0];
                let author = from["name"].as_str().filter(|s| !s.is_empty()).or_else(|| from["email"].as_str()).unwrap_or("");
                let date = context::short_date(header["receivedAt"].as_str().unwrap_or(""));
                let text = [author, &date].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
                if !text.is_empty() { return Some(Over { key: format!("assistant:{hit:?}"), text, anchor: v.rect(hit)? }); }
            }
        }
        for (key, tip) in [("context", &v.context), ("selection", &v.selection_tip)] {
            if let Some((text, rect)) = tip.as_ref().filter(|(_, r)| r.contains(x, y)) {
                return Some(Over { key: format!("assistant:{key}"), text: text.clone(), anchor: *rect });
            }
        }
        None
    }

    pub(in crate::ui::window) fn ai_has_keyboard(&self) -> bool {
        self.ai.view.is_presented() && self.focus.is_focused(Fid::Assistant) && self.ai.view.focus.is_some()
    }

    pub(in crate::ui::window) fn ai_caret(&self) -> Option<Rect> {
        if self.ai.view.focus == Some(Hit::Prompt) { self.ai.view.caret } else { None }
    }

    pub(in crate::ui::window) fn ai_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> bool {
        if name == TICK {
            let active = self.ai.run.is_some() && self.ai.log.pending.is_none();
            let copied = self.ai.view.copied.is_some_and(|(_, until)| cx.now() < until);
            if !copied { self.ai.view.copied = None; }
            self.ai.view.typing_visible = !self.ai.view.typing_visible;
            self.ai_redraw(cx);
            if self.ai_input_visible(cx) && (active || copied) {
                cx.timer_at(TICK, cx.now() + Duration::from_millis(500));
            }
            return true;
        }
        self.ai_input_visible(cx) && self.ai.view.input.is_some_and(|area| self.ai.prompt.on_timer(cx, area, name).taken())
    }

    fn ai_open_menu(&mut self, cx: &mut Cx<'_, Msg>, hit: Hit) {
        let Some(r) = self.ai.view.rect(hit) else { return; };
        self.ai.prompt.close_menu();
        let items = match hit {
            Hit::Provider => {
                let picked = self.ai.provider();
                self.ai.providers.iter().map(|p| {
                    menu::Item::new(Choice::Provider(p.id.clone()), menu::escape_access(provider_label(p)))
                        .radio(picked.as_ref().is_some_and(|s| s.id == p.id))
                }).collect()
            }
            Hit::Effort => EFFORT.iter().map(|(id, label)| {
                menu::Item::new(Choice::Effort(id), *label).radio(self.ai.settings.effort == *id)
            }).collect(),
            Hit::Actions => {
                let mut items = vec![];
                let usable = self.ai.provider().is_some() && self.ai.run.is_none();
                for (group, actions) in prompts::actions_menu(&self.ai.settings, self.reader.guard.current().is_some()) {
                    items.push(menu::Item::new(Choice::Heading, group).heading());
                    for action in actions {
                        let label = menu::escape_access(&action.label);
                        items.push(menu::Item::new(Choice::Prompt(action), label).enabled(usable).into());
                    }
                }
                items
            }
            _ => return,
        };
        if items.is_empty() { return; }
        let above = hit == Hit::Actions;
        let mut look = crate::ui::elevation::menu_look();
        look.row = 27.0;
        look.text = 12.0;
        look.pad = 4.0;
        let mut menu = menu::Menu::new_marked(items, r.x, if above { r.y } else { r.bottom() }, false)
            .min_width(if above { 230.0 } else { 172.0 }).with_look(look).access_keys(false);
        if above { menu = menu.above(); }
        menu.step(true);
        self.ai.view.menu = Some(menu);
        self.ai.view.menu_press = false;
        self.ai.view.focus = Some(hit);
        self.ai_redraw(cx);
    }

    fn ai_menu_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let Some(menu) = self.ai.view.menu.as_mut() else { return false; };
        let mut close = false;
        let choice = match event {
            Event::Key(k) if k.name == Some(KeyName::Escape) => { close = true; None }
            Event::Key(k) if k.name == Some(KeyName::Up) => { menu.step(false); None }
            Event::Key(k) if k.name == Some(KeyName::Down) => { menu.step(true); None }
            Event::Key(k) if !k.repeat && k.name.as_ref().is_some_and(|n| button::key(n, k.mods)) => menu.chosen(),
            Event::PointerMove { x, y } => { menu.pointer(*x, *y); None }
            Event::Wheel { dy, .. } => { menu.scroll_by(-dy); None }
            Event::Press { x, y, button: Button::Left, .. } => {
                self.ai.view.menu_press = menu.contains(*x, *y);
                close = !self.ai.view.menu_press;
                menu.pointer(*x, *y);
                None
            }
            Event::Release { x, y, button: Button::Left } => {
                let pressed = std::mem::take(&mut self.ai.view.menu_press);
                menu.pointer(*x, *y);
                if pressed && menu.contains(*x, *y) { menu.chosen() } else { None }
            }
            Event::Press { .. } | Event::Focus(false) | Event::PressLost { .. } => { close = true; None }
            Event::Text(_) | Event::Preedit(_) | Event::Key(_) | Event::Release { .. } => None,
            _ => return false,
        };
        if close || choice.is_some() { self.ai.view.menu = None; }
        match choice {
            Some(Choice::Prompt(item)) => self.ai_quick(cx, item),
            Some(Choice::Provider(id)) => self.ai.preferred = Some(id),
            Some(Choice::Effort(effort)) => {
                if self.demo { self.ai.settings.effort = effort.into(); }
                else if let Err(error) = self.ai.settings.save_effort(effort) { self.status = format!("Could not save effort: {error}"); }
            }
            Some(Choice::Heading) | None => {}
        }
        self.ai_redraw(cx);
        true
    }

    fn ai_quick(&mut self, cx: &mut Cx<'_, Msg>, item: MenuItem) {
        if let Some(fill) = item.fill {
            self.ai.prompt.set_text("");
            self.ai.prompt.insert(&fill);
            self.ai.view.focus = Some(Hit::Prompt);
        } else if let Some(prompt) = item.prompt { self.ai_send_text(cx, item.label, prompt); }
    }

    pub(in crate::ui::window) fn ai_reconcile_transfers(&mut self, cx: &mut Cx<'_, Msg>) {
        let log = &mut self.ai.log;
        let log_id = log.id.clone();
        let mut checking = Vec::new();
        for (&i, mail) in &log.undo_mail {
            let Some(log::Entry { row: Row::MailTransfer { change, .. }, .. }) = log.rows.get(i) else { continue; };
            if change.needs_reconcile() && log.reconciling.insert(i) { checking.push((i, mail.clone(), change.clone())); }
        }
        if checking.is_empty() { return; }
        let proxy = cx.proxy();
        std::thread::spawn(move || {
            struct ReconcileHost;
            impl Host for ReconcileHost {
                fn approve(&self, _: &str, _: tools::Approve<'_>, _: &Cancel) -> bool { false }
            }
            for (i, mail, mut change) in checking {
                let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(ReconcileHost), mail, Cancel::new());
                let resolved = change.reconcile(&ctx).is_ok();
                let log_id = log_id.clone();
                proxy.send(Msg::Run(Box::new(move |sh, cx| {
                    if !Arc::ptr_eq(&sh.ai.log.id, &log_id) { return; }
                    sh.ai.log.reconciling.remove(&i);
                    if resolved {
                        sh.ai.log.reconcile_transfer(i, change);
                        sh.ai_redraw(cx);
                    }
                })));
            }
        });
    }

    fn ai_undo_mail(&mut self, cx: &mut Cx<'_, Msg>, i: usize) {
        let change = match self.ai.log.rows.get(i).map(|entry| &entry.row) {
            Some(Row::Step { result, undo_status: None, .. }) => result.mail_change.as_ref(),
            Some(Row::MailTransfer { change, undo_status: None }) => Some(change),
            _ => None,
        };
        let Some(change) = change.filter(|change| change.can_undo()).cloned() else { return; };
        if self.demo {
            self.ai.log.set_undo_status(i, "Undone".into());
            return;
        }
        let Some(mail) = self.ai.log.undo_mail.get(&i).cloned() else { return };
        self.ai.log.set_undo_status(i, "Undoing…".into());
        self.ai_redraw(cx);
        std::thread::spawn(move || {
            struct UndoHost;
            impl Host for UndoHost {
                fn approve(&self, _: &str, _: tools::Approve<'_>, _: &Cancel) -> bool { false }
            }
            let ctx = tools::Ctx::new(&config::Settings::default(), Arc::new(UndoHost), mail.clone(), Cancel::new());
            let status = change.undo(&ctx).map_or_else(|error| error, |()| "Undone".into());
            post::hop(move |sh, cx| {
                if !sh.ai.log.undo_mail.get(&i).is_some_and(|current| Arc::ptr_eq(current, &mail)) { return; }
                sh.ai.log.undo_mail.remove(&i);
                sh.ai.log.set_undo_status(i, status);
                sh.folders_changed(cx);
                sh.ai_redraw(cx);
            });
        });
    }

    fn ai_click(&mut self, cx: &mut Cx<'_, Msg>, hit: Hit) {
        if !self.ai_input_visible(cx) || !self.ai.view.action_ready(hit, self.ai.input, card_delay()) { return; }
        if card_action(hit) && !self.ai.view.rect(hit).is_some_and(|rect| window_card_on_screen(cx.window(), rect, cx.scale())) { return; }
        match hit {
            Hit::Prompt => self.ai.view.focus = Some(Hit::Prompt),
            Hit::Transcript => {}
            Hit::Send => self.ai_send(cx),
            Hit::Stop => {
                self.ai.stop();
                self.ai.view.focus = Some(Hit::Prompt);
            }
            Hit::Close | Hit::ConfirmClose => self.ai_request_close(cx),
            Hit::Reset => self.ai.new_chat(),
            Hit::Settings => {
                self.ai_hide(cx);
                self.go_view(cx, RailItem::Settings);
                if let Some(page) = self.settings_page.as_mut() { page.open_id("ai"); }
            }
            Hit::ClearSelection => {
                self.ai.selection = None;
                self.ai.view.focus = Some(Hit::Prompt);
            }
            Hit::Actions | Hit::Provider | Hit::Effort => self.ai_open_menu(cx, hit),
            Hit::Chip(i) => {
                if let Some(item) = prompts::chips(self.reader.guard.current().is_some()).get(i) {
                    self.ai_quick(cx, MenuItem::from(item));
                }
            }
            Hit::Skip(i) | Hit::Approve(i) => {
                self.ai.log.answer(i, matches!(hit, Hit::Approve(_)));
                self.ai.view.offer_close(None);
                self.ai.view.focus = Some(Hit::Prompt);

                self.ai_wake(cx);
            }
            Hit::Step(i) => self.ai.log.toggle(i),
            Hit::HtmlLinks(i) => self.ai.log.toggle_links(i),
            Hit::Undo(i) => self.ai_undo_mail(cx, i),
            Hit::Found(i, n) => self.ai_open_found(cx, i, n),
            Hit::Navigate(i) => {
                let Some(log::Entry { row: Row::Step { result, .. }, .. }) = self.ai.log.rows.get(i) else { return; };
                let Some((target, _)) = result.navigation.clone() else { return; };
                if let Err(error) = self.ai_navigate(cx, &target) { self.status = error; }
            }
            Hit::Copy(i) => {
                if let Some(text) = self.ai.log.copy_answer(i) { self.ai_copy(cx, hit, text.trim()); }
            }
            Hit::Draft(row, n, action) => self.ai_draft(cx, row, n, action),
            Hit::Link(..) => if let Some((_, href)) = self.ai.view.links.iter().find(|(key, s)| *key == hit && safe_link(s)) {
                crate::platform::open_url(href);
            },
        }
        self.ai_redraw(cx);
    }

    fn ai_copy(&mut self, cx: &mut Cx<'_, Msg>, hit: Hit, text: &str) {
        if mail::copy_to_clipboard(text) {
            self.ai.view.copied = Some((hit, cx.now() + Duration::from_millis(1500)));
            self.ai_wake(cx);
        }
    }

    fn ai_draft(&mut self, cx: &mut Cx<'_, Msg>, row: usize, n: usize, action: DraftAction) {
        let Some(log::Entry { row: Row::Answer { text, reply }, .. }) = self.ai.log.rows.get(row) else { return; };
        let Some(text) = render::draft_text(text, n) else { return; };
        let reply = reply.clone();
        if action == DraftAction::Copy {
            self.ai_copy(cx, Hit::Draft(row, n, action), &text);
            return;
        }
        if self.ai.view.draft_load.is_some() { return; }
        let kind = match action {
            DraftAction::Forward => crate::ui::actions::Kind::Forward,
            DraftAction::ReplyAll => crate::ui::actions::Kind::ReplyAll,
            _ => crate::ui::actions::Kind::Reply,
        };
        let result = match (action, reply) {
            (DraftAction::New, _) => self.assistant_draft_card(cx, &text, None, kind),
            (_, Some(target)) => {
                let id = target.message;
                let sources = self.ai_sources();
                let Some((user, client)) = sources.iter().find(|(_, client)| Login::id_for(client) == id.login) else {
                    return self.ai_draft_error(row, n, action, "The original account is unavailable.".into());
                };
                let shared = (client.account != id.account).then_some(id.account.as_str());
                let source_row = if shared.is_none() && sources.first().is_some_and(|(active, _)| active == user) {
                    id.id.clone()
                } else {
                    crate::unified::row_id(user, shared, &id.id)
                };
                let (user, client) = (user.clone(), client.clone());
                let generation = app::session_gen();
                let token = Arc::new(());
                self.ai.view.draft_load = Some(token.clone());
                std::thread::spawn(move || {
                    let message = client.scoped(&id.account).email_body(&id.id).and_then(|m| {
                        if m["id"] == id.id { Ok(m) } else { Err("The original message is unavailable.".into()) }
                    });
                    post::hop(move |sh, cx| {
                        if !sh.ai.view.draft_load.as_ref().is_some_and(|current| Arc::ptr_eq(current, &token)) { return; }
                        sh.ai.view.draft_load = None;
                        if !sh.ai_input_visible(cx) || !app::is_current(generation) { return; }
                        let result = if crate::unified::cached_client(&user).is_some_and(|current| Arc::ptr_eq(&client, &current)) {
                            message.and_then(|m| sh.assistant_draft_card(cx, &text, Some((&source_row, &m)), kind))
                        } else {
                            Err("The original account is unavailable.".into())
                        };
                        if let Err(error) = result { sh.ai_draft_error(row, n, action, error); }
                        sh.ai_redraw(cx);
                    });
                });
                return;
            }
            _ => Err("The original message is unavailable.".into()),
        };
        if let Err(error) = result { self.ai_draft_error(row, n, action, error); }
    }

    fn ai_draft_error(&mut self, row: usize, n: usize, action: DraftAction, error: String) {
        self.ai.view.draft_failure = Some((row, n, action, self.ai.log.safe_text(&error)));
        self.ai.log.rows[row].page = None;
        self.ai.log.dirty = Some(self.ai.log.dirty.map_or(row, |old| old.min(row)));
    }

    fn ai_open_found(&mut self, cx: &mut Cx<'_, Msg>, i: usize, n: usize) {
        let Some(log::Entry { row: Row::Step { result, .. }, .. }) = self.ai.log.rows.get(i) else { return; };
        let Some(found) = result.found.get(n) else { return; };
        let target = NavigationTarget::Message(found.message.clone());
        if let Err(error) = self.ai_navigate(cx, &target) { self.status = error; }
    }

    fn ai_scroll_to(&mut self, id: ScrollId, offset: f32) {
        if id == ScrollId::Log { self.ai.log.scroll = offset; }
        else { self.ai.view.offsets.insert(id, offset); }
    }

    fn ai_drag_bar(&mut self, bar: Scrollbar, value: f32) {
        let offset = if bar.horizontal {
            scroll::offset_for_hthumb(bar.track, bar.thumb.w, value, bar.extent, bar.area.w)
        } else {
            scroll::offset_for_thumb(bar.track, bar.thumb.h, value, bar.extent, bar.area.h)
        };
        self.ai_scroll_to(bar.id, offset);
    }

    fn ai_text(&self, piece: Piece) -> Option<&render::Text> {
        let items = &self.ai.log.rows.get(piece.0)?.page.as_ref()?.items;
        let items = if piece.1 == 0 { items } else {
            let render::Shape::Scroll { children, .. } = &items.get(piece.1 - 1)?.shape else { return None; };
            children
        };
        if let render::Shape::Text(text) = &items.get(piece.2)?.shape { Some(text) } else { None }
    }

    fn ai_select(&mut self, x: f32, y: f32, clicks: u32) {
        let existing = self.ai.view.selected.filter(|_| clicks == 0);
        let view = &self.ai.view;
        let found = if let Some(selection) = existing {
            let (anchor, _) = selection.anchor;
            let across_lines = anchor.1.checked_sub(1).and_then(|i| {
                self.ai.log.rows.get(anchor.0)?.page.as_ref()?.items.get(i)
            }).is_some_and(|i| matches!(i.shape, render::Shape::Scroll { ordered_lines: true, .. }));
            if across_lines {
                view.text.iter().filter(|(piece, _, _)| (piece.0, piece.1) == (anchor.0, anchor.1))
                    .min_by(|(_, _, a), (_, _, b)| {
                        let distance = |r: &Rect| (r.y - y).max(y - r.bottom()).max(0.0);
                        distance(a).total_cmp(&distance(b))
                    })
            } else {
                view.text.iter().find(|(piece, _, _)| *piece == anchor)
            }
        } else {
            view.text.iter().rev().find(|(_, _, visible)| visible.contains(x, y))
        };
        let Some((piece, rect, _)) = found.copied() else { return; };
        let Some(text) = self.ai_text(piece) else { return; };
        let scale = view.style.map_or(1.0, |(_, _, scale, _, _)| scale);
        let (x, y) = ((x - rect.x) * scale, (y - rect.y) * scale);
        let cursor = TextCursor::from_point(&text.layout, x, y).index();
        let (a, b) = match clicks {
            0 => (cursor, cursor),
            2 => {
                let range = Selection::word_from_point(&text.layout, x, y).text_range();
                (range.start, range.end)
            }
            3 => (0, text.text.len()),
            _ => (cursor, cursor),
        };
        if clicks > 0 { self.ai.view.selecting = true; }
        self.ai.view.selected = Some(TextSelection {
            anchor: existing.map_or((piece, a), |s| s.anchor), end: (piece, b),
        });
    }

    fn ai_transcript_key(&mut self, cx: &mut Cx<'_, Msg>, k: &KeyPress) -> bool {
        let Some(name) = k.name.as_ref() else { return false; };
        if *name == KeyName::Tab && !k.mods.ctrl && !k.mods.alt {
            let v = &mut self.ai.view;
            if k.mods.shift && v.focus == Some(Hit::Prompt)
                && self.ai.log.pending.is_some_and(|i| v.rect(Hit::Approve(i)).is_none()) {
                v.reveal_pending = true;
                return true;
            }
            let guard_time = card_delay();
            let mut order = v.hit_rects.iter().map(|(h, _)| *h)
                .filter(|h| v.action_ready(*h, self.ai.input, guard_time)).collect::<Vec<_>>();
            // Header and transcript are drawn around the composer; tab in reading order.
            order.sort_by(|a, b| {
                let ar = v.rect(*a).unwrap_or_default();
                let br = v.rect(*b).unwrap_or_default();
                ar.y.total_cmp(&br.y).then_with(|| ar.x.total_cmp(&br.x))
            });
            let next = v.focus.and_then(|hit| order.iter().position(|h| *h == hit))
                .and_then(|i| if k.mods.shift { i.checked_sub(1) } else { Some(i + 1) });
            v.focus = next.and_then(|i| order.get(i)).copied().or_else(|| {
                (v.focus == Some(Hit::Transcript)).then(|| if k.mods.shift { Hit::Close } else { Hit::Prompt })
            });
            return v.focus.is_some();
        }
        if k.mods.ctrl && matches!(name, KeyName::Char('c' | 'C')) {
            if let Some(selection) = self.ai.view.selected {
                let text = selection.copy(|piece| Some(self.ai_text(piece)?.text.as_str()));
                if !text.is_empty() { let _ = mail::copy_to_clipboard(&text); }
                return true;
            }
        }
        if let Some(hit) = self.ai.view.keyboard_action(k, self.ai.input, card_delay()) {
            self.ai_click(cx, hit);
            return true;
        }
        if self.ai.view.focus == Some(Hit::Prompt) { return false; }
        let delta = match name {
            KeyName::PageDown => self.ai.view.body.h * 0.9, KeyName::PageUp => -self.ai.view.body.h * 0.9,
            KeyName::Down => 32.0, KeyName::Up => -32.0,
            KeyName::End => f32::INFINITY, KeyName::Home => f32::NEG_INFINITY,
            _ => return false,
        };
        self.ai.log.scroll_by(delta);
        true
    }

    fn ai_finish_grip(&mut self, cx: &mut Cx<'_, Msg>, released: bool) {
        if let Some(width) = self.ai.view.finish_drag(released) {
            self.saved.assistant_width = Some(width);
            self.save_layout(cx);
        }
        cx.request_redraw_all();
    }

    pub(in crate::ui::window) fn ai_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if cx.hidden() || self.modal_open() || self.menu.is_some() || self.cal_modal() { return false; }
        // Escape does not hit-test. An assistant that still owns the keyboard keeps its
        // Escape rules while a resize is waiting for its new geometry to be painted.
        if let Some(repeat) = assistant_escape(self.focus.focused(), event) {
            if self.ai_menu_event(cx, event) { return true; }
            if !self.ai.view.handles_escape(&self.ai.prompt) {
                if let Some(area) = self.ai.view.input {
                    self.ai.prompt.on_event(cx, area, true, event);
                }
                self.ai_redraw(cx);
            } else if !repeat {
                if self.ai.view.escape(self.ai.log.pending.is_some()) {
                    self.ai_hide(cx);
                    cx.request_redraw_all();
                } else {
                    crate::ui::textin::cancel_area(cx, &mut self.ai.prompt);
                    cx.set_ime_focus(None);
                    self.ai_redraw(cx);
                }
            }
            return true;
        }
        if let Event::Key(k) = event {
            if matches!(k.name, Some(KeyName::Char('y' | 'Y'))) && k.mods.ctrl && k.mods.shift && !k.mods.alt {
                if !k.repeat { self.ai_toggle(cx); }
                return true;
            }
        }
        let f = self.frame(cx);
        if self.side.dragging() || self.list.dragging() { return false; }
        if self.ai.view.pointer_covered(event, self.pointer) {
            if matches!(event, Event::Press { .. } | Event::Release { .. }) { self.ai_cancel_press(); }
            return false;
        }
        if !self.ai_presented_in(&f) {
            if self.ai.view.grip.is_some() && matches!(event,
                Event::Release { button: Button::Left, .. } | Event::PressLost { button: Button::Left }) {
                self.ai_finish_grip(cx, matches!(event, Event::Release { .. }));
                return true;
            }
            return false;
        }
        let has_keyboard = self.ai_has_keyboard();
        if matches!(event, Event::Key(k) if k.name == Some(KeyName::F(6))) {
            if let Event::Key(k) = event {
                if has_keyboard { self.focus_next_pane(cx, k.mods.shift); }
            }
            return has_keyboard;
        }
        if self.ai_menu_event(cx, event) { return true; }
        if self.ai.view.input.is_none() {
            return (has_keyboard && matches!(event, Event::Key(_) | Event::Text(_) | Event::Preedit(_)))
                || matches!(event, Event::Press { x, y, .. } | Event::Release { x, y, .. } if f.assistant.contains(*x, *y));
        }
        let pointer = self.pointer;
        let command_focus = has_keyboard && self.ai.view.focus == Some(Hit::Prompt);
        let resizing = self.ai.view.grip.is_some();
        let area = self.ai.view.input;
        let is_prompt_press = matches!(event, Event::Press { x, y, .. } if area.is_some_and(|a| a.rect.contains(*x, *y)));
        if is_prompt_press {
            self.focus.focus(Fid::Assistant);
            self.ai.view.focus = Some(Hit::Prompt);
        }
        if command_focus && !self.ai.prompt.menu_open() {
            if let Event::Key(k) = event {
                if k.name == Some(KeyName::Enter) {
                    match input_enter(k.mods, self.ai.view.ime || self.ai.prompt.preedit().is_some(), k.repeat) {
                        Enter::Send => self.ai_send(cx),
                        Enter::Newline => { self.ai.prompt.insert("\n"); }
                        Enter::Composing | Enter::Ignore => {}
                    }
                    self.ai_redraw(cx);
                    return true;
                }
            }
        }
        if let Some(area) = area {
            if self.ai.view.focus == Some(Hit::Prompt) {
                match event {
                    Event::ImeEnabled => self.ai.view.ime = true,
                    Event::ImeDisabled | Event::Focus(false) => self.ai.view.ime = false,
                    _ => {}
                }
            }
            let took = !resizing && self.ai.prompt.on_event(cx, area, self.ai.view.focus == Some(Hit::Prompt), event).taken();
            if took {
                if matches!(event, Event::PointerMove { .. }) && area.rect.contains(pointer.0, pointer.1) { cx.set_cursor(Cursor::Text); }
                self.ai_redraw(cx);
                return true;
            }
        }
        match *event {
            Event::Press { x, y, button: Button::Left, clicks, .. } if f.assistant_grip.contains(x, y) => {
                if clicks == 2 {
                    self.saved.assistant_width = Some(layout::ASSISTANT_DEFAULT);
                    self.save_layout(cx);
                } else { self.ai.view.grip = Some(Grip { offset: x - f.assistant.x, width: None }); }
                cx.request_redraw_all();
            }
            Event::PointerMove { x, .. } if resizing => {
                let grip = self.ai.view.grip.as_mut().unwrap();
                let wanted = layout::assistant_width(f.assistant.right() - x + grip.offset);
                if grip.width != Some(wanted) {
                    grip.width = Some(wanted);
                    cx.request_redraw_all();
                }
                cx.set_cursor(Cursor::ResizeEw);
            }
            Event::Release { button: Button::Left, .. } | Event::PressLost { button: Button::Left } if resizing => {
                self.ai_finish_grip(cx, matches!(event, Event::Release { .. }));
            }
            Event::PointerMove { x, y } if f.assistant_grip.contains(x, y) => cx.set_cursor(Cursor::ResizeEw),
            Event::Key(ref k) if has_keyboard => {
                if !self.ai_transcript_key(cx, k) {
                    if self.ai.view.focus.is_none() { cx.set_ime_focus(None); }
                    self.ai_redraw(cx);
                    return self.ai.view.focus.is_some();
                }
            }
            Event::Press { x, y, button: Button::Left, clicks, .. } if f.assistant.contains(x, y) => {
                if let Some(bar) = self.ai.view.bars.iter().rev()
                    .find(|b| self.ai.view.body.contains(x, y) && b.track.contains(x, y)).copied() {
                    let (pointer, start, half) = if bar.horizontal { (x, bar.thumb.x, bar.thumb.w / 2.0) } else { (y, bar.thumb.y, bar.thumb.h / 2.0) };
                    let grab = if bar.thumb.contains(x, y) { pointer - start } else { half };
                    self.ai.view.bar_drag = Some((bar.id, grab));
                    self.ai_drag_bar(bar, pointer - grab);
                } else {
                    let hit = self.ai.view.hit(x, y);
                    self.ai.view.press_hit(hit, clicks, self.ai.input, card_delay());
                    if self.ai.view.focus.is_some() { self.focus.focus(Fid::Assistant); }
                    self.ai.view.selected = None;
                    if hit.is_none() || matches!(hit, Some(Hit::Link(..))) { self.ai_select(x, y, clicks); }
                }
            }
            Event::PointerMove { x, y } if self.ai.view.bar_drag.is_some() => {
                let (id, grab) = self.ai.view.bar_drag.unwrap();
                if let Some(bar) = self.ai.view.bars.iter().find(|b| b.id == id).copied() {
                    self.ai_drag_bar(bar, (if bar.horizontal { x } else { y }) - grab);
                }
            }
            Event::PointerMove { x, y } if self.ai.view.selecting => {
                self.ai_select(x, y, 0);
                cx.set_cursor(Cursor::Text);
            }
            Event::PointerMove { x, y } if f.assistant.contains(x, y) => {
                if self.hover.is_some() { self.drop_hover(cx); }
                let cursor = if self.ai.view.hit(x, y).is_some() { Cursor::Hand }
                    else if self.ai.view.text.iter().any(|(_, _, r)| r.contains(x, y)) { Cursor::Text }
                    else { Cursor::Default };
                cx.set_cursor(cursor);
            }
            Event::Release { x, y, button: Button::Left } if f.assistant.contains(x, y) || self.ai.view.pressed.is_some()
                || self.ai.view.selecting || self.ai.view.bar_drag.is_some() => {
                if let Some(hit) = self.ai.view.release_hit(x, y, self.ai.input, card_delay()) {
                    self.ai_click(cx, hit);
                }
                self.ai.view.selecting = false;
                self.ai.view.bar_drag = None;
            }
            Event::Wheel { dx, dy, .. } if f.assistant.contains(pointer.0, pointer.1) => {
                let bar = self.ai.view.bars.iter().rev().find(|b| b.id != ScrollId::Log && b.area.contains(pointer.0, pointer.1)
                    && if b.horizontal { dx != 0.0 } else { dy != 0.0 }).copied();
                let mut used = false;
                if let Some(bar) = bar {
                    let before = self.ai.view.offsets.get(&bar.id).copied().unwrap_or(0.0);
                    let offset = (before - if bar.horizontal { dx } else { dy }).clamp(0.0, bar.max);
                    self.ai_scroll_to(bar.id, offset);
                    used = offset != before || bar.horizontal;
                }
                if !used && self.ai.view.body.contains(pointer.0, pointer.1) { self.ai.log.scroll_by(-dy); }
            }
            Event::Text(_) | Event::Preedit(_) if has_keyboard => {}
            // The rail toggles on release and uses the panel's current keyboard focus.
            Event::Press { x, y, button: Button::Left, .. }
                if matches!(self.target(cx, x, y), Some(Target::Rail(RailItem::Assistant) | Target::AssistantDrawer)) => return false,
            Event::Press { .. } | Event::ChildFocus(Some(_)) => {
                if has_keyboard {
                    self.ai_leave_keyboard(cx);
                    self.ai_release_focus();
                    self.ai_redraw(cx);
                }
                return false;
            }
            Event::Focus(false) | Event::PressLost { .. } => {
                if self.ai.view.grip.take().is_some() { cx.request_redraw_all(); }
                self.ai.view.pressed = None;
                self.ai.view.selecting = false;
                self.ai.view.bar_drag = None;
                return false;
            }
            _ => return false,
        }
        self.ai_redraw(cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_joins_selected_code_lines_without_losing_line_breaks() {
        let selection = TextSelection { anchor: (Piece(1, 2, 3), 2), end: (Piece(1, 2, 1), 4) };
        let lines = ["language", "one two", "", "three"];
        assert_eq!(selection.copy(|piece| lines.get(piece.2).copied()), "two\n\nth");
    }

    fn activation_key(name: KeyName) -> KeyPress {
        KeyPress { name: Some(name), mods: Mods::default(), text: None, repeat: false }
    }

    #[test]
    fn queued_card_input_needs_two_verified_frames_and_the_original_timestamp() {
        let now = Instant::now();
        let guard = Duration::from_millis(600);
        let panel = Rect::new(0.0, 0.0, 300.0, 500.0);
        let rect = Rect::new(10.0, 10.0, 40.0, 20.0);
        let hit = Hit::Approve(0);
        let mut view = View { focus: Some(hit), ..View::default() };
        view.add(hit, rect, true);
        let enter = activation_key(KeyName::Enter);
        let frame_tick = u32::MAX - 100;
        let later = now + guard * 4;
        let input = |tick| Some(InputTime::new(later, Some(tick)));
        assert!(!view.record_geometry(panel, panel, vec![], false).1.is_empty());
        assert_eq!(view.keyboard_action(&enter, input(1_000), guard), None);
        assert!(!view.card_presented(true, [(hit, rect, false)], InputTime::new(now, Some(frame_tick))));
        let first = now + Duration::from_millis(10);
        view.record_geometry(panel, panel, vec![], false);
        assert!(view.card_presented(true, [(hit, rect, true)], InputTime::new(first, Some(frame_tick - 10))));
        assert_eq!(view.keyboard_action(&enter, input(1_000), guard), None);
        let second = first + Duration::from_millis(10);
        view.record_geometry(panel, panel, vec![], false);
        assert!(!view.card_presented(true, [(hit, rect, true)], InputTime::new(second, Some(frame_tick))));
        for tick in [frame_tick - 1, frame_tick, frame_tick.wrapping_add(599)] {
            assert_eq!(view.keyboard_action(&enter, input(tick), guard), None);
            view.press_hit(Some(hit), 1, input(tick), guard);
            assert_eq!(view.release_hit(15.0, 15.0, input(1_000), guard), None);
        }
        assert_eq!(view.keyboard_action(&enter, None, guard), None);
        assert_eq!(view.keyboard_action(&enter, input(1_000), guard), Some(hit));
        view.press_hit(Some(hit), 1, input(1_000), guard);
        assert_eq!(view.release_hit(15.0, 15.0, input(frame_tick - 1), guard), None);
        view.press_hit(Some(hit), 1, input(1_000), guard);
        assert_eq!(view.release_hit(15.0, 15.0, input(1_010), guard), Some(hit));
    }

    #[test]
    fn new_approval_cannot_inherit_focus_or_a_held_press() {
        let now = Instant::now();
        let guard = Duration::from_millis(500);
        let panel = Rect::new(0.0, 0.0, 300.0, 500.0);
        let rect = Rect::new(10.0, 10.0, 40.0, 20.0);
        let confirm = Hit::Approve(2);
        let enter = activation_key(KeyName::Enter);
        let mut view = View { focus: Some(Hit::Prompt), ..View::default() };
        view.add(confirm, rect, true);
        view.press_hit(Some(confirm), 1, Some(InputTime::new(now, None)), guard);
        view.record_draw(panel, panel, now + Duration::from_millis(10), vec![], false);
        assert_eq!(view.focus, Some(Hit::Prompt));
        assert!(view.pressed.is_none());
        view.press_hit(Some(confirm), 1, Some(InputTime::new(now + guard, None)), guard);
        assert_eq!(view.focus, Some(Hit::Prompt));
        assert!(view.pressed.is_none());
        assert_eq!(view.keyboard_action(&enter, Some(InputTime::new(now + guard * 2, None)), guard), None);
        view.focus = Some(confirm); // explicit Tab navigation
        assert_eq!(view.keyboard_action(&enter, Some(InputTime::new(now + guard, None)), guard), None);
        assert_eq!(view.keyboard_action(&enter, Some(InputTime::new(now + guard * 2, None)), guard), Some(confirm));
        assert!(view.pressed.is_none()); // holding through the grace period never arms a click
        view.press_hit(Some(confirm), 1, Some(InputTime::new(now + guard * 2, None)), guard);
        assert_eq!(view.pressed, Some(confirm));
    }

    #[test]
    fn a_point_on_screen_cannot_arm_an_approval_that_extends_past_the_client_or_monitor() {
        let now = Instant::now();
        let panel = Rect::new(0.0, 0.0, 280.0, 500.0);
        let button = Rect::new(70.0, 20.0, 20.0, 16.0);
        let monitor = [(-100, 0, 100, 80), (10, 0, 100, 80)];
        let fit = |client_width, offset| card_on_screen(button, 1.25, offset, (client_width, 120), monitor);
        let approve = Hit::Approve(0);
        let mut view = View { focus: Some(approve), ..View::default() };
        view.add(approve, button, true);
        // The left-side sample can still fit when the right edge clips or crosses a monitor gap.
        for (client_width, origin) in [(105, (-125, 0)), (120, (-100, 0))] {
            for _ in 0..2 {
                assert_eq!(view.record_geometry(panel, panel, vec![], false).1, vec![(approve, button)]);
                view.card_presented(true, [(approve, button, fit(client_width, origin))], InputTime::new(now, None));
            }
            assert!(!fit(client_width, origin));
            assert_eq!(view.keyboard_action(&activation_key(KeyName::Enter),
                Some(InputTime::new(now + Duration::from_secs(2), None)), Duration::from_millis(500)), None);
        }
        assert!(fit(120, (-125, 0)));
    }

    #[test]
    fn a_visible_control_cannot_arm_approve_with_its_own_sample() {
        let now = Instant::now();
        let guard = Duration::from_millis(500);
        let panel = Rect::new(0.0, 0.0, 280.0, 500.0);
        let approve = Hit::Approve(0);
        let skip = Hit::Skip(0);
        let approve_rect = Rect::new(10.0, 200.0, 90.0, 26.0);
        let skip_rect = Rect::new(110.0, 240.0, 90.0, 26.0);
        let mut view = View { focus: Some(approve), ..View::default() };
        view.add(approve, approve_rect, true);
        view.add(skip, skip_rect, true);
        for tick in [1000, 1100] {
            let (_, samples) = view.record_geometry(panel, panel, vec![], false);
            assert_eq!(samples.len(), 2);
            view.card_presented(true, samples.into_iter().map(|(hit, rect)| (hit, rect, hit == skip)),
                InputTime::new(now, Some(tick)));
        }
        let enter = activation_key(KeyName::Enter);
        let hardware = Some(InputTime::new(now + Duration::from_secs(2), Some(3000)));
        assert_eq!(view.keyboard_action(&enter, hardware, guard), None);
        view.focus = Some(skip);
        assert_eq!(view.keyboard_action(&enter, hardware, guard), Some(skip));
    }

    #[test]
    fn an_offscreen_present_disarms_a_focused_approval_even_without_a_sample() {
        let now = Instant::now();
        let guard = Duration::from_millis(500);
        let panel = Rect::new(0.0, 0.0, 280.0, 500.0);
        let button = Rect::new(10.0, 70.0, 90.0, 26.0);
        let approve = Hit::Approve(0);
        let enter = activation_key(KeyName::Enter);
        let mut sh = Shell::new(false);
        sh.ai.open = true;
        let (card, reply) = approval_event("Send a message", tools::Approve {
            report_after: false, html_links: None, name: "send_message", details: None,
            confirm_label: None, always: true, danger: true,
        });
        sh.ai.event(card);
        let reply = reply.unwrap();
        let view = &mut sh.ai.view;
        view.add(approve, button, true);
        view.record_draw(panel, panel, now, vec![], false);
        view.focus = Some(approve);
        let hardware = |seconds| Some(InputTime::new(now + Duration::from_secs(seconds), Some(1000 * seconds as u32)));
        assert_eq!(view.keyboard_action(&enter, hardware(2), guard), Some(approve));
        view.press_hit(Some(approve), 1, hardware(2), guard);
        assert_eq!(view.pressed, Some(approve));

        let offscreen = now + Duration::from_secs(3);
        let (_, sample) = view.record_geometry(panel, Rect::new(0.0, 0.0, 20.0, 20.0), vec![], false);
        assert!(sample.is_empty());
        view.card_presented(false, [], InputTime::new(offscreen, Some(3000)));
        assert_eq!(view.focus, Some(approve));
        assert_eq!(view.pressed, None);
        assert_eq!(view.keyboard_action(&enter, hardware(4), guard), None);
        assert_eq!(sh.ai.log.pending, Some(0));
        assert_eq!(reply.try_recv(), Err(mpsc::TryRecvError::Empty));

        for (seconds, ready) in [(5, false), (6, true)] {
            assert!(!view.record_geometry(panel, panel, vec![], false).1.is_empty());
            view.card_presented(true, [(approve, button, true)], hardware(seconds).unwrap());
            assert_eq!(view.keyboard_action(&enter, hardware(seconds + 1), guard), ready.then_some(approve));
        }
        assert!(!view.record_geometry(panel, panel, vec![], false).1.is_empty(), "repaint of an armed control is sampled");
        view.card_presented(true, [(approve, button, false)], hardware(8).unwrap());
        assert_eq!(view.keyboard_action(&enter, hardware(9), guard), None);
    }

    #[test]
    fn synthetic_input_in_live_automation_leaves_approval_pending() {
        let now = Instant::now();
        let guard = Duration::from_millis(500);
        let panel = Rect::new(0.0, 0.0, 280.0, 500.0);
        let button = Rect::new(10.0, 70.0, 90.0, 26.0);
        let approve = Hit::Approve(0);
        let enter = activation_key(KeyName::Enter);
        let mut sh = Shell::new(false);
        sh.background = true;
        sh.session = Session::Live {
            client: std::sync::Arc::new(crate::jmap::Client::fake("https://mail.test", "a", &[], |_| unreachable!())),
            user: "reader@example.test".into(),
        };
        sh.ai.open = true;
        let (approval, reply) = approval_event("Send a message", tools::Approve {
            report_after: false, html_links: None, name: "send_message", details: None,
            confirm_label: None, always: true, danger: true,
        });
        sh.ai.event(approval);
        let reply = reply.unwrap();
        sh.ai.view.add(approve, button, true);
        sh.ai.view.record_draw(panel, panel, now, vec![], false);
        sh.ai.view.focus = Some(approve);
        let late = now + guard * 2;
        let synthetic = sh.approval_input_time(late, None);
        assert!(!sh.demo_approval_automation());
        assert_eq!(sh.ai.view.keyboard_action(&enter, synthetic, guard), None);
        sh.ai.view.press_hit(Some(approve), 1, synthetic, guard);
        assert_eq!(sh.ai.view.release_hit(15.0, 75.0, synthetic, guard), None);
        assert_eq!(sh.ai.log.pending, Some(0));
        assert_eq!(reply.try_recv(), Err(mpsc::TryRecvError::Empty));
        let hardware = sh.approval_input_time(late, Some(InputTime::new(late, Some(10_000))));
        assert_eq!(sh.ai.view.keyboard_action(&enter, hardware, guard), Some(approve));

        sh.session = Session::Demo { account: 0 };
        let automation = sh.approval_input_time(late, None);
        assert!(sh.demo_approval_automation());
        assert_eq!(sh.ai.view.keyboard_action(&enter, automation, guard), Some(approve));
    }

    #[test]
    fn hidden_approval_cannot_take_enter_space_or_an_old_click() {
        let now = Instant::now();
        let guard = Duration::from_millis(500);
        let panel = Rect::new(420.0, 0.0, 280.0, 500.0);
        let button = Rect::new(451.0, 70.0, 90.0, 26.0);
        let approve = Hit::Approve(0);

        for dpi_settling in [false, true] {
            let mut sh = Shell::new(true);
            sh.session = Session::Demo { account: 0 };
            sh.ai.open = true;
            let (approval, reply) = approval_event("Send a message", tools::Approve {
                report_after: false, html_links: None, name: "send_message", details: None, confirm_label: None, always: true, danger: true,
            });
            sh.ai.event(approval);
            let reply = reply.unwrap();
            sh.ai.view.add(approve, button, true);
            sh.ai.view.record_draw(panel, panel, now, vec![], false);
            sh.ai.view.press_hit(Some(approve), 1, Some(InputTime::new(now + guard, None)), guard);
            assert_eq!(sh.ai.view.pressed, Some(approve));
            assert_eq!(sh.ai.view.focus, Some(approve));
            assert!(sh.ai.view.presented_in(panel));
            let narrow_room = layout::ASSISTANT_MIN - 1.0;
            if !dpi_settling { assert!(sh.ai.sync_width(narrow_room)); }
            // At the Scale notification, the width preference is unchanged, but the
            // temporary logical size still has no slot that can paint the assistant.
            assert_eq!(sh.ai.width_hidden, !dpi_settling);
            assert!(!sh.ai_fits_layout(narrow_room));
            assert!(!sh.ai.view.presented_in(Rect::default()));
            sh.ai.view.forget_unplaced_panel(Rect::default());
            assert!(sh.ai.view.focus.is_none());

            for key in [KeyName::Enter, KeyName::Space] {
                assert_eq!(sh.ai.view.keyboard_action(&activation_key(key), Some(InputTime::new(now + guard, None)), guard), None);
            }
            assert_eq!(sh.ai.view.release_hit(460.0, 75.0, Some(InputTime::new(now + guard, None)), guard), None);
            sh.ai.view.press_hit(Some(approve), 1, Some(InputTime::new(now + guard, None)), guard);
            assert_eq!(sh.ai.view.release_hit(460.0, 75.0, Some(InputTime::new(now + guard, None)), guard), None);
            assert!(sh.ai.open);
            assert_eq!(sh.ai.log.pending, Some(0));
            assert_eq!(reply.try_recv(), Err(mpsc::TryRecvError::Empty));

            sh.ai.view.add(approve, button, true);
            sh.ai.view.record_draw(panel, panel, now + guard * 2, vec![], false);
            sh.ai.view.focus = Some(approve);
            let space = activation_key(KeyName::Space);
            assert_eq!(sh.ai.view.keyboard_action(&space, Some(InputTime::new(now + guard * 2, None)), guard), None);
            assert_eq!(sh.ai.view.keyboard_action(&space, Some(InputTime::new(now + guard * 3, None)), guard), Some(approve));
        }
    }

    #[test]
    fn foreground_overlays_disarm_the_covered_card_and_only_it() {
        let now = Instant::now();
        let guard = Duration::from_millis(500);
        let panel = Rect::new(0.0, 0.0, 300.0, 500.0);
        let button = Rect::new(20.0, 250.0, 90.0, 26.0);
        let separate = Rect::new(150.0, 250.0, 90.0, 26.0);
        let approve = Hit::Approve(0);
        let draft = Hit::Draft(1, 0, DraftAction::Reply);
        let overlay = Rect::new(100.0, 248.0, 12.0, 30.0);
        let mut view = View::default();
        view.add(approve, button, true);
        view.add(draft, separate, true);
        view.record_draw(panel, panel, now, vec![], false);
        view.press_hit(Some(approve), 1, Some(InputTime::new(now + guard, None)), guard);
        assert_eq!(view.pressed, Some(approve));
        view.record_draw(panel, overlay, now + guard, vec![overlay], false);
        assert!(view.pressed.is_none());
        assert!(view.action_ready(draft, Some(InputTime::new(now + guard, None)), guard));
        // Even a click outside the overlay cannot activate a partly covered control.
        assert!(!view.action_ready(approve, Some(InputTime::new(now + guard, None)), guard));
        assert_eq!(view.keyboard_action(&activation_key(KeyName::Enter), Some(InputTime::new(now + guard, None)), guard), None);
        assert!(view.record_draw(panel, overlay, now + guard * 2, vec![], false));
        assert!(!view.action_ready(approve, Some(InputTime::new(now + guard * 2, None)), guard));
        assert!(!view.record_draw(panel, panel, now + guard * 2, vec![], false));
        assert!(view.action_ready(approve, Some(InputTime::new(now + guard * 3, None)), guard));
    }

    #[test]
    fn releasing_after_scrolling_an_approval_out_and_back_needs_a_new_press() {
        let now = Instant::now();
        let guard = Duration::from_millis(500);
        let panel = Rect::new(0.0, 0.0, 300.0, 500.0);
        let button = Rect::new(20.0, 250.0, 90.0, 26.0);
        let approve = Hit::Approve(0);
        let mut view = View::default();
        view.add(approve, button, true);
        view.record_draw(panel, panel, now, vec![], false);
        view.press_hit(Some(approve), 1, Some(InputTime::new(now + guard, None)), guard);
        assert_eq!(view.pressed, Some(approve));
        view.hit_rects.clear();
        view.record_draw(panel, panel, now + guard * 2, vec![], false);
        view.add(approve, button, true);
        view.record_draw(panel, panel, now + guard * 3, vec![], false);
        assert!(view.action_ready(approve, Some(InputTime::new(now + guard * 4, None)), guard));
        assert_eq!(view.release_hit(28.0, 258.0, Some(InputTime::new(now + guard * 4, None)), guard), None);
        view.press_hit(Some(approve), 1, Some(InputTime::new(now + guard * 4, None)), guard);
        assert_eq!(view.release_hit(28.0, 258.0, Some(InputTime::new(now + guard * 4, None)), guard), Some(approve));
    }

    #[test]
    fn escape_belongs_to_the_focused_assistant_with_stale_geometry() {
        let mut sh = Shell::new(true);
        sh.focus.focus(Fid::Assistant);
        let mut view = View::default();
        let panel = Rect::new(420.0, 0.0, 280.0, 500.0);
        view.record_draw(panel, panel, Instant::now(), vec![], false);
        assert!(!view.presented_in(Rect::new(420.0, 0.0, 285.0, 500.0)));
        let escape = Event::Key(activation_key(KeyName::Escape));
        assert_eq!(assistant_escape(sh.focus.focused(), &escape), Some(false));
        view.focus = Some(Hit::Approve(0));
        assert!(!view.escape(true));
        assert_eq!(view.focus, Some(Hit::Transcript));
        assert!(!view.escape(true));
        sh.focus.focus(Fid::Reader);
        assert_eq!(assistant_escape(sh.focus.focused(), &escape), None);
    }

    #[test]
    fn a_card_control_needs_paint_and_a_fresh_delay_after_scrolling_into_view() {
        let now = Instant::now();
        let guard = Duration::from_millis(500);
        let panel = Rect::new(0.0, 0.0, 300.0, 500.0);
        let rect = Rect::new(20.0, 250.0, 60.0, 30.0);
        let mut view = View::default();
        let hit = Hit::Draft(0, 0, DraftAction::Reply);
        view.record_draw(panel, panel, now, vec![], false);
        view.add(hit, rect, true);
        view.record_draw(panel, Rect::new(0.0, 0.0, 300.0, 80.0), now, vec![], false);
        assert!(!view.action_ready(hit, Some(InputTime::new(now + guard, None)), guard));
        view.record_draw(panel, rect, now + guard, vec![], false);
        assert!(!view.action_ready(hit, Some(InputTime::new(now + guard, None)), guard));
        assert!(view.action_ready(hit, Some(InputTime::new(now + guard * 2, None)), guard));
        view.hit_rects.clear();
        view.record_draw(panel, panel, now + guard * 2, vec![], false);
        view.add(hit, rect, true);
        view.record_draw(panel, panel, now + guard * 3, vec![], false);
        assert!(!view.action_ready(hit, Some(InputTime::new(now + guard * 3, None)), guard));
    }

    #[test]
    fn hiding_or_losing_a_splitter_grab_cannot_commit_the_trial_width() {
        let mut view = View { grip: Some(Grip { offset: 2.0, width: Some(525.0) }), ..View::default() };
        view.add(Hit::Send, Rect::new(0.0, 0.0, 40.0, 20.0), true);
        view.hide();
        assert_eq!(view.hit(3.0, 3.0), None);
        assert_eq!(view.drag_width(), None);
        assert_eq!(view.finish_drag(true), None);
        view.grip = Some(Grip { offset: 4.0, width: Some(510.0) });
        assert_eq!(view.finish_drag(false), None);
        view.grip = Some(Grip { offset: 4.0, width: Some(510.0) });
        assert_eq!(view.finish_drag(true), Some(510.0));
    }

    #[test]
    fn escape_goes_to_the_text_area_during_preedit_and_keeps_prompt_focus() {
        let mut view = View { focus: Some(Hit::Prompt), ime: true, ..Default::default() };
        let mut prompt = TextArea::new();
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let area = Area::new(Rect::new(0.0, 0.0, 200.0, 50.0), Face::Ui, 13.0, 1.0);
        let now = Instant::now();
        prompt.set_text("Draft question");
        assert!(view.handles_escape(&prompt)); // IME enabled, but no composition
        let preedit = Event::Preedit(mdshared_ui::textfield::Preedit::new("か".into(), Some((0, 3))));
        prompt.route(&mut gfx, area, true, Mods::default(), now, &preedit);
        assert!(prompt.preedit().is_some());
        assert!(!view.handles_escape(&prompt));
        let escape = Event::Key(KeyPress { name: Some(KeyName::Escape), mods: Mods::default(), text: None, repeat: false });
        assert!(prompt.route(&mut gfx, area, true, Mods::default(), now, &escape).0.taken());

        // The input method reports that Escape cancelled the composition.
        prompt.route(&mut gfx, area, true, Mods::default(), now, &Event::Preedit(None));
        assert_eq!(view.focus, Some(Hit::Prompt));
        assert_eq!(prompt.text(), "Draft question");
        assert!(view.handles_escape(&prompt));
        assert!(!view.escape(false));
        assert_eq!(view.focus, Some(Hit::Transcript));
    }

    #[test]
    fn escape_leaves_the_prompt_and_only_closes_from_an_unblocked_dock() {
        let mut view = View { focus: Some(Hit::Prompt), ..Default::default() };
        assert!(!view.escape(true));
        assert_eq!(view.focus, Some(Hit::Transcript));
        assert!(!view.escape(true));
        view.focus = Some(Hit::Approve(7));
        assert!(!view.escape(true));
        assert_eq!(view.focus, Some(Hit::Transcript));
        assert!(!view.escape(true));

        view.focus = Some(Hit::Prompt);
        assert!(!view.escape(false));
        assert_eq!(view.focus, Some(Hit::Transcript));
        assert!(view.escape(false));
    }

    #[test]
    fn closing_a_pending_card_requires_its_own_painted_confirmation() {
        let mut view = View::default();
        let rect = Rect::new(10.0, 10.0, 84.0, 26.0);
        assert!(view.request_close(None));
        assert!(!view.request_close(Some(2)));
        assert!(!view.request_close(Some(2)));
        view.add(Hit::ConfirmClose, rect, true);
        assert!(!view.request_close(Some(2)));
        view.add(Hit::ConfirmClose, rect, true);
        let panel = Rect::new(0.0, 0.0, 200.0, 400.0);
        view.record_draw(panel, panel, Instant::now(), vec![rect], false);
        assert!(!view.request_close(Some(2)));
        view.add(Hit::ConfirmClose, rect, true);
        view.record_draw(panel, panel, Instant::now(), vec![], false);
        assert!(view.request_close(Some(2)));
        assert!(!view.request_close(Some(3)));
        assert!(!view.request_close(Some(3)));
        view.add(Hit::ConfirmClose, rect, true);
        assert!(!view.escape(true));
        assert!(view.rect(Hit::ConfirmClose).is_none());
        assert!(!view.request_close(Some(3)));
    }

    #[test]
    fn enter_routes_send_newline_repeat_and_ime() {
        assert_eq!(input_enter(Mods::default(), false, false), Enter::Send);
        let shift = Mods { shift: true, ..Mods::default() };
        assert_eq!(input_enter(shift, false, false), Enter::Newline);
        assert_eq!(input_enter(shift, true, false), Enter::Composing);
        assert_eq!(input_enter(Mods::default(), true, false), Enter::Composing);
        assert_eq!(input_enter(Mods::default(), false, true), Enter::Ignore);
    }
}
