//! Modal forms owned by the open composer.
use chrono::{DateTime, Datelike, Local, NaiveDate};
use mdshared_ui::{
    controls::field::{self, FramedField},
    datepicker::{Calendar, CalendarHit, CalendarOutcome, Date},
    gfx::{mix, Face, Painter, Rect},
    host::{Button, Cx, Event},
    keys::KeyName,
    overlay,
    textfield::{FieldInput, FieldOutcome},
    theme::Palette,
};
use serde_json::Value;
use std::collections::HashMap;

use super::{caret, elevation, fieldstyle, icons, textin};

const FILL_PAGE: usize = 4;
const PICK_PAGE: usize = 6;
const MONDAY: u8 = 0;

enum Kind {
    Schedule { calendar: Calendar, today: Date, presets: Vec<(&'static str, String, DateTime<Local>)>, selected: Option<usize>, max: u64 },
    Templates(Option<Result<Vec<Value>, String>>),
    Fill(Value),
    Save,
}

struct Input {
    label: String,
    field: FramedField,
    input: FieldInput,
    rect: Rect,
}

impl Input {
    fn new(label: &str, text: &str, timer: &'static str) -> Self {
        let mut field = FramedField::new();
        field.field_mut().set_text(text);
        Self { label: label.into(), field, input: textin::input(timer), rect: Rect::default() }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Cancel,
    Confirm,
    AsWritten,
    Save,
    Field(usize),
    Template(usize),
    Page(bool),
    Preset(usize),
    Custom,
    Calendar,
    CalendarHit(CalendarHit),
}

pub enum Action {
    Stay,
    Cancel,
    SendAt(i64),
    PickTemplate(Value),
    Insert(Value, HashMap<String, String>),
    Save(String),
}

pub struct Dialog {
    kind: Kind,
    fields: Vec<Input>,
    error: String,
    page: usize,
    focus: Control,
    keyboard: bool,
    pressed: Option<Control>,
    hover: Option<Control>,
    parts: Vec<(Control, Rect)>,
    stops: Vec<Control>,
}

fn toolkit_date(date: NaiveDate) -> Date { Date::new(date.year(), date.month() as u8, date.day() as u8).unwrap() }

impl Dialog {
    fn new(kind: Kind, fields: Vec<Input>, focus: Control) -> Self {
        Self {
            kind, fields, error: String::new(), page: 0, focus, keyboard: false,
            pressed: None, hover: None, parts: Vec::new(), stops: Vec::new(),
        }
    }

    pub fn schedule(now: DateTime<Local>, max: u64) -> Self {
        let initial = crate::schedule::dialog_start(None, now);
        let today = toolkit_date(now.date_naive());
        let calendar = Calendar::new(Some(toolkit_date(initial.date_naive())), today);
        let h12 = crate::settings::h12();
        Self::new(Kind::Schedule { calendar, today, presets: crate::schedule::preset_rows(now, h12), selected: None, max }, vec![
            Input::new("Date", &initial.format("%Y-%m-%d").to_string(), "mdmail.field.schedule-date"),
            Input::new("Time", &crate::cal_fmt::DateFmt::current().time(initial.naive_local()), "mdmail.field.schedule-time"),
        ], Control::Cancel)
    }

    pub fn templates() -> Self { Self::new(Kind::Templates(None), Vec::new(), Control::Cancel) }

    pub fn templates_loaded(&mut self, result: Result<Vec<Value>, String>) {
        if let Kind::Templates(list) = &mut self.kind { *list = Some(result); }
    }

    pub fn fill(template: Value, names: Vec<String>, values: HashMap<String, String>) -> Self {
        let fields = names.into_iter().enumerate().map(|(i, name)| {
            let timer = ["mdmail.field.template-value-1", "mdmail.field.template-value-2",
                "mdmail.field.template-value-3", "mdmail.field.template-value-4"][i % FILL_PAGE];
            Input::new(&name, values.get(&name).map_or("", String::as_str), timer)
        }).collect();
        Self::new(Kind::Fill(template), fields, Control::Field(0))
    }

    pub fn save(subject: &str) -> Self {
        let name: String = subject.trim().chars().take(60).collect();
        Self::new(Kind::Save, vec![Input::new("Template name", &name, "mdmail.field.template-name")], Control::Field(0))
    }

    pub fn failed(&mut self, error: String) { self.error = error; }

    pub fn title(&self) -> &'static str {
        match self.kind {
            Kind::Schedule { .. } => "Schedule send",
            Kind::Templates(_) => "Templates",
            Kind::Fill(_) => "Fill in template",
            Kind::Save => "Save as template",
        }
    }

    fn values(&self) -> HashMap<String, String> {
        self.fields.iter().map(|f| (f.label.clone(), f.field.text().to_string())).collect()
    }

    fn select_date(&mut self, date: Date) {
        if let Kind::Schedule { selected, .. } = &mut self.kind { *selected = None; }
        self.fields[0].field.field_mut().set_text(&format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day()));
        self.error.clear();
    }

    fn act(&mut self, control: Control) -> Action {
        match control {
            Control::Cancel => Action::Cancel,
            Control::Save => Action::Save(String::new()),
            Control::Template(i) => match &self.kind {
                Kind::Templates(Some(Ok(rows))) if i < rows.len() => Action::PickTemplate(rows[i].clone()),
                _ => Action::Stay,
            },
            Control::Page(forward) => {
                self.page = if forward { self.page + 1 } else { self.page.saturating_sub(1) };
                self.focus = match &self.kind {
                    Kind::Fill(_) => Control::Field(self.page * FILL_PAGE),
                    _ => Control::Template(self.page * PICK_PAGE),
                };
                Action::Stay
            }
            Control::Preset(i) => {
                if let Kind::Schedule { selected, .. } = &mut self.kind { *selected = Some(i); }
                self.error.clear();
                Action::Stay
            }
            Control::Custom => {
                if let Kind::Schedule { selected, .. } = &mut self.kind { *selected = None; }
                self.focus = Control::Calendar;
                self.error.clear();
                Action::Stay
            }
            Control::CalendarHit(hit) => {
                if let Kind::Schedule { calendar, .. } = &mut self.kind {
                    if let CalendarOutcome::Picked(date) = calendar.click(hit) { self.select_date(date); }
                }
                self.focus = Control::Calendar;
                Action::Stay
            }
            Control::AsWritten => match &self.kind {
                Kind::Fill(t) => Action::Insert(t.clone(), HashMap::new()),
                _ => Action::Stay,
            },
            Control::Confirm => match &self.kind {
                Kind::Fill(t) => Action::Insert(t.clone(), self.values()),
                Kind::Save => {
                    let name = self.fields[0].field.text().trim();
                    if let Some(error) = crate::templates::validate_name(name) { self.error = error.into(); Action::Stay }
                    else { Action::Save(name.to_string()) }
                }
                Kind::Schedule { presets, selected, max, .. } => {
                    let preset = selected.and_then(|i| presets.get(i).map(|p| p.2));
                    match crate::schedule::chosen(preset, self.fields[0].field.text(), self.fields[1].field.text(), *max, Local::now()) {
                        Ok(when) => Action::SendAt(when.timestamp_millis()),
                        Err(error) => { self.error = error.into(); Action::Stay }
                    }
                }
                Kind::Templates(_) => Action::Stay,
            },
            Control::Field(_) | Control::Calendar => Action::Stay,
        }
    }

    pub fn event<M: 'static>(&mut self, cx: &mut Cx<'_, M>, event: &Event) -> Action {
        for (i, f) in self.fields.iter_mut().enumerate().filter(|(_, f)| f.rect.w > 0.0) {
            match f.field.on_event(cx, &mut f.input, f.rect, self.focus == Control::Field(i), event) {
                FieldOutcome::Focus => { self.focus = Control::Field(i); self.keyboard = false; return Action::Stay; }
                FieldOutcome::Edited => {
                    self.error.clear();
                    if let Kind::Schedule { selected, calendar, .. } = &mut self.kind {
                        *selected = None;
                        if i == 0 {
                            if let Some(date) = crate::schedule::parse_date(f.field.text()) {
                                if let Some(date) = Date::new(date.year(), date.month() as u8, date.day() as u8) {
                                    calendar.click(CalendarHit::Day(date));
                                }
                            }
                        }
                    }
                    return Action::Stay;
                }
                out if out.taken() => return Action::Stay,
                _ => {}
            }
        }
        let hit = |x, y| self.parts.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(c, _)| *c);
        match event {
            Event::PointerMove { x, y } => self.hover = hit(*x, *y),
            Event::Press { x, y, button: Button::Left, clicks, .. } => {
                self.keyboard = false;
                self.pressed = (*clicks == 1).then(|| hit(*x, *y)).flatten();
                if let Some(c) = self.pressed { self.focus = c; }
            }
            Event::Release { x, y, button: Button::Left } => {
                let at = hit(*x, *y);
                if let Some(c) = self.pressed.take().filter(|c| Some(*c) == at) { return self.act(c); }
            }
            Event::Key(key) => {
                self.keyboard = true;
                let Some(k) = key.name.as_ref() else { return Action::Stay };
                if *k == KeyName::Escape && !key.repeat { return Action::Cancel; }
                if *k == KeyName::Tab && !self.stops.is_empty() {
                    let i = self.stops.iter().position(|c| *c == self.focus).unwrap_or(0);
                    let count = self.stops.len();
                    self.focus = self.stops[(i + if key.mods.shift { count - 1 } else { 1 }) % count];
                    return Action::Stay;
                }
                if self.focus == Control::Calendar {
                    if key.repeat && matches!(k, KeyName::Enter | KeyName::Space) { return Action::Stay; }
                    if let Kind::Schedule { calendar, .. } = &mut self.kind {
                        if let CalendarOutcome::Picked(date) = calendar.key(k, key.mods, MONDAY) { self.select_date(date); }
                    }
                    return Action::Stay;
                }
                if !key.repeat && matches!(k, KeyName::Enter | KeyName::Space) && !matches!(self.focus, Control::Field(_)) {
                    return self.act(self.focus);
                }
            }
            _ => {}
        }
        Action::Stay
    }

    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, window: Rect, hc: bool) {
        let (title, height, action) = match &self.kind {
            Kind::Schedule { .. } => ("Schedule send", 482.0, "Schedule send"),
            Kind::Templates(_) => ("Templates", 360.0, ""),
            Kind::Fill(_) => ("Fill in template", 404.0, "Insert"),
            Kind::Save => ("Save as template", 190.0, "Save"),
        };
        let card = overlay::dialog_card(560.0f32.min(window.w - 20.0), height, window.w, window.h);
        overlay::draw_backdrop(p, pal, window.w, window.h);
        let foot = elevation::dialog_card(p, pal, card);
        let x = card.x + 25.0;
        let w = card.w - 50.0;
        let y = card.y + 60.0;
        self.parts.clear();
        self.stops.clear();
        for f in &mut self.fields { f.rect = Rect::default(); }
        p.text(Face::Semibold, 17.0, x, card.y + 35.0, title, pal.text, w);
        match &self.kind {
            Kind::Schedule { calendar, today, presets, selected, .. } => {
                let (calendar, today, presets, selected) = (*calendar, *today, presets.clone(), *selected);
                let left_w = (w - 22.0) * 0.537;
                p.text(Face::Ui, 13.0, x, y + 6.0, "Pick when to send it.", pal.text, left_w);
                for (i, (name, time, _)) in presets.iter().enumerate() {
                    let r = Rect::new(x, y + 27.0 + i as f32 * 42.0, left_w, 40.0);
                    self.row(p, pal, r, Control::Preset(i), name, time, selected == Some(i));
                }
                let custom = Rect::new(x, y + 27.0 + presets.len() as f32 * 42.0, left_w, 40.0);
                let date = self.fields[0].field.text();
                let time = self.fields[1].field.text();
                let detail = crate::schedule::parse_local(date, time).map(|at|
                    crate::cal_fmt::DateFmt::current().stamp(at.naive_local(), false, true)
                ).unwrap_or_default();
                self.row(p, pal, custom, Control::Custom, "Custom", &detail, selected.is_none());
                let cx = x + left_w + 20.0;
                let right_w = w - left_w - 20.0;
                self.month(p, pal, Rect::new(cx, y + 29.0, right_w, 230.0), calendar, today, hc);
                self.draw_field(p, pal, 0, Rect::new(cx, y + 284.0, right_w * 0.55 - 4.0, 32.0), hc);
                self.draw_field(p, pal, 1, Rect::new(cx + right_w * 0.55 + 4.0, y + 284.0, right_w * 0.45 - 4.0, 32.0), hc);
                let zone = if cfg!(windows) { "Windows" } else { "system" };
                p.text(Face::Ui, 11.0, cx, y + 329.0, &format!("In the {zone} time zone"), pal.muted, right_w);
            }
            Kind::Templates(list) => {
                match list {
                    None => { p.text(Face::Ui, 13.0, x, y + 16.0, "Loading templates…", pal.muted, w); }
                    Some(Err(error)) => { p.paragraph(Face::Ui, 13.0, x, y + 8.0, w, error, pal.danger); }
                    Some(Ok(rows)) => {
                        let start = self.page * PICK_PAGE;
                        let total = rows.len();
                        let rows: Vec<_> = rows.iter().skip(start).take(PICK_PAGE).map(|r| (
                            r["name"].as_str().unwrap_or("Template").to_string(),
                            r["subject"].as_str().unwrap_or("").to_string(),
                        )).collect();
                        if rows.is_empty() { p.text(Face::Ui, 13.0, x, y + 16.0, "No saved templates", pal.muted, w); }
                        for (i, (name, subject)) in rows.iter().enumerate() {
                            let r = Rect::new(x, y + i as f32 * 33.0, w, 32.0);
                            self.row(p, pal, r, Control::Template(start + i), name, subject, false);
                        }
                        self.page_buttons(p, pal, x, y + 207.0, total, PICK_PAGE);
                    }
                }
            }
            Kind::Fill(template) => {
                let preview = crate::tplflow::preview(template, &self.values());
                let start = self.page * FILL_PAGE;
                for (line, i) in (start..self.fields.len().min(start + FILL_PAGE)).enumerate() {
                    self.draw_field(p, pal, i, Rect::new(x, y + 17.0 + line as f32 * 53.0, w, 32.0), hc);
                }
                self.page_buttons(p, pal, x, y + 213.0, self.fields.len(), FILL_PAGE);
                p.text(Face::Ui, 12.0, x, y + 249.0, "Preview", pal.muted, w);
                p.text(Face::Ui, 13.0, x, y + 270.0, &preview.split_whitespace().collect::<Vec<_>>().join(" "), pal.text, w);
            }
            Kind::Save => self.draw_field(p, pal, 0, Rect::new(x, y + 17.0, w, 32.0), hc),
        }
        if !self.error.is_empty() {
            p.text(Face::Ui, 12.0, x, foot.y - 13.0, &self.error, pal.danger, w);
        }
        let mut right = card.right() - 25.0;
        let by = foot.y + (overlay::DIALOG_FOOTER - 32.0) / 2.0;
        if !action.is_empty() { self.footer(p, pal, &mut right, by, Control::Confirm, action, true); }
        self.footer(p, pal, &mut right, by, Control::Cancel, "Cancel", false);
        match self.kind {
            Kind::Fill(_) => self.footer(p, pal, &mut right, by, Control::AsWritten, "Insert as written", false),
            Kind::Templates(Some(Ok(_))) => self.footer(p, pal, &mut right, by, Control::Save, "Save as template…", true),
            _ => {}
        }
        for f in self.fields.iter_mut().filter(|f| f.rect.w > 0.0) {
            elevation::draw_field_menu(&mut f.input, p, pal, window);
        }
    }

    fn draw_field(&mut self, p: &mut Painter, pal: &Palette, i: usize, r: Rect, hc: bool) {
        let f = &mut self.fields[i];
        f.rect = r;
        let focused = self.focus == Control::Field(i);
        p.text(Face::Ui, 12.0, r.x, r.y - 8.0, &f.label, pal.muted, r.w);
        fieldstyle::draw(p, pal, r, &mut f.field, field::Look { focused, high_contrast: hc, ..Default::default() },
            self.keyboard, caret::on(focused, r));
        self.register(Control::Field(i), r, true);
    }

    fn register(&mut self, control: Control, r: Rect, tab: bool) {
        self.parts.push((control, r));
        if tab { self.stops.push(control); }
    }

    fn row(&mut self, p: &mut Painter, pal: &Palette, r: Rect, c: Control, name: &str, detail: &str, selected: bool) {
        if selected || self.hover == Some(c) {
            p.rbox(r, 6.0, if selected { mix(pal.popup, pal.accent, 0.18) } else { pal.hover });
            if selected { p.rbox(Rect::new(r.x, r.y + 7.0, 3.0, r.h - 14.0), 1.5, pal.accent); }
        }
        let clock = matches!(c, Control::Preset(_) | Control::Custom);
        let left = if clock {
            p.icon(icons::CLOCK, 14.0, r.x + 15.0, r.cy(), pal.muted);
            r.x + 28.0
        } else { r.x + 8.0 };
        let usable = (r.right() - left - 8.0).max(0.0);
        let dw = p.measure(Face::Ui, 11.0, detail).min(usable * 0.5);
        p.text(Face::Ui, 13.0, left, r.cy(), name, pal.text, (usable - dw - 4.0).max(0.0));
        p.text(Face::Ui, 11.0, r.right() - 8.0 - dw, r.cy(), detail, pal.muted, dw);
        self.ring(p, pal, c, r);
        self.register(c, r, true);
    }

    fn month(&mut self, p: &mut Painter, pal: &Palette, grid: Rect, cal: Calendar, today: Date, hc: bool) {
        let cell = grid.w / 7.0;
        let title = mdshared_ui::datepicker::Labels::english().month_title(cal.shown().year(), cal.shown().month());
        let header = Rect::new(grid.x, grid.y, grid.w - 64.0, 28.0);
        p.text(Face::Semibold, 13.0, header.x, header.cy(), &title, pal.text, header.w);
        for (hit, r, glyph) in [
            (CalendarHit::Previous, Rect::new(grid.right() - 56.0, grid.y, 28.0, 28.0), "M10 3L5 8l5 5"),
            (CalendarHit::Next, Rect::new(grid.right() - 28.0, grid.y, 28.0, 28.0), "M6 3l5 5-5 5"),
        ] {
            let c = Control::CalendarHit(hit);
            if self.hover == Some(c) { p.rbox(r, 5.0, pal.hover); }
            p.icon(glyph, 12.0, r.cx(), r.cy(), pal.text);
            self.register(c, r, false);
        }
        for (i, day) in ["M", "T", "W", "T", "F", "S", "S"].into_iter().enumerate() {
            p.text_center(Face::Ui, 11.0, Rect::new(grid.x + i as f32 * cell, grid.y + 35.0, cell, 22.0), day, pal.muted);
        }
        self.stops.push(Control::Calendar);
        for (i, day) in cal.days(MONDAY).into_iter().enumerate() {
            let r = Rect::new(grid.x + (i % 7) as f32 * cell, grid.y + 60.0 + (i / 7) as f32 * 30.0, cell, 28.0);
            let c = Control::CalendarHit(CalendarHit::Day(day));
            let selected = cal.selected() == Some(day);
            let inactive = day < today || day.month() != cal.shown().month();
            if selected || self.hover == Some(c) || day == today {
                let fill = if day == today { pal.accent } else if selected { mix(pal.popup, pal.accent, 0.20) } else { pal.hover };
                p.rbox(Rect::new(r.cx() - 14.0, r.y, 28.0, 28.0), 14.0, fill);
            }
            let ink = if day == today { pal.on_accent } else if inactive { pal.muted } else { pal.text };
            p.text_center(Face::Ui, 12.0, r, &day.day().to_string(), ink);
            if self.focus == Control::Calendar && day == cal.cursor() && (hc || self.keyboard) {
                mdshared_ui::focus::draw_ring(p, pal, r, 5.0);
            }
            self.register(c, r, false);
        }
    }

    fn ring(&self, p: &mut Painter, pal: &Palette, c: Control, r: Rect) {
        if self.keyboard && self.focus == c { mdshared_ui::focus::draw_ring(p, pal, r, 5.0); }
    }

    fn page_buttons(&mut self, p: &mut Painter, pal: &Palette, x: f32, y: f32, count: usize, size: usize) {
        if count <= size { return; }
        let mut right = x + 200.0;
        if (self.page + 1) * size < count { self.footer(p, pal, &mut right, y, Control::Page(true), "Next", false); }
        if self.page > 0 { self.footer(p, pal, &mut right, y, Control::Page(false), "Previous", false); }
    }

    fn footer(&mut self, p: &mut Painter, pal: &Palette, right: &mut f32, y: f32, c: Control, label: &str, primary: bool) {
        let w = overlay::dialog_button_w(p, label);
        let r = Rect::new(*right - w, y, w, 32.0);
        overlay::draw_dialog_button(p, pal, r, label, primary, self.hover == Some(c), self.pressed == Some(c));
        self.ring(p, pal, c, r);
        self.register(c, r, true);
        *right -= w + 8.0;
    }
}
