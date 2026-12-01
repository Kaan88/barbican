//! The event editor dialog (mockup `cal-event-editor.html`, Bulwark components/calendar/
//! event-modal.tsx): title and calendar, all day, start and end (the toolkit's date picker with
//! its time field), repeat, reminders, location, guests, notes, and the footer (Delete, Show as,
//! Cancel, Save). It builds a `cal_editor::Form`; what a save writes is `cal_editor`'s
//! (`build_data`, `save_scoped`), run by the window (`window/calendar_view.rs`).
//!
//! Not here, for lack of a toolkit piece or of room: the custom repeat editor (an event whose
//! rule is not daily/weekly/monthly/yearly keeps it and shows "Custom"), guest suggestions from
//! the contacts, the time zone picker and "Add video call".

use super::calendar_page::Act;
use super::icons;
use super::metrics::Metrics;
use crate::cal_editor::{self as ce, Form, Person};
use crate::recurrence::Rule;
use crate::reminders::{self, EdRow, Row};
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Timelike};
use mdshared_ui::controls::button;
use mdshared_ui::controls::checkbox::{self, State};
use mdshared_ui::controls::ChoiceLook;
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::datepicker::{self, CalendarHit, Date, DatePicker, Labels, Outcome, Time};
use mdshared_ui::focus::draw_ring;
use mdshared_ui::gfx::{mix, Face, Painter, Rect, Rgb};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::overlay;
use mdshared_ui::theme::Palette;
use mdshared_ui::textarea::{Area, AreaColors, TabKey, TextArea};
use mdshared_ui::toggle::{self, Toggle};
use serde_json::{Map, Value};

const W: f32 = 760.0;
const ROW: f32 = 32.0;
const GAP: f32 = 16.0;
const NOTES_H: f32 = 56.0;

const REPEATS: [&str; 5] = ["Does not repeat", "Daily", "Weekly", "Monthly", "Yearly"];
/// The reminder choices: (amount, unit) as `reminders::Row` reads them.
const PRESETS: [(i64, i32); 10] = [(0, 0), (5, 1), (10, 1), (15, 1), (30, 1), (1, 2), (2, 2), (1, 3), (2, 3), (1, 4)];

/// What a save hands the window: the form, the event it edits and the occurrence it was opened on.
#[derive(Clone, Debug)]
pub struct Out {
    pub form: Form,
    /// The event as the window holds it (None: a new event).
    pub event: Option<Value>,
    /// The occurrence opened: (recurrence id, start, end) on the event's own clock.
    pub occ: Option<(String, NaiveDateTime, NaiveDateTime)>,
    /// The occurrence's id as the views name it.
    pub id: Option<String>,
    /// The event repeats: a save asks which occurrences.
    pub series: bool,
}

/// What the editor asks of the page.
#[derive(Clone, Debug, PartialEq)]
pub enum EdAct {
    None,
    Redraw,
    Close,
    Save,
    /// Delete the event (its occurrence id).
    Delete(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Foc { Title, StartDate, StartTime, EndDate, EndTime, Location, Guests, Notes }

#[derive(Clone, Debug, PartialEq)]
enum EHit {
    Title, Cal, AllDay, Start, End, Repeat, Reminder(usize), RemoveReminder(usize), AddReminder, Location, Guests, RemoveGuest(usize), Notes, Send,
    Delete, FreeBusy, Cancel, Save, Choice(usize), Backdrop,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DropKind { Calendar, Repeat, Reminder(Option<usize>), FreeBusy }

#[derive(Clone, Debug)]
struct Pop { kind: DropKind, anchor: Rect, items: Vec<String>, sel: usize }

pub struct Editor {
    event: Option<Value>,
    occ: Option<(String, NaiveDateTime, NaiveDateTime)>,
    occ_id: Option<String>,
    series: bool,
    title: FramedField,
    location: FramedField,
    pub notes: TextArea,
    pub notes_rect: Rect,
    send: bool,
    guest_field: FramedField,
    guests: Vec<Person>,
    organizer: bool,
    organizer_email: String,
    cals: Vec<(String, String, Rgb)>,
    cal: usize,
    all_day: Toggle,
    start: DatePicker,
    end: DatePicker,
    tz: Option<String>,
    repeat: i32,
    custom: Option<Rule>,
    rows: Vec<EdRow>,
    kept: Map<String, Value>,
    reserved: Vec<String>,
    use_default: bool,
    default_alerts: Option<Value>,
    freebusy: i32,
    privacy: Option<i32>,
    me: Vec<String>,
    first_weekday: u8,
    focus: Foc,
    drop: Option<Pop>,
    hits: Vec<(EHit, Rect)>,
    hover: Option<EHit>,
    pressed: Option<EHit>,
    start_r: Rect,
    end_r: Rect,
    area: Rect,
    ptr: (f32, f32),
    pub error: Option<String>,
    pub busy: bool,
    /// The save waits for the answer of which occurrences.
    pending: Option<Out>,
    today: NaiveDate,
    act: EdAct,
    prev_start: Option<NaiveDateTime>,
}

fn date_of(d: NaiveDate) -> Date { Date::new(d.year(), d.month() as u8, d.day() as u8).unwrap_or_else(|| Date::from_days(0)) }
fn naive_date(d: Date) -> NaiveDate { NaiveDate::from_ymd_opt(d.year(), d.month() as u32, d.day() as u32).unwrap_or_default() }
fn time_of(t: NaiveDateTime) -> Time { Time::new(t.hour() as u8, t.minute() as u8).unwrap_or_else(|| Time::new(9, 0).unwrap()) }

fn plain(label: &str, text: &str) -> FramedField {
    let mut f = FramedField::new().with_placeholder(label);
    f.field_mut().set_text(text);
    f
}

impl Editor {
    fn base(cals: &[Value], me: Vec<String>) -> Editor {
        let list: Vec<(String, String, Rgb)> = cals.iter().filter(|c| ce::writable(c, false) && c["_shared"] != true || (c["_shared"] == true && ce::writable(c, false)))
            .map(|c| (c["id"].as_str().unwrap_or("").to_string(), ce::calendar_label(c), super::calendar_page::color_of(cals, c["id"].as_str().unwrap_or("")))).collect();
        let mut guest = FramedField::new().with_placeholder("Add guests by email");
        guest.set_escape_clears(true);
        Editor {
            event: None, occ: None, occ_id: None, series: false,
            title: { let mut t = FramedField::new().with_placeholder("Add a title").with_face(Face::Semibold); t.set_escape_clears(false); t },
            location: plain("Add a place or a link", ""), notes: TextArea::new().tab_key(TabKey::MoveFocus).placeholder("Add notes"), notes_rect: Rect::default(), send: true,
            guest_field: guest, guests: vec![], organizer: true, organizer_email: me.first().cloned().unwrap_or_default(),
            cals: list, cal: 0, all_day: Toggle::new(false),
            start: DatePicker::new(None).with_time(Time::new(9, 0).unwrap()), end: DatePicker::new(None).with_time(Time::new(10, 0).unwrap()),
            tz: None, repeat: 0, custom: None, rows: vec![], kept: Map::new(), reserved: vec![], use_default: true, default_alerts: None, freebusy: 0, privacy: None,
            me, first_weekday: 0, focus: Foc::Title, drop: None, hits: vec![], hover: None, pressed: None, start_r: Rect::default(), end_r: Rect::default(),
            area: Rect::default(), ptr: (0.0, 0.0), error: None, busy: false, pending: None,
            today: NaiveDate::default(), act: EdAct::None, prev_start: None,
        }
    }

    /// The editor of a new event at `start`..`end` (all day: the days).
    pub fn new_event(start: NaiveDateTime, end: NaiveDateTime, all_day: bool, cals: &[Value], me: Vec<String>, tz: String, default_cal: Option<&str>) -> Editor {
        let mut e = Editor::base(cals, me);
        e.cal = default_cal.and_then(|d| e.cals.iter().position(|c| c.0 == d))
            .or_else(|| cals.iter().find(|c| c["isDefault"] == true).and_then(|c| e.cals.iter().position(|x| Some(x.0.as_str()) == c["id"].as_str())))
            .unwrap_or(0);
        e.tz = Some(tz);
        e.set_times(start, if all_day { start } else { end }, all_day);
        let id = e.cals.get(e.cal).map(|c| c.0.clone()).unwrap_or_default();
        let c = cals.iter().find(|c| c["id"] == id.as_str());
        e.default_alerts = ce::editor_defaults(None, c, &id, all_day);
        e.reserved = ce::reserved_alert_ids(cals, &id, None);
        e
    }

    /// The editor of an event. `event` is the event with the occurrence's own changes put over it;
    /// `occ`: the occurrence's recurrence id and its start and end on the event's own clock.
    pub fn edit(event: Value, occ_id: String, occ: Option<(String, NaiveDateTime, NaiveDateTime)>, cals: &[Value], me: Vec<String>) -> Editor {
        let mut e = Editor::base(cals, me);
        let cal_id = crate::calendar::first_calendar(&event);
        e.cal = match e.cals.iter().position(|c| c.0 == cal_id) {
            Some(i) => i,
            None => { // a calendar the user cannot add to still names the event's place
                let name = cals.iter().find(|c| c["id"] == cal_id.as_str()).map(ce::calendar_label).unwrap_or_else(|| "Calendar".into());
                e.cals.push((cal_id.clone(), name, super::calendar_page::color_of(cals, &cal_id)));
                e.cals.len() - 1
            }
        };
        let all_day = event["showWithoutTime"] == true;
        let (start, end, _) = ce::occurrence_of(&event, occ.as_ref().map(|o| o.0.as_str()));
        let (start, end) = occ.as_ref().map(|o| (o.1, o.2)).unwrap_or((start, end));
        e.title.field_mut().set_text(event["title"].as_str().unwrap_or(""));
        e.location.field_mut().set_text(&crate::calendar::location_of(&event));
        let notes = ce::description_text(&event);
        e.notes.set_text(&notes);
        e.tz = event["timeZone"].as_str().filter(|z| !z.is_empty() && !all_day).map(String::from);
        e.set_times(start, if all_day && end > start { end - Duration::days(1) } else { end }, all_day);
        let (rep, custom) = ce::repeat_choice(&event);
        e.repeat = rep;
        e.custom = custom;
        e.series = event["recurrenceRules"].as_array().is_some_and(|a| !a.is_empty()) || occ.as_ref().is_some_and(|o| !o.0.is_empty());
        e.organizer = ce::user_organizes(&event, &e.me) || event["participants"].as_object().is_none_or(|p| p.len() <= 1);
        e.guests = ce::attendees_of(&event);
        e.organizer_email = ce::event_organizer(&event).map(|p| p.email).unwrap_or_else(|| e.me.first().cloned().unwrap_or_default());
        let c = cals.iter().find(|c| c["id"] == cal_id.as_str());
        e.default_alerts = ce::editor_defaults(Some(&event), c, &cal_id, all_day);
        e.use_default = event["useDefaultAlerts"] == true;
        if !e.use_default {
            let (rows, kept) = reminders::rows_of(event.get("alerts"));
            e.rows = rows;
            e.kept = kept;
        }
        e.reserved = ce::reserved_alert_ids(cals, &cal_id, Some(&event));
        e.freebusy = if event["freeBusyStatus"] == "free" { 1 } else { 0 };
        e.privacy = match event["privacy"].as_str() { Some("private") => Some(1), Some("secret") => Some(2), Some("public") => Some(0), _ => None };
        e.occ_id = Some(occ_id);
        e.occ = occ;
        e.event = Some(event);
        e
    }

    pub fn focus_notes(&mut self) { self.focus = Foc::Notes; self.drop = None; }
    pub fn notes_focused(&self) -> bool { self.focus == Foc::Notes }
    /// What the editor holds, for the automation channel.
    pub fn summary(&self) -> Value {
        let f = self.form();
        serde_json::json!({"title": f.title, "start": f.start.to_string(), "end": f.end.to_string(), "repeat": f.repeat, "calendar": f.calendar, "guests": f.attendees.len(), "reminders": f.rows.len()})
    }

    pub fn request_save(&mut self) { self.act = EdAct::Save; }
    pub fn set_title(&mut self, t: &str) { self.title.field_mut().set_text(t); }
    pub fn set_location(&mut self, t: &str) { self.location.field_mut().set_text(t); }
    pub fn set_notes(&mut self, t: &str) { self.notes.set_text(t); }
    pub fn add_guest_text(&mut self, t: &str) -> Result<(), String> {
        self.guest_field.field_mut().set_text(t);
        if self.add_guest() { Ok(()) } else { Err(format!("{t} is not an email address")) }
    }
    pub fn set_all_day_on(&mut self, on: bool) { self.set_all_day(on); }
    pub fn set_repeat(&mut self, n: i32) { if (0..=4).contains(&n) { self.repeat = n; } }
    pub fn set_calendar_named(&mut self, name: &str) -> bool {
        match self.cals.iter().position(|c| c.1.eq_ignore_ascii_case(name) || c.0 == name) { Some(i) => { self.cal = i; true } None => false }
    }
    /// A reminder of `min` minutes before (None: none, the calendar's own no longer stand in).
    pub fn set_reminder_minutes(&mut self, min: Option<i64>) {
        self.touch_reminders();
        self.rows.clear();
        if let Some(m) = min { self.rows.push(EdRow { row: Row { value: m, unit: 1, action: 0 }, source: None }); }
    }
    pub fn set_range(&mut self, start: NaiveDateTime, end: NaiveDateTime) {
        let all = self.all_day.on();
        self.set_times(start, end, all);
    }

    /// The save of the occurrence moved to `start` (the event's own clock), its length kept.
    pub fn moved(&self, start: NaiveDateTime) -> Out {
        let mut f = self.form();
        let len = f.end - f.start;
        f.start = start;
        f.end = start + len;
        Out { form: f, event: self.event.clone(), occ: self.occ.clone(), id: self.occ_id.clone(), series: self.series }
    }

    pub fn set_week(&mut self, first_dow: u32) { self.first_weekday = if first_dow == 0 { 6 } else { 0 }; }

    fn set_times(&mut self, start: NaiveDateTime, end: NaiveDateTime, all_day: bool) {
        self.all_day = Toggle::new(all_day);
        self.start = DatePicker::new(Some(date_of(start.date())));
        self.end = DatePicker::new(Some(date_of(end.date())));
        if !all_day {
            self.start.set_time(Some(time_of(start)));
            self.end.set_time(Some(time_of(end)));
        }
    }

    fn start_dt(&self) -> NaiveDateTime {
        let d = self.start.date().map(naive_date).unwrap_or_default();
        let t = self.start.time().filter(|_| !self.all_day.on());
        d.and_hms_opt(t.map_or(0, |t| t.hour() as u32), t.map_or(0, |t| t.minute() as u32), 0).unwrap()
    }

    fn end_dt(&self) -> NaiveDateTime {
        let d = self.end.date().map(naive_date).unwrap_or_default();
        let t = self.end.time().filter(|_| !self.all_day.on());
        d.and_hms_opt(t.map_or(0, |t| t.hour() as u32), t.map_or(0, |t| t.minute() as u32), 0).unwrap()
    }

    /// The form the fields hold.
    pub fn form(&self) -> Form {
        let description = self.notes.text().to_string();
        Form {
            title: self.title.text().to_string(), description, location: self.location.text().to_string(),
            start: self.start_dt(), end: self.end_dt(), all_day: self.all_day.on(), tz: if self.all_day.on() { None } else { self.tz.clone() },
            calendar: self.cals.get(self.cal).map(|c| c.0.clone()).unwrap_or_default(), repeat: self.repeat, custom: self.custom.clone(),
            use_default_alerts: self.use_default, default_alerts: self.default_alerts.clone(), rows: self.rows.clone(), kept: self.kept.clone(),
            reserved_alert_ids: self.reserved.clone(), attendees: self.guests.clone(), send: self.send, organizer: self.organizer,
            freebusy: self.freebusy, privacy: self.privacy, me: self.me.clone(),
        }
    }

    fn out(&self) -> Out {
        Out { form: self.form(), event: self.event.clone(), occ: self.occ.clone(), id: self.occ_id.clone(), series: self.series }
    }

    /// The save the window runs: None while an address is still being typed wrong.
    pub fn save_out(&mut self) -> Option<Out> {
        if !self.guest_field.text().trim().is_empty() && !self.add_guest() { return None; }
        self.error = None;
        Some(self.out())
    }

    pub fn keep_pending(&mut self, out: Out) { self.pending = Some(out); }
    pub fn take_pending(&mut self) -> Option<Out> { self.pending.take() }

    fn add_guest(&mut self) -> bool {
        let t = self.guest_field.text().to_string();
        let mut added = 0;
        for part in t.split([',', ';']) {
            let part = part.trim();
            if part.is_empty() { continue; }
            match ce::parse_person(part) {
                Some(p) => { ce::add_attendees(&mut self.guests, vec![p], Some(self.organizer_email.as_str()), self.organizer, &self.me); added += 1; }
                None => { self.guest_field.set_error(format!("\u{201c}{part}\u{201d} is not an email address.")); return false; }
            }
        }
        if added > 0 || t.trim().is_empty() { self.guest_field.clear_error(); self.guest_field.field_mut().set_text(""); }
        true
    }

    fn deletable(&self) -> bool { self.event.is_some() }

    fn send_label(&self) -> &'static str { if self.organizer && !self.guests.is_empty() { "Save and send" } else { "Save" } }

    // ---------------- input ----------------

    pub fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        self.ptr = (x, y);
        let h = self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h.clone());
        let open = self.start.is_open() || self.end.is_open();
        let changed = h != self.hover || open;
        self.hover = h;
        changed
    }

    fn labels(&self) -> Labels {
        let mut l = Labels::english();
        l.first_weekday = self.first_weekday;
        for m in l.months.iter_mut() { *m = m.chars().take(3).collect(); }
        l
    }

    fn today_date(today: NaiveDate) -> Date { date_of(today) }

    pub fn press(&mut self, x: f32, y: f32, clicks: u8) -> Act {
        let _ = clicks;
        self.ptr = (x, y);
        if let Some(d) = self.drop.clone() {
            let h = self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h.clone());
            self.drop = None;
            if let Some(EHit::Choice(i)) = h { self.choose(d.kind, i); }
            return Act::Redraw;
        }
        // an open calendar takes the press first
        let today = Self::today_date(self.area_today());
        let labels = self.labels();
        for which in 0..2 {
            let (pk, r) = if which == 0 { (&mut self.start, self.start_r) } else { (&mut self.end, self.end_r) };
            if pk.is_open() {
                let before = pk.date();
                let o = pk.press(r, self.area, x, y, today, &labels);
                let changed = o == Outcome::Changed && pk.date() != before;
                if changed && which == 0 { self.after_start(before); }
                if o != Outcome::ClosedOutside { return Act::Redraw; }
            }
        }
        let h = self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h.clone());
        self.pressed = h.clone();
        match h {
            Some(EHit::Start) => {
                self.focus = if self.start.parts(self.start_r).1.is_some_and(|t| t.contains(x, y)) { Foc::StartTime } else { Foc::StartDate };
                let before = self.start.date();
                let o = self.start.press(self.start_r, self.area, x, y, today, &labels);
                if o == Outcome::Changed && self.start.date() != before { self.after_start(before); }
            }
            Some(EHit::End) => {
                self.focus = if self.end.parts(self.end_r).1.is_some_and(|t| t.contains(x, y)) { Foc::EndTime } else { Foc::EndDate };
                self.end.press(self.end_r, self.area, x, y, today, &labels);
            }
            Some(EHit::Title) => { self.focus = Foc::Title; }
            Some(EHit::Location) => { self.focus = Foc::Location; }
            Some(EHit::Guests) => { self.focus = Foc::Guests; }
            Some(EHit::Notes) => { self.focus = Foc::Notes; }
            _ => {}
        }
        Act::Redraw
    }

    /// Today as the page told the editor (set on every draw).
    fn area_today(&self) -> NaiveDate { self.today }

    pub fn release(&mut self, x: f32, y: f32) -> Act {
        self.ptr = (x, y);
        self.start.release(self.start_r, x, y);
        self.end.release(self.end_r, x, y);
        let Some(p) = self.pressed.take() else { return Act::Redraw };
        let over = self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h.clone());
        if over.as_ref() != Some(&p) { return Act::Redraw; }
        match p {
            EHit::Cancel => return self.finish(EdAct::Close),
            EHit::Save => return self.finish(EdAct::Save),
            EHit::Delete => { if let Some(id) = self.occ_id.clone() { return self.finish(EdAct::Delete(id)); } }
            EHit::Send => self.send = !self.send,
            EHit::AllDay => { let on = !self.all_day.on(); self.set_all_day(on); }
            EHit::Cal => self.open_drop(DropKind::Calendar),
            EHit::Repeat => self.open_drop(DropKind::Repeat),
            EHit::FreeBusy => self.open_drop(DropKind::FreeBusy),
            EHit::Reminder(i) => self.open_drop(DropKind::Reminder(Some(i))),
            EHit::AddReminder => self.open_drop(DropKind::Reminder(None)),
            EHit::RemoveReminder(i) => { self.touch_reminders(); if i < self.rows.len() { self.rows.remove(i); } }
            EHit::RemoveGuest(i) => { if i < self.guests.len() { self.guests.remove(i); } }
            _ => {}
        }
        Act::Redraw
    }

    fn set_all_day(&mut self, on: bool) {
        if self.all_day.on() == on { return; }
        let (s, e) = (self.start_dt(), self.end_dt());
        self.all_day = Toggle::new(on);
        if on {
            self.start.set_time(None);
            self.end.set_time(None);
        } else {
            let st = s.date().and_hms_opt(9, 0, 0).unwrap();
            self.start.set_time(Some(time_of(st)));
            self.end.set_time(Some(time_of(st + Duration::hours(1))));
            if e.date() < s.date() { self.end.set_date(Some(date_of(s.date()))); }
        }
        if self.focus == Foc::StartTime { self.focus = Foc::StartDate; }
        if self.focus == Foc::EndTime { self.focus = Foc::EndDate; }
    }

    /// The reminders the user touches are theirs: the calendar's defaults no longer stand in.
    fn touch_reminders(&mut self) {
        if self.use_default {
            self.use_default = false;
            let (rows, kept) = reminders::rows_of(self.default_alerts.as_ref());
            // defaults are copied as new alerts, not as the calendar's own ones
            self.rows = rows.into_iter().map(|r| EdRow { row: r.row, source: None }).collect();
            if self.kept.is_empty() { self.kept = Map::new(); }
            let _ = kept;
        }
    }

    fn open_drop(&mut self, kind: DropKind) {
        let anchor = self.hits.iter().find(|(h, _)| match (kind, h) {
            (DropKind::Calendar, EHit::Cal) | (DropKind::Repeat, EHit::Repeat) | (DropKind::FreeBusy, EHit::FreeBusy) | (DropKind::Reminder(None), EHit::AddReminder) => true,
            (DropKind::Reminder(Some(i)), EHit::Reminder(j)) => i == *j,
            _ => false,
        }).map(|(_, r)| *r).unwrap_or_default();
        let (items, sel) = match kind {
            DropKind::Calendar => (self.cals.iter().map(|c| c.1.clone()).collect(), self.cal),
            DropKind::Repeat => {
                let mut v: Vec<String> = REPEATS.iter().map(|s| s.to_string()).collect();
                if let Some(r) = &self.custom { v.push(format!("Custom: {}", r.summary())); }
                (v, self.repeat as usize)
            }
            DropKind::FreeBusy => (vec!["Show as busy".into(), "Show as free".into()], self.freebusy as usize),
            DropKind::Reminder(_) => {
                let mut v: Vec<String> = PRESETS.iter().map(|&(value, unit)| reminders::row_label(&Row { value, unit, action: 0 })).collect();
                if matches!(kind, DropKind::Reminder(Some(_))) { v.insert(0, "No reminder".into()); }
                (v, 0)
            }
        };
        self.drop = Some(Pop { kind, anchor, items, sel });
    }

    fn choose(&mut self, kind: DropKind, i: usize) {
        match kind {
            DropKind::Calendar => {
                if i < self.cals.len() { self.cal = i; }
            }
            DropKind::Repeat => { if i <= 5 { self.repeat = i as i32; if i == 5 && self.custom.is_none() { self.repeat = 0; } } }
            DropKind::FreeBusy => self.freebusy = i as i32,
            DropKind::Reminder(None) => {
                self.touch_reminders();
                if let Some(&(value, unit)) = PRESETS.get(i) { self.rows.push(EdRow { row: Row { value, unit, action: 0 }, source: None }); }
            }
            DropKind::Reminder(Some(at)) => {
                self.touch_reminders();
                if i == 0 { if at < self.rows.len() { self.rows.remove(at); } }
                else if let (Some(&(value, unit)), Some(r)) = (PRESETS.get(i - 1), self.rows.get_mut(at)) { r.row = Row { value, unit, action: r.row.action }; }
            }
        }
    }

    fn after_start(&mut self, before: Option<Date>) {
        // the end keeps its distance from the start (Bulwark shiftedEnd)
        let Some(b) = before else { return };
        let prev_start = naive_date(b).and_time(self.start.time().map(|t| chrono::NaiveTime::from_hms_opt(t.hour() as u32, t.minute() as u32, 0).unwrap()).unwrap_or_default());
        let end_before = self.end_dt();
        if let Some(e) = ce::shifted_end(prev_start, end_before, self.start_dt()) {
            self.end.set_date(Some(date_of(e.date())));
            if !self.all_day.on() { self.end.set_time(Some(time_of(e))); }
        }
    }

    fn finish(&mut self, a: EdAct) -> Act {
        // the page reads this through `take_act`
        self.act = a;
        Act::Redraw
    }

    pub fn take_act(&mut self) -> EdAct { std::mem::replace(&mut self.act, EdAct::None) }

    pub fn key(&mut self, name: &KeyName, mods: Mods, typed: Option<&str>, today: NaiveDate) -> Act {
        self.today = today;
        if self.busy { return Act::None; }
        if let Some(d) = self.drop.as_mut() {
            match name {
                KeyName::Escape => { self.drop = None; }
                KeyName::Down => d.sel = (d.sel + 1).min(d.items.len().saturating_sub(1)),
                KeyName::Up => d.sel = d.sel.saturating_sub(1),
                KeyName::Enter => { let (k, i) = (d.kind, d.sel); self.drop = None; self.choose(k, i); }
                _ => {}
            }
            return Act::Redraw;
        }
        let labels = self.labels();
        let td = date_of(today);
        // a calendar open takes the keys
        if self.start.is_open() { let b = self.start.date(); let o = self.start.key(name, mods, self.start_r, self.area, td, &labels); if o == Outcome::Changed { self.after_start(b); } if o != Outcome::Unused { return Act::Redraw; } }
        if self.end.is_open() { let o = self.end.key(name, mods, self.end_r, self.area, td, &labels); if o != Outcome::Unused { return Act::Redraw; } }
        if *name == KeyName::Escape { return self.finish(EdAct::Close); }
        if *name == KeyName::Enter && mods.ctrl { return self.finish(EdAct::Save); }
        if *name == KeyName::Tab { self.tab(mods.shift); return Act::Redraw; }
        match self.focus {
            Foc::StartDate => { let b = self.start.date(); let o = self.start.key(name, mods, self.start_r, self.area, td, &labels); if o == Outcome::Changed { self.after_start(b); } }
            Foc::StartTime => { let b = self.start.date(); let _ = b; let o = self.start.time_key(name, mods); if o == Outcome::Changed { self.after_start_time(); } }
            Foc::EndDate => { self.end.key(name, mods, self.end_r, self.area, td, &labels); }
            Foc::EndTime => { self.end.time_key(name, mods); }
            Foc::Title => { if *name == KeyName::Enter { self.tab(false); } else { self.text_key(Foc::Title, name, mods, typed); } }
            Foc::Location => { if *name == KeyName::Enter { self.tab(false); } else { self.text_key(Foc::Location, name, mods, typed); } }
            Foc::Notes => { self.text_key(Foc::Notes, name, mods, typed); }
            Foc::Guests => {
                if *name == KeyName::Enter || (*name == KeyName::Char(',')) && typed.is_none() { self.add_guest(); }
                else if *name == KeyName::Backspace && self.guest_field.is_empty() { self.guests.pop(); }
                else { self.text_key(Foc::Guests, name, mods, typed); }
            }
        }
        Act::Redraw
    }

    fn after_start_time(&mut self) {
        // moving the start time moves the end with it
        if let Some(prev) = self.prev_start { if let Some(e) = ce::shifted_end(prev, self.end_dt(), self.start_dt()) { self.end.set_date(Some(date_of(e.date()))); self.end.set_time(Some(time_of(e))); } }
    }

    fn text_key(&mut self, f: Foc, name: &KeyName, mods: Mods, typed: Option<&str>) {
        if f == Foc::Notes { return; }
        let fld = match f { Foc::Title => &mut self.title, Foc::Location => &mut self.location, _ => &mut self.guest_field };
        let _ = fld.key(name, mods, typed, true, false);
        if f == Foc::Guests { self.guest_field.clear_error(); }
    }

    fn stops(&self) -> Vec<Foc> {
        let mut v = vec![Foc::Title, Foc::StartDate];
        if !self.all_day.on() { v.push(Foc::StartTime); }
        v.push(Foc::EndDate);
        if !self.all_day.on() { v.push(Foc::EndTime); }
        v.extend([Foc::Location, Foc::Guests, Foc::Notes]);
        v
    }

    fn tab(&mut self, back: bool) {
        let s = self.stops();
        let at = s.iter().position(|f| *f == self.focus).unwrap_or(0);
        self.prev_start = Some(self.start_dt());
        self.focus = s[if back { (at + s.len() - 1) % s.len() } else { (at + 1) % s.len() }];
    }

    // ---------------- drawing ----------------

    fn icon_row(&self, p: &mut Painter, pal: &Palette, x: f32, y: f32, icon: &str) {
        p.icon(icon, 16.0, x + 8.0, y + ROW / 2.0, pal.muted);
    }

    fn dropdown(&mut self, p: &mut Painter, pal: &Palette, r: Rect, label: &str, hit: EHit, dot: Option<Rgb>) {
        let hot = self.hover.as_ref() == Some(&hit);
        p.frame(r, 6.0, if hot { pal.hover } else { pal.field }, mix(pal.line, pal.text, 0.3));
        let mut x = r.x + 10.0;
        if let Some(c) = dot { p.rbox(Rect::new(x, r.cy() - 3.5, 7.0, 7.0), 1.5, c); x += 14.0; }
        p.text(Face::Ui, 13.0, x, r.cy(), label, pal.text, r.right() - x - 26.0);
        p.icon(icons::DOWN, 12.0, r.right() - 14.0, r.cy(), pal.muted);
        self.hits.push((hit, r));
    }

    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, win: Rect, m: &Metrics, focused: bool, today: NaiveDate) {
        self.today = today;
        self.hits.clear();
        self.area = win;
        let labels = self.labels();
        let td = date_of(today);
        let n_rows = self.rows.len().max(1);
        let guest_lines = 1 + self.guests.len() / 5;
        let body_h = 24.0 + 40.0 + GAP + ROW + GAP + ROW + (n_rows.saturating_sub(1)) as f32 * (ROW + 8.0) + GAP + ROW + GAP + ROW + guest_lines.saturating_sub(1) as f32 * (ROW + 4.0) + GAP + NOTES_H + 24.0 + if self.organizer && !self.guests.is_empty() { 30.0 } else { 0.0 }
            + if self.error.is_some() { 24.0 } else { 0.0 };
        p.fill_a(win, [0, 0, 0], if pal.dark { 0.45 } else { 0.28 });
        let c0 = overlay::dialog_card(W, body_h + overlay::DIALOG_FOOTER, win.w, win.h);
        let card = Rect::new(c0.x + win.x, win.y + (win.h - c0.h) * 0.5, c0.w, c0.h);
        let foot = overlay::draw_dialog_card(p, pal, card);
        let x0 = card.x + overlay::DIALOG_PAD;
        let iw = card.w - 2.0 * overlay::DIALOG_PAD;
        let mut y = card.y + overlay::DIALOG_PAD;
        let ring = true;
        // title and calendar
        let cal_w = 170.0;
        let tr = Rect::new(x0, y, iw - cal_w - GAP, 40.0);
        field::draw(p, pal, tr, &mut self.title, field::Look { focused: self.focus == Foc::Title, ..Default::default() }, self.focus == Foc::Title && focused);
        self.hits.push((EHit::Title, tr));
        let cal = self.cals.get(self.cal).cloned().unwrap_or_default();
        self.dropdown(p, pal, Rect::new(tr.right() + GAP, y + 4.0, cal_w, 32.0), &cal.1, EHit::Cal, Some(cal.2));
        y += 40.0 + GAP;
        // when
        self.icon_row(p, pal, x0, y, icons::CLOCK);
        let mut x = x0 + 32.0;
        let pick_w = if self.all_day.on() { 150.0 } else { 150.0 + datepicker::TIME_GAP + datepicker::TIME_W };
        self.start_r = Rect::new(x, y, pick_w, ROW);
        datepicker::draw(p, pal, self.start_r, &mut self.start, &labels, datepicker::Look { date_focused: self.focus == Foc::StartDate && focused, time_focused: self.focus == Foc::StartTime && focused, ring, ..Default::default() });
        self.hits.push((EHit::Start, self.start_r));
        x = self.start_r.right() + 10.0;
        p.text(Face::Ui, 13.0, x, y + ROW / 2.0, "to", pal.muted, 20.0);
        x += 26.0;
        self.end_r = Rect::new(x, y, pick_w, ROW);
        datepicker::draw(p, pal, self.end_r, &mut self.end, &labels, datepicker::Look { date_focused: self.focus == Foc::EndDate && focused, time_focused: self.focus == Foc::EndTime && focused, ring, ..Default::default() });
        self.hits.push((EHit::End, self.end_r));
        // all day: right-aligned when it fits, else under
        let tg = Rect::new((card.right() - overlay::DIALOG_PAD - 40.0 - 66.0).max(self.end_r.right() + 12.0), y + 6.0, toggle::TOGGLE_W, toggle::TOGGLE_H);
        toggle::draw_toggle(p, pal, tg, &self.all_day, toggle::Look { hovered: self.hover == Some(EHit::AllDay), ..Default::default() });
        p.text(Face::Ui, 13.0, tg.right() + 8.0, y + ROW / 2.0, "All day", pal.text, 60.0);
        self.hits.push((EHit::AllDay, Rect::new(tg.x, y, tg.w + 70.0, ROW)));
        y += ROW + GAP;
        // repeat and reminders
        self.icon_row(p, pal, x0, y, icons::RELOAD);
        let rep = match self.repeat { 5 => self.custom.as_ref().map(|r| r.summary()).unwrap_or_else(|| "Custom".into()), i => REPEATS[(i as usize).min(4)].to_string() };
        self.dropdown(p, pal, Rect::new(x0 + 32.0, y, 260.0, ROW), &rep, EHit::Repeat, None);
        let bx = x0 + 32.0 + 260.0 + 24.0;
        p.icon(icons::BELL, 16.0, bx + 8.0, y + ROW / 2.0, pal.muted);
        let first_label = if self.use_default { format!("Default: {}", reminders::alerts_label(self.default_alerts.as_ref())) } else if let Some(r) = self.rows.first() { reminders::row_label(&r.row) } else { "No reminder".into() };
        let mut ry = y;
        if self.rows.is_empty() {
            self.dropdown(p, pal, Rect::new(bx + 32.0, ry, 220.0, ROW), &first_label, EHit::AddReminder, None);
        } else {
            for i in 0..self.rows.len() {
                let label = reminders::row_label(&self.rows[i].row);
                self.dropdown(p, pal, Rect::new(bx + 32.0, ry, 220.0, ROW), &label, EHit::Reminder(i), None);
                let xr = Rect::new(bx + 32.0 + 224.0, ry, 28.0, ROW);
                if self.hover == Some(EHit::RemoveReminder(i)) { p.rbox(xr.inset(2.0), 5.0, pal.hover); }
                p.icon(icons::CROSS, 12.0, xr.cx(), xr.cy(), pal.muted);
                self.hits.push((EHit::RemoveReminder(i), xr));
                if i == 0 {
                    let w = button::width_with_icon(p, "Add", button::Kind::Subtle);
                    let ar = Rect::new(xr.right() + 4.0, ry, w, ROW);
                    button::draw_with_icon(p, pal, ar, Some(icons::PLUS), "Add", button::Kind::Subtle, button::Look { hovered: self.hover == Some(EHit::AddReminder), ..Default::default() });
                    self.hits.push((EHit::AddReminder, ar));
                }
                ry += ROW + 8.0;
            }
        }
        if self.rows.is_empty() {
            let w = button::width_with_icon(p, "Add", button::Kind::Subtle);
            let ar = Rect::new(bx + 32.0 + 224.0, y, w, ROW);
            button::draw_with_icon(p, pal, ar, Some(icons::PLUS), "Add", button::Kind::Subtle, button::Look { hovered: self.hover == Some(EHit::AddReminder), ..Default::default() });
            self.hits.push((EHit::AddReminder, ar));
        }
        y = ry.max(y + ROW) + if self.rows.len() > 1 { 0.0 } else { 0.0 } + GAP - if self.rows.len() > 1 { 8.0 } else { 0.0 };
        // where
        self.icon_row(p, pal, x0, y, icons::INFO);
        let lr = Rect::new(x0 + 32.0, y, iw - 32.0, ROW);
        field::draw(p, pal, lr, &mut self.location, field::Look { focused: self.focus == Foc::Location, ..Default::default() }, self.focus == Foc::Location && focused);
        self.hits.push((EHit::Location, lr));
        y += ROW + GAP;
        // guests
        self.icon_row(p, pal, x0, y, icons::PEOPLE);
        let gr = Rect::new(x0 + 32.0, y, iw - 32.0, ROW);
        // the chips stand in the row, the input after them (a wrapped row when they do not fit)
        let mut gy = gr.y;
        let mut gx = gr.x;
        for i in 0..self.guests.len() {
            let g = self.guests[i].clone();
            let label = if g.name.is_empty() { g.email.clone() } else { g.name.clone() };
            let w = (p.measure(Face::Ui, 12.0, &label) + 44.0).min(gr.w);
            if gx + w > gr.right() - 140.0 && gx > gr.x { gx = gr.x; gy += ROW + 4.0; }
            let chip = Rect::new(gx, gy + 4.0, w, 24.0);
            p.frame(chip, 12.0, mix(pal.popup, pal.text, 0.05), pal.popup_line);
            p.text(Face::Ui, 12.0, chip.x + 10.0, chip.cy(), &label, pal.text, w - 36.0);
            let xr = Rect::new(chip.right() - 24.0, chip.y, 24.0, 24.0);
            p.icon(icons::CROSS, 10.0, xr.cx(), xr.cy(), pal.muted);
            self.hits.push((EHit::RemoveGuest(i), xr));
            gx += w + 6.0;
        }
        let fr = Rect::new(gx, gy, (gr.right() - gx).max(120.0), ROW);
        field::draw(p, pal, fr, &mut self.guest_field, field::Look { focused: self.focus == Foc::Guests, ..Default::default() }, self.focus == Foc::Guests && focused);
        self.hits.push((EHit::Guests, Rect::new(gr.x, gr.y, gr.w, gy + ROW - gr.y)));
        y = gy + ROW + GAP;
        if self.organizer && !self.guests.is_empty() {
            let rr = checkbox::rect(p, Rect::new(x0 + 28.0, y - 4.0, iw - 28.0, 28.0), "Send invitations to participants");
            let cl = ChoiceLook { hovered: self.hover == Some(EHit::Send), ..Default::default() };
            checkbox::draw(p, pal, rr, "Send invitations to participants", if self.send { State::Checked } else { State::Unchecked }, cl);
            self.hits.push((EHit::Send, rr));
            y += 30.0;
        }
        // notes
        self.icon_row(p, pal, x0, y, icons::DOC);
        let nr = Rect::new(x0 + 32.0, y, iw - 32.0, NOTES_H);
        p.frame(nr, 6.0, pal.field, if self.focus == Foc::Notes && focused { pal.accent } else { mix(pal.line, pal.text, 0.3) });
        self.notes_rect = Rect::new(nr.x + 8.0, nr.y + 4.0, nr.w - 12.0, nr.h - 8.0);
        let colors = AreaColors::from_palette(pal);
        self.notes.draw(p, Area::new(self.notes_rect, Face::Ui, 13.0, p.scale), &colors, self.focus == Foc::Notes && focused, true);
        self.notes.draw_bars(p, pal, Area::new(self.notes_rect, Face::Ui, 13.0, p.scale), false);
        self.hits.push((EHit::Notes, nr));
        y = nr.bottom() + GAP;
        if let Some(e) = &self.error {
            p.text(Face::Ui, m.text_small, x0, y + 8.0, e, if pal.dark { [0xff, 0x99, 0xa4] } else { pal.danger }, iw);
        }
        // the footer
        let by = foot.y + (overlay::DIALOG_FOOTER - 32.0) / 2.0;
        let mut fx = foot.x + overlay::DIALOG_PAD;
        if self.deletable() {
            let w = button::width_with_icon(p, "Delete", button::Kind::Subtle);
            let dr = Rect::new(fx, by, w, 32.0);
            button::draw_with_icon(p, pal, dr, Some(icons::DELETE), "Delete", button::Kind::Subtle, button::Look { hovered: self.hover == Some(EHit::Delete), pressed: self.pressed == Some(EHit::Delete), ..Default::default() });
            self.hits.push((EHit::Delete, dr));
            fx = dr.right() + 8.0;
        }
        let fb = if self.freebusy == 1 { "Show as free" } else { "Show as busy" };
        self.dropdown(p, pal, Rect::new(fx, by + 2.0, 140.0, 28.0), fb, EHit::FreeBusy, None);
        let label = self.send_label();
        let sw = overlay::dialog_button_w(p, label);
        let save = Rect::new(foot.right() - overlay::DIALOG_PAD - sw, by, sw, 32.0);
        let cw = overlay::dialog_button_w(p, "Cancel");
        let cancel = Rect::new(save.x - 8.0 - cw, by, cw, 32.0);
        overlay::draw_dialog_button(p, pal, cancel, "Cancel", false, self.hover == Some(EHit::Cancel), self.pressed == Some(EHit::Cancel));
        if self.busy { overlay::draw_dialog_button_disabled(p, pal, save, "Saving\u{2026}", true); } else { overlay::draw_dialog_button(p, pal, save, label, true, self.hover == Some(EHit::Save), self.pressed == Some(EHit::Save)); }
        self.hits.push((EHit::Cancel, cancel));
        self.hits.push((EHit::Save, save));
        // popups last
        for pk in [&self.start, &self.end] {
            if pk.is_open() {
                let hov = pk.calendar_layout().zip(pk.calendar()).and_then(|(l, c)| l.hit(c, if labels.first_weekday < 7 { labels.first_weekday } else { 0 }, self.ptr.0, self.ptr.1));
                datepicker::draw_popup(p, pal, pk, &labels, td, hov.filter(|h| matches!(h, CalendarHit::Day(_) | CalendarHit::Previous | CalendarHit::Next)), false);
            }
        }
        if let Some(d) = self.drop.clone() {
            let w = d.anchor.w.max(d.items.iter().map(|s| p.measure(Face::Ui, 13.0, s)).fold(0.0f32, f32::max) + 32.0);
            let h = d.items.len() as f32 * 30.0 + 8.0;
            let mut r = Rect::new(d.anchor.x, d.anchor.bottom() + 2.0, w, h);
            if r.bottom() > self.area.bottom() - 8.0 { r.y = (d.anchor.y - h - 2.0).max(8.0); }
            p.shadow(r, 8.0, pal.dark);
            p.frame(r, 8.0, pal.popup, pal.popup_line);
            for (i, label) in d.items.iter().enumerate() {
                let row = Rect::new(r.x + 4.0, r.y + 4.0 + i as f32 * 30.0, r.w - 8.0, 30.0);
                if self.hover == Some(EHit::Choice(i)) || (i == d.sel && self.hover.is_none()) { p.rbox(row, 5.0, pal.hover); }
                if i == d.sel { p.rbox(Rect::new(row.x, row.y + 6.0, 3.0, row.h - 12.0), 1.5, pal.accent); }
                p.text(Face::Ui, 13.0, row.x + 12.0, row.cy(), label, pal.text, row.w - 20.0);
                self.hits.push((EHit::Choice(i), row));
            }
        }
        if self.focus == Foc::Notes || self.focus == Foc::Location { let _ = draw_ring; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cals() -> Vec<Value> {
        vec![json!({"id": "c1", "name": "Personal", "isDefault": true, "myRights": {"mayWriteAll": true}}),
             json!({"id": "c2", "name": "Holidays", "myRights": {"mayWriteAll": false, "mayWriteOwn": false, "mayAddItems": false}})]
    }

    fn dt(s: &str) -> NaiveDateTime { crate::recurrence::parse_local(s).unwrap() }

    #[test]
    fn a_new_event_is_built_from_the_fields() {
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec!["me@example.com".into()], "Europe/Berlin".into(), None);
        e.title.field_mut().set_text("  Review  ");
        e.location.field_mut().set_text("Room 2");
        e.guest_field.field_mut().set_text("bob@example.org");
        assert!(e.save_out().is_some());
        let out = e.out();
        assert_eq!(out.form.calendar, "c1", "the default calendar, not the read-only one");
        assert_eq!(e.cals.len(), 1);
        let (d, send) = ce::build_data(&out.form, None, None);
        assert_eq!(d["title"], "Review");
        assert_eq!(d["start"], "2026-11-27T14:00:00");
        assert_eq!(d["duration"], "PT1H");
        assert_eq!(d["timeZone"], "Europe/Berlin");
        assert_eq!(d["locations"]["l1"]["name"], "Room 2");
        assert!(send, "an organizer with a guest sends the invitation");
        assert!(d["participants"].is_object());
        assert_eq!(e.send_label(), "Save and send");
    }

    #[test]
    fn all_day_is_one_day_and_back_to_a_time() {
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec![], "UTC".into(), None);
        e.set_all_day(true);
        let f = e.form();
        assert!(f.all_day && f.tz.is_none());
        assert_eq!(ce::build_data(&f, None, None).0["duration"], "P1D");
        e.end.set_date(Some(date_of(NaiveDate::from_ymd_opt(2026, 11, 29).unwrap())));
        assert_eq!(ce::build_data(&e.form(), None, None).0["duration"], "P3D");
        e.set_all_day(false);
        assert_eq!(e.start_dt(), dt("2026-11-27T09:00:00"));
        assert_eq!(e.end_dt(), dt("2026-11-29T10:00:00"));
    }

    #[test]
    fn moving_the_start_date_moves_the_end() {
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:30:00"), false, &cals(), vec![], "UTC".into(), None);
        let before = e.start.date();
        e.start.set_date(Some(date_of(NaiveDate::from_ymd_opt(2026, 12, 2).unwrap())));
        e.after_start(before);
        assert_eq!(e.end_dt(), dt("2026-12-02T15:30:00"));
    }

    #[test]
    fn an_untouched_edit_writes_nothing_new() {
        let ev = json!({"id": "e1", "title": "Q3 planning", "start": "2026-11-26T09:30:00", "duration": "PT1H30M", "timeZone": "Europe/Berlin", "showWithoutTime": false,
            "calendarIds": {"c1": true}, "description": "Line one\nLine two", "useDefaultAlerts": false,
            "alerts": {"a1": {"@type": "Alert", "trigger": {"@type": "OffsetTrigger", "offset": "-PT15M", "relativeTo": "start"}, "action": "display"}},
            "locations": {"l1": {"@type": "Location", "name": "Room 2"}}});
        let e = Editor::edit(ev.clone(), "e1".into(), None, &cals(), vec!["me@example.com".into()]);
        let f = e.form();
        assert_eq!(f.title, "Q3 planning");
        assert_eq!(f.description, "Line one\nLine two", "a note with line breaks is kept whole until it is edited");
        assert_eq!(e.start_dt(), dt("2026-11-26T09:30:00"));
        assert_eq!(e.end_dt(), dt("2026-11-26T11:00:00"));
        let (d, _) = ce::build_data(&f, Some(&ev), None);
        assert!(d.get("description").is_none() && d.get("locations").is_none(), "unchanged fields stay out of the patch");
        assert!(d.get("alerts").is_none(), "the reminder row left as it was keeps its alert");
        // edited: the new text goes
        let mut e = e;
        e.notes.set_text("New notes");
        assert_eq!(e.form().description, "New notes");
    }

    #[test]
    fn reminders_are_rows_and_touching_them_leaves_the_defaults() {
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec![], "UTC".into(), None);
        assert!(e.form().use_default_alerts);
        e.choose(DropKind::Reminder(None), 3);
        let f = e.form();
        assert!(!f.use_default_alerts);
        assert_eq!(f.rows.len(), 1);
        assert_eq!(reminders::row_label(&f.rows[0].row), "15 minutes before");
        e.choose(DropKind::Reminder(Some(0)), 0);
        assert!(e.form().rows.is_empty(), "No reminder removes the row");
    }

    #[test]
    fn a_series_occurrence_asks_which_ones() {
        let ev = json!({"id": "s1", "title": "Standup", "start": "2026-11-02T09:00:00", "duration": "PT30M", "timeZone": "UTC", "calendarIds": {"c1": true},
            "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "weekly"}]});
        let e = Editor::edit(ev, "s1|2026-11-09T09:00:00".into(), Some(("2026-11-09T09:00:00".into(), dt("2026-11-09T09:00:00"), dt("2026-11-09T09:30:00"))), &cals(), vec![]);
        assert!(e.out().series);
        assert_eq!(e.repeat, 2);
        assert_eq!(e.start_dt(), dt("2026-11-09T09:00:00"));
    }

    #[test]
    fn a_chosen_repeat_reaches_the_data() {
        let mut e = Editor::new_event(dt("2026-12-07T09:00:00"), dt("2026-12-07T10:00:00"), false, &cals(), vec![], "UTC".into(), None);
        e.set_repeat(2);
        let f = e.save_out().unwrap().form;
        assert_eq!(f.repeat, 2);
        let (d, _) = ce::build_data(&f, None, None);
        assert_eq!(d["recurrenceRules"][0]["frequency"], "weekly");
    }

    #[test]
    fn a_bad_address_stays_in_the_field() {
        let mut e = Editor::new_event(dt("2026-11-27T14:00:00"), dt("2026-11-27T15:00:00"), false, &cals(), vec!["me@example.com".into()], "UTC".into(), None);
        e.guest_field.field_mut().set_text("not an address");
        assert!(e.save_out().is_none());
        assert!(e.guest_field.error().is_some());
        e.guest_field.field_mut().set_text("a@example.org, b@example.org");
        assert!(e.save_out().is_some());
        assert_eq!(e.guests.len(), 2);
    }
}
