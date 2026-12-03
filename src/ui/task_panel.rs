//! The Tasks view's side panel (mockup `cal-tasks.html`, Bulwark task-modal.tsx): the title, done,
//! due date and time, priority, list, repeat, the steps (a checklist) and the notes of one task.
//! It edits a [`TaskForm`]; what goes to the server is [`cal_extra::task_patch`] of the form
//! against the last one written, so only what changed is sent. Choices write at once; text
//! (title, a step, notes) writes when it is left (Enter, another place pressed, the panel closed).

use crate::ui::textin::UndoPass;
use super::icons;
use super::metrics::Metrics;
use crate::cal_extra::{self, TaskForm, TaskItem};
use chrono::{Datelike, NaiveDate};
use mdshared_ui::controls::checkbox::{self, State};
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::controls::ChoiceLook;
use mdshared_ui::datepicker::{self, CalendarHit, Date, DatePicker, Labels, Outcome, Time};
use mdshared_ui::gfx::{mix, Face, Painter, Rect, Rgb};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::segments;
use mdshared_ui::textarea::{Area, AreaColors, TabKey, TextArea};
use mdshared_ui::textfield::FieldInput;
use mdshared_ui::theme::Palette;
use super::textin::{self, Field, Slot};
use serde_json::{Map, Value};

const ROW: f32 = 32.0;
const LABEL_W: f32 = 76.0;
const NOTES_H: f32 = 84.0;
const REPEATS: [&str; 5] = ["Never", "Daily", "Weekly", "Monthly", "Yearly"];

/// What the panel asks of the page.
#[derive(Clone, Debug, PartialEq)]
pub enum TAct {
    None,
    Redraw,
    Close,
    /// Ask to delete the task (its id).
    Delete(String),
    /// Write these changes to the task.
    Patch(String, Map<String, Value>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PFoc { None, Title, Due, DueTime, Step, Notes }

#[derive(Clone, Debug, PartialEq)]
enum PHit { Close, Delete, Done, Title, Due, Time, Prio(usize), List, Repeat, Step(usize), StepRemove(usize), AddStep, StepField, Notes, Choice(usize) }

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drop { List, Repeat }

#[derive(Clone, Debug)]
struct Pop { kind: Drop, anchor: Rect, items: Vec<String>, sel: usize }

pub struct TaskPanel {
    pub id: String,
    base: TaskForm,
    title: FramedField,
    done: bool,
    due: DatePicker,
    priority: i32,
    lists: Vec<(String, String, Rgb)>,
    /// The task's own calendar is read-only: nothing is written.
    locked: bool,
    list: String,
    repeat: i32,
    repeat_text: String,
    steps: Vec<(String, bool)>,
    adding: bool,
    step_field: FramedField,
    /// The pointer's editing of the title and the step being added (`ui::textin`).
    title_in: FieldInput,
    step_in: FieldInput,
    pub notes: TextArea,
    pub notes_rect: Rect,
    alert: i32,
    progress: i32,
    focus: PFoc,
    drop: Option<Pop>,
    hits: Vec<(PHit, Rect)>,
    hover: Option<PHit>,
    pressed: Option<PHit>,
    pub ptr: (f32, f32),
    pub rect: Rect,
    body: Rect,
    due_r: Rect,
    scroll: f32,
    content_h: f32,
    today: NaiveDate,
    first_weekday: u8,
}

fn date_of(d: NaiveDate) -> Date { Date::new(d.year(), d.month() as u8, d.day() as u8).unwrap_or_else(|| Date::from_days(0)) }
fn naive(d: Date) -> NaiveDate { NaiveDate::from_ymd_opt(d.year(), d.month() as u32, d.day() as u32).unwrap_or_default() }

impl TaskPanel {
    /// The panel of a task; `lists` are the lists it may move to (id, name, colour).
    pub fn new(t: &TaskItem, lists: Vec<(String, String, Rgb)>, today: NaiveDate, first_dow: u32) -> TaskPanel {
        let f = &t.form;
        let mut due = DatePicker::new(NaiveDate::parse_from_str(&f.due_date, "%Y-%m-%d").ok().map(date_of));
        if f.has_time {
            let tm = chrono::NaiveTime::parse_from_str(&f.due_time, "%H:%M").ok();
            if let Some(tm) = tm { due.set_time(Time::new(chrono::Timelike::hour(&tm) as u8, chrono::Timelike::minute(&tm) as u8)); }
        }
        let mut title = FramedField::new().with_undo().with_placeholder("Task title").with_face(Face::Semibold);
        title.set_escape_clears(false);
        title.field_mut().set_text(&f.title);
        let mut notes = TextArea::new().tab_key(TabKey::MoveFocus).placeholder("Add notes").menu_look(crate::ui::elevation::menu_look()).timer_name("mdmail.area.task-notes");
        notes.set_text(&f.notes);
        let mut step_field = FramedField::new().with_undo().with_placeholder("Add a step");
        step_field.set_escape_clears(true);
        TaskPanel {
            id: t.id.clone(), base: f.clone(), title, done: f.progress == 2, due, priority: f.priority, lists, locked: false, list: f.list.clone(), repeat: f.repeat,
            repeat_text: t.repeat_text.clone(), steps: f.steps.clone(), adding: false, step_field, title_in: textin::input("mdmail.field.task-title"), step_in: textin::input("mdmail.field.task-step"), notes, notes_rect: Rect::default(), alert: f.alert, progress: f.progress,
            focus: PFoc::None, drop: None, hits: vec![], hover: None, pressed: None, ptr: (0.0, 0.0), rect: Rect::default(), body: Rect::default(), due_r: Rect::default(),
            scroll: 0.0, content_h: 0.0, today, first_weekday: if first_dow == 0 { 6 } else { 0 },
        }
    }

    /// Nothing typed or chosen is waiting to be written.
    pub fn is_clean(&self) -> bool { self.form() == self.base }
    /// The state last written.
    pub fn written(&self) -> &TaskForm { &self.base }
    pub fn set_locked(&mut self, on: bool) { self.locked = on; }
    pub fn scroll_pos(&self) -> f32 { self.scroll }
    pub fn set_scroll(&mut self, s: f32) { self.scroll = s; }
    /// The panel has the keyboard or a popup open: keys are its.
    pub fn captures(&self) -> bool { self.focus != PFoc::None || self.drop.is_some() || self.due.is_open() }
    /// A press is held on one of its buttons.
    pub fn pressing(&self) -> bool { self.pressed.is_some() || self.due.is_open() }
    /// Something else was pressed: popups close, text in the fields is written.
    pub fn blur(&mut self) -> TAct {
        self.drop = None;
        self.due.close();
        self.pressed = None;
        let was = self.focus;
        self.focus = PFoc::None;
        if matches!(was, PFoc::Title | PFoc::Notes | PFoc::Step) { self.commit_step_text(); return self.flush(); }
        TAct::None
    }

    /// Whether typed text goes to the panel.
    pub fn wants_text(&self) -> bool { matches!(self.focus, PFoc::Title | PFoc::Step | PFoc::Notes | PFoc::Due | PFoc::DueTime) }
    pub fn notes_focused(&self) -> bool { self.focus == PFoc::Notes }
    /// A list or the calendar is open over the notes.
    pub fn overlay_open(&self) -> bool { self.drop.is_some() || self.due.is_open() }
    pub fn focus_notes(&mut self) { self.focus = PFoc::Notes; self.drop = None; }
    pub fn has_focus(&self) -> bool { self.focus != PFoc::None }

    /// The form the fields hold.
    pub fn form(&self) -> TaskForm {
        let date = self.due.date().map(naive);
        let time = self.due.time().filter(|_| date.is_some());
        TaskForm {
            title: self.title.text().to_string(), notes: self.notes.text().to_string(),
            due_date: date.map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default(),
            has_time: time.is_some(), due_time: time.map(|t| format!("{:02}:{:02}", t.hour(), t.minute())).unwrap_or_else(|| "09:00".into()),
            priority: self.priority, progress: if self.done { 2 } else if self.progress == 2 { 0 } else { self.progress }, repeat: self.repeat, alert: self.alert,
            steps: self.steps.clone(), list: self.list.clone(),
        }
    }

    /// What the panel holds now, for the automation channel.
    pub fn summary(&self) -> Value {
        let f = self.form();
        serde_json::json!({"id": self.id, "title": f.title, "done": self.done, "due": f.due_date, "time": f.has_time.then_some(f.due_time.clone()), "priority": f.priority,
            "list": f.list, "repeat": f.repeat, "steps": f.steps.iter().map(|s| serde_json::json!({"title": s.0, "done": s.1})).collect::<Vec<_>>(), "notes": f.notes, "focus": format!("{:?}", self.focus)})
    }

    // ---- the automation channel and tests set the fields as hands would ----
    pub fn set_title(&mut self, t: &str) { self.title.field_mut().set_text(t); }
    pub fn set_notes(&mut self, t: &str) { self.notes.set_text(t); }
    pub fn set_priority(&mut self, level: i32) { self.priority = level.clamp(0, 3); }
    pub fn set_done(&mut self, on: bool) { self.done = on; }
    pub fn set_repeat(&mut self, n: i32) { if (0..=4).contains(&n) { self.repeat = n; self.repeat_text.clear(); } }
    pub fn set_due(&mut self, d: Option<NaiveDate>, time: Option<(u8, u8)>) {
        self.due.set_date(d.map(date_of));
        self.due.set_time(time.and_then(|(h, m)| Time::new(h, m)));
    }
    pub fn add_step(&mut self, t: &str) { let t = t.trim(); if !t.is_empty() { self.steps.push((t.to_string(), false)); } }
    pub fn toggle_step(&mut self, i: usize) { if let Some(s) = self.steps.get_mut(i) { s.1 = !s.1; } }
    pub fn remove_step(&mut self, i: usize) { if i < self.steps.len() { self.steps.remove(i); } }
    pub fn set_list(&mut self, id: &str) { if self.lists.iter().any(|l| l.0 == id) { self.list = id.to_string(); } }

    /// The changes since the last write, as a write; the panel then counts them written.
    pub fn flush(&mut self) -> TAct {
        if self.locked { return TAct::None; }
        let cur = self.form();
        let patch = cal_extra::task_patch(&self.base, &cur, &crate::platform::local_tz());
        if patch.is_empty() { return TAct::None; }
        self.base = TaskForm { title: if cur.title.trim().is_empty() { self.base.title.clone() } else { cur.title.clone() }, ..cur };
        TAct::Patch(self.id.clone(), patch)
    }

    /// A write while no text is being typed (a choice, a tick); a text field waits to be left.
    fn flush_idle(&mut self) -> TAct {
        if matches!(self.focus, PFoc::Title | PFoc::Step | PFoc::Notes) { return TAct::Redraw; }
        match self.flush() { TAct::None => TAct::Redraw, a => a }
    }

    // ---------------- input ----------------

    pub fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        self.ptr = (x, y);
        let h = self.hit_at(x, y);
        let changed = h != self.hover || self.due.is_open();
        self.hover = h;
        changed
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<PHit> {
        let h = self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h.clone());
        match h {
            Some(PHit::Close | PHit::Delete | PHit::Choice(_)) => h,
            Some(_) if !self.body.contains(x, y) => None,
            h => h,
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool { self.rect.contains(x, y) || self.due.is_open() || self.drop.is_some() }

    pub fn press(&mut self, x: f32, y: f32) -> TAct {
        self.ptr = (x, y);
        if let Some(d) = self.drop.clone() {
            let h = self.hit_at(x, y);
            self.drop = None;
            if let Some(PHit::Choice(i)) = h { self.choose(d.kind, i); return self.flush_idle(); }
            return TAct::Redraw;
        }
        let today = date_of(self.today);
        let labels = self.labels();
        if self.due.is_open() {
            let before = self.due.date();
            let o = self.due.press(self.due_r, self.rect, x, y, today, &labels);
            if o != Outcome::ClosedOutside { let _ = before; return if o == Outcome::Changed { self.flush_idle() } else { TAct::Redraw }; }
        }
        let h = self.hit_at(x, y);
        self.pressed = h.clone();
        let was = self.focus;
        let new_focus = match &h {
            Some(PHit::Title) => PFoc::Title,
            Some(PHit::Notes) => PFoc::Notes,
            Some(PHit::StepField) => PFoc::Step,
            Some(PHit::Due) => if self.due.parts(self.due_r).1.is_some_and(|t| t.contains(x, y)) { PFoc::DueTime } else { PFoc::Due },
            _ => PFoc::None,
        };
        if new_focus != was && was == PFoc::Step && self.step_field.text().trim().is_empty() { self.adding = false; }
        self.focus = new_focus;
        if let Some(PHit::Due) = h {
            let before = self.due.date();
            let o = self.due.press(self.due_r, self.rect, x, y, today, &labels);
            let _ = before;
            if o == Outcome::Changed { return self.flush_idle(); }
        }
        // leaving a text field writes what was typed
        if was != new_focus && matches!(was, PFoc::Title | PFoc::Notes | PFoc::Step) && !matches!(h, Some(PHit::Close | PHit::Delete)) {
            self.commit_step_text();
            if let TAct::Patch(i, p) = self.flush() { return TAct::Patch(i, p); }
        }
        TAct::Redraw
    }

    pub fn release(&mut self, x: f32, y: f32) -> TAct {
        self.ptr = (x, y);
        let o = self.due.release(self.due_r, x, y);
        if o == Outcome::Changed { return self.flush_idle(); }
        let Some(p) = self.pressed.take() else { return TAct::Redraw };
        if self.hit_at(x, y).as_ref() != Some(&p) { return TAct::Redraw; }
        match p {
            PHit::Close => { self.commit_step_text(); return match self.flush() { TAct::Patch(i, q) => TAct::Patch(i, q), _ => TAct::Close }; }
            PHit::Delete => return TAct::Delete(self.id.clone()),
            PHit::Done => self.done = !self.done,
            PHit::Time => {
                if self.due.date().is_some() {
                    if self.due.time().is_some() { self.due.set_time(None); } else { self.due.set_time(Time::new(9, 0)); }
                }
            }
            PHit::Prio(i) => { let level = [3, 2, 1][i.min(2)]; self.priority = if self.priority == level { 0 } else { level }; }
            PHit::List => self.open_drop(Drop::List),
            PHit::Repeat => self.open_drop(Drop::Repeat),
            PHit::Step(i) => self.toggle_step(i),
            PHit::StepRemove(i) => self.remove_step(i),
            PHit::AddStep => { self.adding = true; self.focus = PFoc::Step; return TAct::Redraw; }
            _ => return TAct::Redraw,
        }
        self.flush_idle()
    }

    pub fn wheel(&mut self, dy: f32) -> bool {
        let max = (self.content_h - self.body.h).max(0.0);
        let s = (self.scroll + dy).clamp(0.0, max);
        let changed = s != self.scroll;
        self.scroll = s;
        changed
    }

    fn labels(&self) -> Labels {
        let mut l = Labels::english();
        l.first_weekday = self.first_weekday;
        for m in l.months.iter_mut() { *m = m.chars().take(3).collect(); }
        l
    }

    fn open_drop(&mut self, kind: Drop) {
        let anchor = self.hits.iter().find(|(h, _)| matches!((kind, h), (Drop::List, PHit::List) | (Drop::Repeat, PHit::Repeat))).map(|(_, r)| *r).unwrap_or_default();
        let (items, sel) = match kind {
            Drop::List => (self.lists.iter().map(|l| l.1.clone()).collect(), self.lists.iter().position(|l| l.0 == self.list).unwrap_or(0)),
            Drop::Repeat => {
                let mut v: Vec<String> = REPEATS.iter().map(|s| s.to_string()).collect();
                if self.repeat == 5 { v.push(format!("Custom: {}", self.repeat_text)); }
                (v, self.repeat as usize)
            }
        };
        self.drop = Some(Pop { kind, anchor, items, sel });
    }

    fn choose(&mut self, kind: Drop, i: usize) {
        match kind {
            Drop::List => { if let Some(l) = self.lists.get(i) { self.list = l.0.clone(); } }
            Drop::Repeat => { if i < 5 { self.repeat = i as i32; } }
        }
    }

    fn commit_step_text(&mut self) {
        let t = self.step_field.text().trim().to_string();
        if self.adding && !t.is_empty() { self.steps.push((t, false)); self.step_field.field_mut().set_text(""); }
    }

    pub fn key(&mut self, name: &KeyName, mods: Mods, typed: Option<&str>) -> TAct {
        if let Some(d) = self.drop.as_mut() {
            match name {
                KeyName::Escape => { self.drop = None; }
                KeyName::Down => d.sel = (d.sel + 1).min(d.items.len().saturating_sub(1)),
                KeyName::Up => d.sel = d.sel.saturating_sub(1),
                KeyName::Enter => { let (k, i) = (d.kind, d.sel); self.drop = None; self.choose(k, i); return self.flush_idle(); }
                _ => {}
            }
            return TAct::Redraw;
        }
        let labels = self.labels();
        let td = date_of(self.today);
        let (r, area) = (self.due_r, self.rect);
        if self.due.is_open() { let o = self.due.key(name, mods, r, area, td, &labels); if o != Outcome::Unused { return if o == Outcome::Changed { self.flush_idle() } else { TAct::Redraw }; } }
        match self.focus {
            PFoc::Title => match name {
                KeyName::Enter | KeyName::Escape => { self.focus = PFoc::None; return match self.flush() { TAct::None => TAct::Redraw, a => a }; }
                _ => { let _ = self.title.key_pass(name, mods, typed); }
            },
            PFoc::Step => match name {
                KeyName::Enter => { self.adding = true; self.commit_step_text(); return match self.flush() { TAct::None => TAct::Redraw, a => a }; }
                KeyName::Escape => { self.adding = false; self.step_field.field_mut().set_text(""); self.focus = PFoc::None; }
                _ => { let _ = self.step_field.key_pass(name, mods, typed); }
            },
            PFoc::Due => { let o = self.due.key(name, mods, r, area, td, &labels); if o == Outcome::Changed { return self.flush_idle(); } if *name == KeyName::Escape { self.focus = PFoc::None; } }
            PFoc::DueTime => { let o = self.due.time_key(name, mods); if o == Outcome::Changed { return self.flush_idle(); } if *name == KeyName::Escape { self.focus = PFoc::None; } }
            PFoc::Notes => { if *name == KeyName::Escape { self.focus = PFoc::None; return match self.flush() { TAct::None => TAct::Redraw, a => a }; } }
            PFoc::None => { if *name == KeyName::Escape { return TAct::Close; } return TAct::None; }
        }
        TAct::Redraw
    }

    // ---------------- drawing ----------------

    fn dropdown(&mut self, p: &mut Painter, pal: &Palette, r: Rect, label: &str, hit: PHit, dot: Option<Rgb>) {
        let hot = self.hover.as_ref() == Some(&hit);
        p.frame(r, 6.0, if hot { pal.hover } else { pal.field }, mix(pal.line, pal.text, 0.3));
        let mut x = r.x + 10.0;
        if let Some(c) = dot { p.rbox(Rect::new(x, r.cy() - 3.5, 7.0, 7.0), 1.5, c); x += 14.0; }
        p.text(Face::Ui, 13.0, x, r.cy(), label, pal.text, r.right() - x - 26.0);
        p.icon(icons::DOWN, 12.0, r.right() - 14.0, r.cy(), pal.muted);
        self.hits.push((hit, r));
    }

    fn icon_btn(&mut self, p: &mut Painter, pal: &Palette, r: Rect, icon: &str, hit: PHit) {
        if self.hover.as_ref() == Some(&hit) { p.rbox(r, 6.0, pal.hover); }
        p.icon(icon, 14.0, r.cx(), r.cy(), pal.muted);
        self.hits.push((hit, r));
    }

    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, r: Rect, m: &Metrics, focused: bool, today: NaiveDate) {
        self.today = today;
        self.rect = r;
        self.hits.clear();
        let labels = self.labels();
        p.fill(r, pal.page);
        p.fill(Rect::new(r.x, r.y, 1.0, r.h), pal.line);
        // the head stays; the rest scrolls
        p.text(Face::Semibold, m.text, r.x + 16.0, r.y + 26.0, "Task", pal.text, 120.0);
        let close = Rect::new(r.right() - 40.0, r.y + 10.0, 32.0, 32.0);
        self.icon_btn(p, pal, close, icons::CROSS, PHit::Close);
        let del = Rect::new(close.x - 34.0, close.y, 32.0, 32.0);
        self.icon_btn(p, pal, del, icons::DELETE, PHit::Delete);
        self.body = Rect::new(r.x + 1.0, r.y + 52.0, r.w - 1.0, (r.h - 52.0).max(0.0));
        let clip = p.clip(self.body);
        let x0 = r.x + 16.0;
        let iw = r.w - 32.0;
        let top = self.body.y;
        let mut y = top + 4.0 - self.scroll;
        // title
        let tr = Rect::new(x0, y, iw, 40.0);
        field::draw(p, pal, tr, &mut self.title, field::Look { focused: self.focus == PFoc::Title, ..Default::default() }, crate::ui::caret::on(self.focus == PFoc::Title && focused, crate::ui::caret::clip(tr, self.body)));
        self.hits.push((PHit::Title, tr));
        y += 40.0 + 8.0;
        // done
        let label = "Completed";
        let dr = checkbox::rect(p, Rect::new(x0, y, iw, 28.0), label);
        checkbox::draw(p, pal, dr, label, if self.done { State::Checked } else { State::Unchecked }, ChoiceLook { hovered: self.hover == Some(PHit::Done), ..Default::default() });
        self.hits.push((PHit::Done, dr));
        y += 28.0 + 8.0;
        // due
        p.text(Face::Ui, m.text_small, x0, y + ROW / 2.0, "Due", pal.muted, LABEL_W);
        let cx = x0 + LABEL_W;
        let w = if self.due.time().is_some() { 140.0 } else { 150.0 };
        self.due_r = Rect::new(cx, y, w + if self.due.time().is_some() { datepicker::TIME_GAP + datepicker::TIME_W } else { 0.0 }, ROW);
        datepicker::draw(p, pal, self.due_r, &mut self.due, &labels, datepicker::Look { date_focused: self.focus == PFoc::Due && focused, time_focused: self.focus == PFoc::DueTime && focused, ring: true, ..Default::default() });
        self.hits.push((PHit::Due, self.due_r));
        y += ROW + 4.0;
        if self.due.date().is_some() {
            let txt = if self.due.time().is_some() { "Remove the time" } else { "Add a time" };
            let tw = p.measure(Face::Ui, m.text_small, txt) + 8.0;
            let lr = Rect::new(cx, y, tw, 20.0);
            let hot = self.hover == Some(PHit::Time);
            p.text(Face::Ui, m.text_small, lr.x + 4.0, lr.cy(), txt, if hot { pal.text } else { pal.accent }, lr.w);
            if hot { p.fill(Rect::new(lr.x + 4.0, lr.bottom() - 3.0, tw - 8.0, 1.0), pal.text); }
            self.hits.push((PHit::Time, lr));
            y += 24.0;
        } else { y += 4.0; }
        // priority
        p.text(Face::Ui, m.text_small, x0, y + ROW / 2.0, "Priority", pal.muted, LABEL_W);
        let sel = match self.priority { 3 => Some(0), 2 => Some(1), 1 => Some(2), _ => None };
        let hov = match &self.hover { Some(PHit::Prio(i)) => Some(*i), _ => None };
        let sr = Rect::new(cx, y, (iw - LABEL_W).min(220.0), ROW);
        let rects = segments::draw_segments(p, pal, sr, &["Low", "Normal", "High"], sel, hov);
        for (i, rr) in rects.iter().enumerate() { self.hits.push((PHit::Prio(i), *rr)); }
        y += ROW + 8.0;
        // list
        p.text(Face::Ui, m.text_small, x0, y + ROW / 2.0, "List", pal.muted, LABEL_W);
        let cur = self.lists.iter().find(|l| l.0 == self.list).cloned();
        self.dropdown(p, pal, Rect::new(cx, y, iw - LABEL_W, ROW), cur.as_ref().map_or("", |l| l.1.as_str()), PHit::List, cur.as_ref().map(|l| l.2));
        y += ROW + 8.0;
        // repeat
        p.text(Face::Ui, m.text_small, x0, y + ROW / 2.0, "Repeat", pal.muted, LABEL_W);
        let rep = if self.repeat == 5 { self.repeat_text.clone() } else { REPEATS[(self.repeat as usize).min(4)].to_string() };
        self.dropdown(p, pal, Rect::new(cx, y, iw - LABEL_W, ROW), &rep, PHit::Repeat, None);
        y += ROW + 16.0;
        // steps
        let done_n = self.steps.iter().filter(|s| s.1).count();
        let head = if self.steps.is_empty() { "Steps".to_string() } else { format!("Steps  \u{b7}  {done_n} of {}", self.steps.len()) };
        p.text(Face::Semibold, m.text_small, x0, y + 10.0, &head, pal.text, iw);
        y += 24.0;
        for i in 0..self.steps.len() {
            let (t, d) = self.steps[i].clone();
            let row = Rect::new(x0 - 4.0, y, iw + 8.0, 30.0);
            let hot = matches!(self.hover, Some(PHit::Step(j) | PHit::StepRemove(j)) if j == i);
            if hot { p.rbox(row, 5.0, pal.hover); }
            let tick = Rect::new(row.x + 8.0, row.cy() - 8.0, 16.0, 16.0);
            if d { p.rbox(tick, 4.0, pal.accent); p.icon(icons::CHECK, 12.0, tick.cx(), tick.cy(), pal.on_accent); } else { p.frame(tick, 4.0, pal.field, mix(pal.line, pal.text, 0.4)); }
            let xr = Rect::new(row.right() - 28.0, row.y + 1.0, 28.0, 28.0);
            let tx = tick.right() + 10.0;
            let tw = p.text(Face::Ui, m.text, tx, row.cy(), &t, if d { pal.faint } else { pal.text }, xr.x - tx - 4.0);
            if d { p.fill(Rect::new(tx, row.cy(), tw, 1.0), pal.faint); }
            self.hits.push((PHit::Step(i), row));
            if hot { p.icon(icons::CROSS, 11.0, xr.cx(), xr.cy(), pal.muted); self.hits.push((PHit::StepRemove(i), xr)); }
            y += 32.0;
        }
        if self.adding {
            let fr = Rect::new(x0, y, iw, ROW);
            field::draw(p, pal, fr, &mut self.step_field, field::Look { focused: self.focus == PFoc::Step, ..Default::default() }, crate::ui::caret::on(self.focus == PFoc::Step && focused, crate::ui::caret::clip(fr, self.body)));
            self.hits.push((PHit::StepField, fr));
            y += ROW + 4.0;
        } else {
            let lr = Rect::new(x0, y, 130.0, 26.0);
            let hot = self.hover == Some(PHit::AddStep);
            p.icon(icons::PLUS, 12.0, lr.x + 8.0, lr.cy(), if hot { pal.text } else { pal.accent });
            p.text(Face::Ui, m.text_small, lr.x + 22.0, lr.cy(), "Add a step", if hot { pal.text } else { pal.accent }, 100.0);
            self.hits.push((PHit::AddStep, lr));
            y += 30.0;
        }
        y += 8.0;
        // notes
        let nr = Rect::new(x0, y, iw, NOTES_H);
        p.frame(nr, 6.0, pal.field, if self.focus == PFoc::Notes && focused { pal.accent } else { mix(pal.line, pal.text, 0.3) });
        self.notes_rect = Rect::new(nr.x + 8.0, nr.y + 4.0, nr.w - 12.0, nr.h - 8.0);
        let colors = AreaColors::from_palette(pal);
        let on = self.focus == PFoc::Notes && focused;
        super::caret::draw_area(p, &mut self.notes, Area::new(self.notes_rect, Face::Ui, 13.0, p.scale), &colors, on, super::caret::on(on, super::caret::clip(nr, self.body)));
        self.notes.draw_bars(p, pal, Area::new(self.notes_rect, Face::Ui, 13.0, p.scale), false);
        self.hits.push((PHit::Notes, nr));
        y += NOTES_H + 16.0;
        self.content_h = y + self.scroll - top;
        self.scroll = self.scroll.clamp(0.0, (self.content_h - self.body.h).max(0.0));
        p.restore(clip);
        // popups last, over everything
        if self.due.is_open() {
            let td = date_of(today);
            let hov = self.due.calendar_layout().zip(self.due.calendar()).and_then(|(l, c)| l.hit(c, if labels.first_weekday < 7 { labels.first_weekday } else { 0 }, self.ptr.0, self.ptr.1));
            datepicker::draw_popup(p, pal, &self.due, &labels, td, hov.filter(|h| matches!(h, CalendarHit::Day(_) | CalendarHit::Previous | CalendarHit::Next)), false);
        }
        if let Some(d) = self.drop.clone() {
            let w = d.anchor.w.max(d.items.iter().map(|s| p.measure(Face::Ui, 13.0, s)).fold(0.0f32, f32::max) + 32.0);
            let h = d.items.len() as f32 * 30.0 + 8.0;
            let mut pr = Rect::new(d.anchor.x, d.anchor.bottom() + 2.0, w, h);
            if pr.bottom() > r.bottom() - 8.0 { pr.y = (d.anchor.y - h - 2.0).max(r.y + 8.0); }
            crate::ui::elevation::mid(p, pr, 8.0, pal.dark);
            p.frame(pr, 8.0, pal.popup, pal.popup_line);
            for (i, label) in d.items.iter().enumerate() {
                let row = Rect::new(pr.x + 4.0, pr.y + 4.0 + i as f32 * 30.0, pr.w - 8.0, 30.0);
                if self.hover == Some(PHit::Choice(i)) || (i == d.sel && self.hover.is_none()) { p.rbox(row, 5.0, pal.hover); }
                if i == d.sel { p.rbox(Rect::new(row.x, row.y + 6.0, 3.0, row.h - 12.0), 1.5, pal.accent); }
                p.text(Face::Ui, 13.0, row.x + 12.0, row.cy(), label, pal.text, row.w - 20.0);
                self.hits.push((PHit::Choice(i), row));
            }
        }
    }
}

/// The panel's single-line fields, for the pointer's editing (`ui::textin`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextKey { Title, Step }

impl textin::Fields for TaskPanel {
    type Key = TextKey;

    fn text_at(&self, x: f32, y: f32) -> Option<TextKey> {
        // an open list or calendar takes the press first
        if self.drop.is_some() || self.due.is_open() { return None; }
        match self.hit_at(x, y) {
            Some(PHit::Title) => Some(TextKey::Title),
            Some(PHit::StepField) => Some(TextKey::Step),
            _ => None,
        }
    }

    fn text_focus(&self) -> Option<TextKey> {
        match self.focus { PFoc::Title => Some(TextKey::Title), PFoc::Step => Some(TextKey::Step), _ => None }
    }

    fn text_slots(&mut self) -> Vec<Slot<'_, TextKey>> {
        let at = |h: PHit| self.hits.iter().find(|(k, _)| *k == h).map(|(_, r)| *r).unwrap_or_default();
        let (tr, sr) = (at(PHit::Title), at(PHit::StepField));
        vec![
            Slot { key: TextKey::Title, field: Field::Framed(&mut self.title), input: &mut self.title_in, r: tr },
            Slot { key: TextKey::Step, field: Field::Framed(&mut self.step_field), input: &mut self.step_in, r: sr },
        ]
    }

    fn text_edited(&mut self, _: TextKey) {}

    fn text_menu_open(&self) -> bool { self.title_in.menu_open() || self.step_in.menu_open() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item() -> TaskItem {
        let t = json!({"id": "t1", "@type": "Task", "title": "Book the lake house", "due": "2026-11-25T17:00:00", "timeZone": "UTC", "showWithoutTime": false, "priority": 5,
            "progress": "needs-action", "calendarIds": {"c1": true}, "description": "Deposit is 30%.",
            "checklist": [{"title": "Check the terms", "done": true}, {"title": "Pay the deposit", "done": false}]});
        TaskItem { id: "t1".into(), title: "Book the lake house".into(), form: cal_extra::task_form(Some(&t)), ..Default::default() }
    }

    fn panel() -> TaskPanel {
        TaskPanel::new(&item(), vec![("c1".into(), "My tasks".into(), [1, 2, 3]), ("c2".into(), "Work".into(), [4, 5, 6])], NaiveDate::from_ymd_opt(2026, 11, 25).unwrap(), 1)
    }

    #[test]
    fn an_untouched_panel_writes_nothing() {
        let mut p = panel();
        assert_eq!(p.flush(), TAct::None);
        assert_eq!(p.form(), item().form);
    }

    #[test]
    fn a_cancelled_task_stays_cancelled_untouched() {
        let t = json!({"id": "t1", "@type": "Task", "title": "Old", "progress": "cancelled", "calendarIds": {"c1": true}});
        let it = TaskItem { id: "t1".into(), title: "Old".into(), form: cal_extra::task_form(Some(&t)), ..Default::default() };
        let mut p = TaskPanel::new(&it, vec![("c1".into(), "My tasks".into(), [1, 2, 3])], NaiveDate::from_ymd_opt(2026, 11, 25).unwrap(), 1);
        assert_eq!(p.flush(), TAct::None);
        assert!(p.is_clean());
    }

    #[test]
    fn a_locked_panel_writes_nothing() {
        let mut p = panel();
        p.set_locked(true);
        p.set_priority(1);
        assert_eq!(p.flush(), TAct::None);
    }

    #[test]
    fn steps_priority_and_done_are_written_as_changes() {
        let mut p = panel();
        p.toggle_step(1);
        p.add_step("  Send the address  ");
        p.set_priority(1);
        p.set_done(true);
        let TAct::Patch(id, patch) = p.flush() else { panic!("a patch") };
        assert_eq!(id, "t1");
        assert_eq!(patch["checklist"][1], json!({"title": "Pay the deposit", "done": true}));
        assert_eq!(patch["checklist"][2]["title"], "Send the address");
        assert_eq!(patch["priority"], 1);
        assert_eq!(patch["progress"], "completed");
        assert!(!patch.contains_key("due") && !patch.contains_key("title"));
        // written once: the next flush has nothing
        assert_eq!(p.flush(), TAct::None);
        p.remove_step(0);
        let TAct::Patch(_, patch) = p.flush() else { panic!("a patch") };
        assert_eq!(patch["checklist"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn due_repeat_list_and_notes_go_through() {
        let mut p = panel();
        p.set_due(NaiveDate::from_ymd_opt(2026, 12, 1), None);
        p.set_repeat(2);
        p.set_list("c2");
        p.set_notes("Call Delia.\nBring the deposit.");
        let TAct::Patch(_, patch) = p.flush() else { panic!("a patch") };
        assert_eq!(patch["due"], "2026-12-01T00:00:00");
        assert_eq!(patch["showWithoutTime"], true);
        assert_eq!(patch["recurrenceRules"][0]["frequency"], "weekly");
        assert_eq!(patch["calendarIds"], json!({"c2": true}));
        assert_eq!(patch["description"], "Call Delia.\nBring the deposit.");
        p.set_due(None, None);
        let TAct::Patch(_, patch) = p.flush() else { panic!("a patch") };
        assert!(patch["due"].is_null());
    }

    #[test]
    fn a_title_waits_for_enter_and_an_empty_one_is_not_written() {
        let mut p = panel();
        p.focus = PFoc::Title;
        p.set_title("Book the cabin");
        assert_eq!(p.flush_idle(), TAct::Redraw, "typing is not written until the field is left");
        let TAct::Patch(_, patch) = p.key(&KeyName::Enter, Mods::default(), None) else { panic!("a patch") };
        assert_eq!(patch["title"], "Book the cabin");
        p.set_title("   ");
        assert_eq!(p.flush(), TAct::None);
    }
}
