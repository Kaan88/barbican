//! The Calendar screen (Bulwark calendar-view, calendar-sidebar, mini-calendar, agenda and task
//! views; mockups `docs/mockups/cal-*.html`): one page that draws the sidebar (New event, the
//! mini month, the calendar list) and the content (Day, Week, Month, Agenda or Tasks) from the
//! occurrences `crate::calendar` expanded. The window's side (loading, the server, the demo) is
//! `window/calendar_view.rs`; this module only draws, hit-tests and turns presses, drags and keys
//! into [`Act`]s. The event editor dialog is `calendar_editor`.
//!
//! The page holds no JMAP objects: an occurrence is an [`Occ`] and the glue looks the event up by
//! its id when the page asks for [`Act::Edit`].

use super::calendar_editor::{self as ced, EdAct, Editor};
use super::icons;
use super::layout;
use super::metrics::Metrics;
use super::task_panel::{TAct, TaskPanel};
use crate::cal_extra::{AgendaRow, TaskItem};
use crate::cal_fmt::DateFmt;
use crate::calendar::Occ;
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Timelike};
use mdshared_ui::controls::button;
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::gfx::{mix, Face, Painter, Rect, Rgb};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::menu::{Item, Lead, MarkedItem, Menu};
use mdshared_ui::overlay;
use std::collections::HashMap;
use mdshared_ui::pane;
use mdshared_ui::segments;
use mdshared_ui::theme::Palette;
use mdshared_ui::textfield::FieldInput;
use super::textin::{self, Fields, Slot};

pub const HEAD_H: f32 = 52.0;
pub const GUTTER: f32 = 56.0;
pub const HOUR: f32 = 48.0;
const DAYS_H: f32 = 64.0;
const ALLDAY_MIN: f32 = 28.0;
const CHIP_H: f32 = 20.0;
const MONTH_HEAD: f32 = 28.0;
const DETAILS_W: f32 = 320.0;
const TASKS_DETAILS_W: f32 = 340.0;
/// The first hour the time grid shows at the top (the mockups' 07:00).
pub const FIRST_HOUR: i32 = 7;
const SNAP_MIN: i64 = 15;
const DRAG_PX: f32 = 4.0;

/// Which view the content shows. The numbers are `calendar::range_of`'s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View { Day = 0, Week = 1, Month = 2, Agenda = 3, Tasks = 4 }

impl View {
    pub fn parse(s: &str) -> Option<View> {
        match s.to_ascii_lowercase().as_str() { "day" => Some(View::Day), "week" => Some(View::Week), "month" => Some(View::Month), "agenda" => Some(View::Agenda), "tasks" => Some(View::Tasks), _ => None }
    }
    pub fn name(self) -> &'static str { ["day", "week", "month", "agenda", "tasks"][self as usize] }
}

/// Where a calendar is listed in the sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group { Mine, Subscribed, Shared }

/// One calendar of the sidebar.
#[derive(Clone, Debug, PartialEq)]
pub struct CalInfo {
    pub id: String,
    pub name: String,
    pub color: Rgb,
    pub shown: bool,
    pub writable: bool,
    pub group: Group,
    /// Holds tasks (the Tasks view's lists).
    pub tasks: bool,
}

/// The selected event's details (the Day view's right panel).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub id: String,
    pub title: String,
    pub when: String,
    pub repeat: String,
    pub location: String,
    pub calendar: String,
    pub color: Rgb,
    /// (name, status label, tone: 1 accepted, 2 waiting, 0 other)
    pub guests: Vec<(String, String, i32)>,
    pub guests_line: String,
    pub notes: String,
    pub editable: bool,
    /// The user's answer when they are a guest of the event ("needs-action", "accepted",
    /// "tentative", "declined"); None when they are not one, or organize it.
    pub rsvp: Option<String>,
    /// The note they sent with their answer.
    pub rsvp_note: String,
}

/// The three answers to an invitation, as the details panel and the context menu offer them
/// (the mail banner's words): (label, participationStatus).
pub const ANSWERS: [(&str, &str); 3] = [("Accept", "accepted"), ("Maybe", "tentative"), ("Decline", "declined")];

/// The colours an event can be given of its own (the calendar palette's), by name.
pub const EVENT_COLORS: [(&str, &str); 8] = [("Blue", "#3b82f6"), ("Green", "#22c55e"), ("Orange", "#f97316"), ("Purple", "#a855f7"),
    ("Pink", "#ec4899"), ("Teal", "#14b8a6"), ("Yellow", "#eab308"), ("Red", "#ef4444")];

/// What an event editor or a drag hands the window to write.
#[derive(Clone, Debug)]
pub struct SaveReq {
    pub out: ced::Out,
    /// Which occurrences of a series: 0 this one, 1 this and following, 2 all (ignored for a
    /// plain event).
    pub scope: i32,
}

/// What a press, a drag or a key asks of the window.
#[derive(Clone, Debug)]
pub enum Act {
    None,
    Redraw,
    /// A key the page does not use.
    Unused,
    /// A line for the status.
    Say(String),
    /// The anchor or the view changed: expand the occurrences again.
    Range,
    /// Read the server again.
    Refresh,
    /// A calendar was shown or hidden (the page already flipped it): keep it, expand again.
    Shown(String, bool),
    /// Open the editor for a new event at these times.
    New(NaiveDateTime, NaiveDateTime, bool),
    /// Open the editor for an occurrence (its id).
    Edit(String),
    /// An occurrence was picked (its id; empty: nothing): the details follow it.
    Select(String),
    Save(Box<SaveReq>),
    /// Delete an occurrence (id); the scope is for a series.
    Delete(String, i32),
    /// Move an occurrence (id) to a new start (the end follows), in a scope.
    Move(String, NaiveDateTime, bool, i32),
    TaskDone(String, bool),
    /// Write these changes to a task (its id).
    TaskPatch(String, serde_json::Map<String, serde_json::Value>),
    /// Several, in order.
    Seq(Vec<Act>),
    NewTask(String),
    /// A task's calendar list id was picked (Tasks view's New task).
    NewTaskButton,
    /// Answer an invitation: the occurrence, the participationStatus, and the note to the
    /// organizer (`Some("")` takes an old one away, `None` leaves it as it is).
    Rsvp(String, String, Option<String>),
    /// Open the editor on a copy of an occurrence.
    Duplicate(String),
    /// Move an event to another calendar (the occurrence, the calendar id).
    SetCalendar(String, String),
    /// Give an event a colour of its own (`None`: its calendar's again).
    SetColor(String, Option<String>),
}

/// What a row of the right-click menu does.
#[derive(Clone, Debug, PartialEq)]
pub enum CtxAct {
    Open(String),
    Edit(String),
    Duplicate(String),
    Delete(String),
    Rsvp(String, &'static str),
    /// The calendars the event can move to (a second menu in the same place).
    MoveMenu(String),
    MoveTo(String, String),
    ColorMenu(String),
    Color(String, Option<String>),
    /// A new event at this time; all day.
    New(NaiveDateTime, bool),
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    New, Today, Prev, Next, Seg(usize), More, MiniPrev, MiniNext, MiniDay(NaiveDate),
    Cal(usize), Sec(u8), TaskList(usize),
    Event(String), Slot(NaiveDateTime), Cell(NaiveDate), More1(NaiveDate), DayHead(NaiveDate),
    Row(String), TaskBox(String), TaskRow(String), TaskAdd, TaskClose,
    DetailsEdit, DetailsMore, Rsvp(usize), RsvpNote,
    ScopeOpt(i32), ScopeCancel, ConfirmYes, ConfirmNo,
    Menu(usize),
}

/// A question the page asks before it acts on a series or deletes.
#[derive(Clone, Debug)]
enum Ask {
    /// This one, this and following, or all: for a move or a delete of an occurrence of a series.
    Scope(ScopeFor),
    /// Delete a plain event: sure?
    Delete(String),
    /// The editor's save of a series: which occurrences.
    SaveScope,
}

#[derive(Clone, Debug)]
enum ScopeFor { Delete(String), Move(String, NaiveDateTime, bool) }

/// A drag of an event: from its pick-up to where it is let go.
#[derive(Clone, Debug)]
struct Drag {
    id: String,
    start: NaiveDateTime,
    dur: Duration,
    all_day: bool,
    /// How far under the event's top the pointer took it (px), and its start day offset.
    grab_dy: f32,
    from: (f32, f32),
    moved: bool,
    to: Option<NaiveDateTime>,
}

#[derive(Clone, Debug)]
struct MenuState { anchor: Rect, items: Vec<(String, MenuAct)> }

#[derive(Clone, Copy, Debug, PartialEq)]
enum MenuAct { Refresh, GoToday }

pub struct Page {
    pub view: View,
    pub anchor: NaiveDate,
    pub today: NaiveDate,
    pub now: NaiveDateTime,
    /// 0 Sunday, 1 Monday, 6 Saturday (the setting's numbers).
    pub first_dow: u32,
    pub h12: bool,
    pub week_numbers: bool,
    /// Timed events in the month grid show their time.
    pub month_time: bool,
    pub cals: Vec<CalInfo>,
    pub occs: Vec<Occ>,
    pub agenda: Vec<AgendaRow>,
    pub tasks: Vec<TaskItem>,
    pub task_counts: Vec<i32>,
    /// Shown instead of the content: loading, a failed load, nothing to show.
    pub note: Option<String>,
    /// The calendars are on their way (no note): the page keeps its frame, and shows its
    /// skeleton once `skel` (the pulse's phase) says it is due.
    pub loading: bool,
    pub skel: Option<f32>,
    /// A running write ("Saving...").
    pub busy: Option<String>,
    pub sel: Option<String>,
    pub details: Option<Details>,
    pub editor: Option<Editor>,
    /// The sidebar's mini month: its first day (follows the anchor).
    pub mini: NaiveDate,
    scroll: f32,
    scroll_set: bool,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    hits: Vec<(Hit, Rect)>,
    /// Day columns / cells as last drawn, for dropping an event on one.
    cols: Vec<(NaiveDate, Rect)>,
    grid_body: Rect,
    content: Rect,
    ask: Option<Ask>,
    confirm_focus: super::confirm::Choice,
    drag: Option<Drag>,
    menu: Option<MenuState>,
    sections_open: [bool; 4],
    pub task_field: FramedField,
    pub task_focus: bool,
    /// The title row's search: only the events (and tasks) that match are shown.
    pub query: String,
    /// The task whose panel is open in the Tasks view.
    pub task_sel: Option<String>,
    /// The panel of that task (its fields).
    pub task_panel: Option<TaskPanel>,
    /// The task list the Tasks view is narrowed to (a calendar id).
    pub task_list: Option<String>,
    /// The task lists of the sidebar: id, name, colour, open tasks.
    pub task_lists: Vec<(String, String, Rgb, i32)>,
    win: Rect,
    /// The mockups' fixed "now": no clock line moves.
    pub frozen: bool,
    /// How dates and times are written (General > Date format region, the time format).
    pub fmt: DateFmt,
    /// The user's answer to each invitation they are a guest of (event id: participationStatus).
    pub rsvp_of: HashMap<String, String>,
    /// Events with a colour of their own (event id: colour).
    pub ev_colors: HashMap<String, Rgb>,
    /// The right-click menu over an event or an empty slot.
    ctx: Option<Menu<CtxAct>>,
    /// The event that menu is open for: outlined while the menu is up; the selection and the
    /// details stay as they are.
    ctx_for: Option<String>,
    /// The note sent with an answer (the details panel), and whether it has the keyboard.
    pub rsvp_note: FramedField,
    pub rsvp_focus: bool,
    /// The pointer's editing of the task field and the note (`ui::textin`).
    task_in: FieldInput,
    rsvp_in: FieldInput,
    /// The event the note field was filled for.
    rsvp_for: String,
}

/// The view switcher's segments, in `View` order.
const SEGMENTS: [&str; 5] = ["Day", "Week", "Month", "Agenda", "Tasks"];
const VIEWS: [View; 5] = [View::Day, View::Week, View::Month, View::Agenda, View::Tasks];

fn week_start(d: NaiveDate, first_dow: u32) -> NaiveDate {
    let dow = d.weekday().num_days_from_sunday();
    d - Duration::days(((dow + 7 - first_dow) % 7) as i64)
}

fn rgb_of(c: crate::ui_types::Color) -> Rgb { [c.red(), c.green(), c.blue()] }

/// A calendar's colour as the page draws it.
pub fn color_of(cals: &[serde_json::Value], id: &str) -> Rgb { rgb_of(crate::calendar::color_for(cals, id)) }

fn on_color(c: Rgb) -> Rgb {
    let l = 0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32;
    if l > 160.0 { [20, 20, 20] } else { [255, 255, 255] }
}

fn fmt_hour(h: i32, h12: bool) -> String {
    if h12 { let (n, s) = (if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 || h == 24 { "AM" } else { "PM" }); format!("{n} {s}") } else { format!("{:02}:00", h % 24) }
}

fn upper(s: &str) -> String { s.to_uppercase() }

/// What the details say the user answered.
fn rsvp_said(st: &str) -> &'static str {
    match st { "accepted" => "You are going", "tentative" => "You might go", "declined" => "You are not going", "delegated" => "You delegated it", _ => "Are you going?" }
}

/// Where an event of the time grid sits across its day column (x, width): the whole width when it
/// overlaps nothing, else its columns of its overlap group, a 2 px gap between neighbours.
fn lane_rect(x: f32, w: f32, l: crate::calendar::Lane) -> (f32, f32) {
    let inner = w - 4.0;
    if l.cols <= 1 { return (x + 2.0, inner - 2.0); }
    let cw = inner / l.cols as f32;
    (x + 2.0 + l.col as f32 * cw, cw * l.span as f32 - 2.0)
}

impl Page {
    pub fn new(today: NaiveDate, now: NaiveDateTime) -> Page {
        let mut task_field = FramedField::new().with_icon(icons::PLUS).with_placeholder("Add a task, e.g. \u{201c}Call the venue tomorrow 10:00\u{201d}");
        task_field.set_escape_clears(true);
        Page {
            view: View::Week, anchor: today, today, now, first_dow: 1, h12: false, week_numbers: false, month_time: false,
            cals: vec![], occs: vec![], agenda: vec![], tasks: vec![], task_counts: vec![], note: None, loading: false, skel: None, busy: None, sel: None, details: None, editor: None,
            mini: today.with_day(1).unwrap_or(today), scroll: FIRST_HOUR as f32 * HOUR, scroll_set: false, hover: None, pressed: None, hits: vec![], cols: vec![],
            grid_body: Rect::default(), content: Rect::default(), ask: None, confirm_focus: Default::default(), drag: None, menu: None, sections_open: [true, true, true, true],
            task_field, task_focus: false, query: String::new(), task_sel: None, task_panel: None, task_list: None, task_lists: vec![], win: Rect::default(), frozen: false,
            fmt: DateFmt::default(), rsvp_of: HashMap::new(), ev_colors: HashMap::new(), ctx: None, ctx_for: None,
            rsvp_note: { let mut f = FramedField::new().with_placeholder("Add a note for the organiser (optional)"); f.set_escape_clears(true); f }, rsvp_focus: false, rsvp_for: String::new(), task_in: textin::input("mdmail.field.cal-task"), rsvp_in: textin::input("mdmail.field.cal-rsvp"),
        }
    }

    // ---------------- ranges and navigation ----------------

    /// The dates [from, to) the occurrences must cover for the view on screen.
    pub fn range(&self) -> (NaiveDate, NaiveDate) {
        let a = self.anchor;
        match self.view {
            View::Day => (a, a + Duration::days(1)),
            View::Week => { let s = week_start(a, self.first_dow); (s, s + Duration::days(7)) }
            View::Agenda => (a, a + Duration::days(crate::calendar::AGENDA_DAYS)),
            View::Month | View::Tasks => { let s = week_start(a.with_day(1).unwrap_or(a), self.first_dow); (s, s + Duration::days(42)) }
        }
    }

    /// The title of the head, as the date region writes it: "23–29 November 2026", "November
    /// 2026", "Thursday 26 November 2026".
    pub fn title(&self) -> String {
        let (from, to) = self.range();
        match self.view {
            View::Day => self.fmt.long_day_year(self.anchor),
            View::Week => self.fmt.day_range(from, to - Duration::days(1)),
            View::Month => self.fmt.month_year(self.anchor),
            View::Agenda => "Agenda: from today".to_string().replace("today", if self.anchor == self.today { "today" } else { "here" }),
            View::Tasks => self.tasks_title(),
        }
    }

    pub fn goto(&mut self, d: NaiveDate) {
        self.anchor = d;
        self.mini = d.with_day(1).unwrap_or(d);
        self.scroll_reset();
    }

    pub fn set_view(&mut self, v: View) {
        if self.view == v { return; }
        self.view = v;
        self.sel = None;
        self.details = None;
        self.drag = None;
        self.ask = None;
        self.ctx = None;
        self.rsvp_focus = false;
        self.scroll_reset();
    }

    /// How far the grid or list is scrolled (a scroll cancels a running blend).
    pub fn scroll_key(&self) -> f32 { self.scroll }

    fn scroll_reset(&mut self) {
        self.scroll = match self.view { View::Day | View::Week => FIRST_HOUR as f32 * HOUR, _ => 0.0 };
        self.scroll_set = false;
    }

    fn step(&mut self, dir: i64) {
        let a = self.anchor;
        let next = match self.view {
            View::Day => a + Duration::days(dir),
            View::Week => a + Duration::days(7 * dir),
            View::Agenda => a + Duration::days(crate::calendar::AGENDA_DAYS * dir),
            View::Month | View::Tasks => {
                let first = a.with_day(1).unwrap_or(a);
                if dir < 0 { (first - Duration::days(1)).with_day(1).unwrap_or(first) } else { (first + Duration::days(32)).with_day(1).unwrap_or(first) }
            }
        };
        self.goto(next);
    }

    /// Today, Previous, Next as keys and buttons do them.
    pub fn nav(&mut self, how: &str) -> Act {
        match how {
            "today" => self.goto(self.today),
            "prev" => self.step(-1),
            "next" => self.step(1),
            _ => return Act::None,
        }
        self.sel = None;
        Act::Range
    }

    fn mini_step(&mut self, dir: i32) {
        let m = self.mini;
        self.mini = if dir < 0 { (m - Duration::days(1)).with_day(1).unwrap_or(m) } else { (m + Duration::days(32)).with_day(1).unwrap_or(m) };
    }

    /// The occurrences the views draw: calendars shown, in start order.
    fn visible(&self) -> Vec<&Occ> {
        let q = self.query.trim().to_lowercase();
        self.occs.iter().filter(|o| self.cals.iter().find(|c| c.id == o.calendar).is_none_or(|c| c.shown))
            .filter(|o| q.is_empty() || o.title.to_lowercase().contains(&q) || o.location.to_lowercase().contains(&q)).collect()
    }

    /// The occurrences the views show (owned, for the agenda and the automation channel).
    /// The Tasks view's title: the list it is narrowed to, or "My tasks".
    fn tasks_title(&self) -> String {
        self.task_list.as_ref().and_then(|id| self.task_lists.iter().find(|l| &l.0 == id)).map_or_else(|| "My tasks".to_string(), |l| l.1.clone())
    }

    /// Opens (or closes, `None`) a task's panel; what the panel held that was not written yet goes first.
    pub fn select_task(&mut self, id: Option<String>) -> Act {
        let out = match self.task_panel.as_mut() { Some(tp) if id.as_deref() != Some(tp.id.as_str()) => { let a = tp.flush(); self.panel_act(a) } _ => Act::None };
        if self.task_sel != id { self.task_panel = None; }
        self.task_sel = id;
        self.sync_panel();
        match out { Act::None => Act::Redraw, a => a }
    }

    /// The panel of the selected task: made when there is none, and brought up to date with what
    /// the server holds while nothing in it is being edited.
    fn sync_panel(&mut self) {
        let Some(id) = self.task_sel.clone() else { self.task_panel = None; return };
        let Some(item) = self.tasks.iter().find(|t| t.id == id).cloned() else { self.task_panel = None; self.task_sel = None; return };
        let flagged = self.cals.iter().any(|c| c.tasks);
        // only the task's own account takes it: a calendar id means nothing in another one
        let acc = crate::calendar::split_ns(&item.form.list).0;
        let lists: Vec<(String, String, Rgb)> = self.cals.iter().filter(|c| c.id == item.form.list || (c.writable && c.id != crate::calendar::BIRTHDAY_CAL && (!flagged || c.tasks) && crate::calendar::split_ns(&c.id).0 == acc))
            .map(|c| (c.id.clone(), c.name.clone(), c.color)).collect();
        let locked = !self.cals.iter().find(|c| c.id == item.form.list).is_none_or(|c| c.writable);
        let stale = self.task_panel.as_ref().is_some_and(|tp| tp.id == id && !tp.captures() && tp.is_clean() && tp.written() != &item.form);
        if self.task_panel.as_ref().is_none_or(|tp| tp.id != id) || stale {
            let scroll = self.task_panel.as_ref().map(|tp| tp.scroll_pos());
            let mut tp = TaskPanel::new(&item, lists, self.today, self.first_dow);
            if let Some(s) = scroll { tp.set_scroll(s); }
            tp.set_locked(locked);
            self.task_panel = Some(tp);
        }
    }

    /// What the task panel asked for.
    fn panel_act(&mut self, a: TAct) -> Act {
        match a {
            TAct::None => Act::None,
            TAct::Redraw => Act::Redraw,
            TAct::Close => { self.task_panel = None; self.task_sel = None; Act::Redraw }
            TAct::Delete(id) => {
                if !self.task_writable(&id) { return Act::Say("This calendar is read-only.".into()); }
                self.confirm_focus = super::confirm::Choice::Cancel;
                self.ask = Some(Ask::Delete(id));
                Act::Redraw
            }
            TAct::Patch(id, m) => Act::TaskPatch(id, m),
        }
    }

    /// The panel set through the automation channel, then written (`None`: no panel is open).
    pub fn panel_do(&mut self, f: impl FnOnce(&mut TaskPanel)) -> Option<Act> {
        let tp = self.task_panel.as_mut()?;
        f(tp);
        let a = tp.flush();
        Some(match self.panel_act(a) { Act::None => Act::Redraw, a => a })
    }

    /// What the open panel holds.
    pub fn panel_summary(&self) -> Option<serde_json::Value> { self.task_panel.as_ref().map(|t| t.summary()) }

    /// The panel's changes are written and the panel closes.
    pub fn close_task_panel(&mut self) -> Act { self.select_task(None) }

    pub fn visible_occs(&self) -> Vec<Occ> { self.visible().into_iter().cloned().collect() }

    /// Typed text goes to the page (the editor's fields or the task field).
    pub fn wants_text(&self) -> bool { self.editor.is_some() || (self.task_focus && self.view == View::Tasks) || (self.view == View::Tasks && self.task_panel.as_ref().is_some_and(|p| p.wants_text())) || (self.rsvp_focus && self.details.is_some()) }

    /// The editor's Save, as a press on its button would ask it.
    pub fn press_save(&mut self) -> Act {
        if let Some(ed) = self.editor.as_mut() { ed.request_save(); }
        self.editor_act(Act::Redraw)
    }

    /// An answer (0 this, 1 this and following, 2 all) to the scope question.
    pub fn answer(&mut self, n: i32) -> Act { self.answer_scope(n) }

    pub fn cancel_ask(&mut self) { self.ask = None; if let Some(ed) = self.editor.as_mut() { ed.take_pending(); } }

    pub fn ask_move_pub(&mut self, id: String, to: NaiveDateTime, all_day: bool) -> Act { self.ask_move(id, to, all_day) }

    pub fn color_for(&self, cal: &str) -> Rgb {
        self.cals.iter().find(|c| c.id == cal).map(|c| c.color).unwrap_or([0x3b, 0x82, 0xf6])
    }

    fn occ(&self, id: &str) -> Option<&Occ> { self.occs.iter().find(|o| o.id == id) }

    /// Whether the list of task `id` takes changes.
    fn task_writable(&self, id: &str) -> bool { self.tasks.iter().find(|t| t.id == id).is_none_or(|t| self.writable(&t.form.list)) }

    pub fn writable(&self, cal: &str) -> bool { self.cals.iter().find(|c| c.id == cal).is_none_or(|c| c.writable) }

    /// Whether a dialog (the editor or a question) has the keyboard and the pointer.
    pub fn modal(&self) -> bool { self.editor.is_some() || self.ask.is_some() }

    /// Something of the page's own is open over it and has the keyboard: the editor (and its
    /// pickers and suggestions), a question, the head's More menu, the task panel's dropdown or
    /// date picker, the right-click menu, or a drag in progress. The window's page-tools stop then leaves the keys alone.
    pub fn popup_open(&self) -> bool {
        self.modal() || self.menu.is_some() || self.ctx.is_some() || self.drag.is_some()
            || self.task_panel.as_ref().is_some_and(|t| t.overlay_open())
    }

    /// The right-click menu is open.
    pub fn ctx_open(&self) -> bool { self.ctx.is_some() }

    /// Hides or shows a calendar (the sidebar's tick).
    pub fn toggle_cal(&mut self, i: usize) -> Act {
        let Some(c) = self.cals.get_mut(i) else { return Act::None };
        c.shown = !c.shown;
        Act::Shown(c.id.clone(), c.shown)
    }

    // ---------------- pointer ----------------

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| h.clone())
    }

    /// The tooltip of the icon-only button at `x, y` (`ui::tips`): a key naming it, its text and
    /// its place. None over everything else, and while a dialog or the menu is up.
    pub fn tip_at(&self, x: f32, y: f32) -> Option<(String, String, Rect)> {
        let (h, r) = self.hits.iter().rev().find(|(_, r)| r.contains(x, y))?;
        self.tip_for(h, *r)
    }

    /// Every icon-only button on screen with its tip, in reading order: the keyboard's stops of
    /// the page's buttons (the window's page-tools stop walks them with the arrows).
    pub fn tip_targets(&self) -> Vec<(String, String, Rect)> {
        let mut v: Vec<(String, String, Rect)> = self.hits.iter().filter_map(|(h, r)| self.tip_for(h, *r)).collect();
        v.sort_by(|a, b| ((a.2.cy() / 24.0).round(), a.2.x).partial_cmp(&((b.2.cy() / 24.0).round(), b.2.x)).unwrap_or(std::cmp::Ordering::Equal));
        v.dedup_by(|a, b| a.0 == b.0);
        v
    }

    fn tip_for(&self, h: &Hit, r: Rect) -> Option<(String, String, Rect)> {
        use crate::ui::tips::{self as tip, Cmd};
        if self.editor.is_some() || self.ask.is_some() || self.menu.is_some() || self.ctx.is_some() { return None; }
        let text = match h {
            Hit::Prev => tip::keyed(match self.view { View::Day => "Previous day", View::Month => "Previous month", _ => "Previous week" }, Cmd::CalPrev),
            Hit::Next => tip::keyed(match self.view { View::Day => "Next day", View::Month => "Next month", _ => "Next week" }, Cmd::CalNext),
            Hit::Today => tip::keyed("Go to today", Cmd::CalToday),
            // the view segments name their key (d / w / m / a / l)
            Hit::Seg(i) => tip::keyed(["Day view", "Week view", "Month view", "Agenda", "Tasks"][(*i).min(4)], Cmd::CalView(*i)),
            Hit::More => "More actions".into(),
            Hit::MiniPrev => "Previous month".into(),
            Hit::MiniNext => "Next month".into(),
            Hit::DetailsEdit => "Edit the event".into(),
            Hit::DetailsMore => "Delete the event".into(),
            Hit::TaskClose => "Close".into(),
            _ => return None,
        };
        Some((format!("{h:?}"), text, r))
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        if self.ask.is_none() { if let Some(ed) = self.editor.as_mut() { return ed.pointer_move(x, y); } }
        if let Some(m) = self.ctx.as_mut() { return m.route_pointer(x, y).changed; }
        if self.ask.is_none() && self.view == View::Tasks {
            if let Some(tp) = self.task_panel.as_mut() {
                let inside = tp.contains(x, y);
                let c = tp.pointer_move(x, y);
                if inside { let was = self.hover.take().is_some(); return c || was; }
            }
        }
        if let Some(d) = self.drag.as_mut() {
            if !d.moved && ((x - d.from.0).abs() > DRAG_PX || (y - d.from.1).abs() > DRAG_PX) { d.moved = true; }
            if d.moved {
                let target = Self::drop_at(&self.view, &self.cols, self.grid_body, self.scroll, d, x, y);
                d.to = target;
                return true;
            }
            return false;
        }
        let h = self.hit(x, y);
        let changed = h != self.hover;
        self.hover = h;
        changed
    }

    /// Where an event dragged to the pointer lands: its new start, snapped.
    fn drop_at(view: &View, cols: &[(NaiveDate, Rect)], body: Rect, scroll: f32, d: &Drag, x: f32, y: f32) -> Option<NaiveDateTime> {
        let col = cols.iter().find(|(_, r)| x >= r.x && x < r.right())?;
        match view {
            View::Month => Some(col.0.and_time(d.start.time())),
            _ if d.all_day => Some(col.0.and_hms_opt(0, 0, 0)?),
            // a timed event dropped on the all-day strip keeps its time
            _ if y < body.y => Some(col.0.and_time(d.start.time())),
            _ => {
                let mins = (((y - d.grab_dy - body.y + scroll) / HOUR * 60.0).round() as i64).clamp(0, 24 * 60 - SNAP_MIN);
                let mins = (mins / SNAP_MIN) * SNAP_MIN;
                Some(col.0.and_hms_opt(0, 0, 0)? + Duration::minutes(mins))
            }
        }
    }

    pub fn press(&mut self, x: f32, y: f32, clicks: u8) -> Act {
        if self.ask.is_none() { if let Some(ed) = self.editor.as_mut() { let a = ed.press(x, y, clicks); return self.editor_act(a); } }
        // a press outside the right-click menu only closes it; one on it waits for the release
        if let Some(m) = self.ctx.as_ref() {
            if m.contains(x, y) { return Act::None; }
            self.ctx = None;
            return Act::Redraw;
        }
        if self.menu.is_some() {
            let h = self.hit(x, y);
            if !matches!(h, Some(Hit::Menu(_))) { self.menu = None; return Act::Redraw; }
        }
        // the task panel takes the presses on it; a press elsewhere leaves it, and what it held goes first
        let mut before = Act::None;
        if self.ask.is_none() && self.view == View::Tasks {
            if let Some(tp) = self.task_panel.as_mut() {
                if tp.contains(x, y) {
                    self.task_focus = false;
                    self.pressed = None;
                    let a = tp.press(x, y);
                    return self.panel_act(a);
                }
                let a = tp.blur();
                before = self.panel_act(a);
            }
        }
        let after = self.press_page(x, y, clicks);
        match before { Act::None | Act::Redraw => after, b => Act::Seq(vec![b, after]) }
    }

    fn press_page(&mut self, x: f32, y: f32, clicks: u8) -> Act {
        let h = self.hit(x, y);
        self.pressed = h.clone();
        self.task_focus = matches!(h, Some(Hit::TaskAdd));
        self.rsvp_focus = matches!(h, Some(Hit::RsvpNote));
        match h {
            Some(Hit::Event(id)) => {
                let moved_ok = self.occ(&id).is_some_and(|o| o.kind == 0 && self.writable(&o.calendar));
                self.sel = Some(id.clone());
                if clicks >= 2 { self.pressed = None; return Act::Edit(id); }
                if let Some(o) = self.occ(&id).cloned().filter(|_| moved_ok) {
                    let top = self.event_top(&o).unwrap_or(y);
                    self.drag = Some(Drag { id: id.clone(), start: o.start, dur: o.end - o.start, all_day: o.all_day, grab_dy: (y - top).max(0.0), from: (x, y), moved: false, to: None });
                }
                Act::Select(id)
            }
            Some(Hit::Row(id)) => {
                self.sel = Some(id.clone());
                if clicks >= 2 { self.pressed = None; return Act::Edit(id); }
                Act::Select(id)
            }
            Some(Hit::TaskRow(id)) => { let next = if self.task_sel.as_deref() == Some(id.as_str()) { None } else { Some(id) }; self.select_task(next) }
            Some(Hit::TaskBox(_)) | Some(Hit::TaskAdd) | Some(Hit::RsvpNote) => Act::Redraw,
            Some(Hit::Slot(t)) if clicks >= 2 => { self.pressed = None; self.new_at(t) }
            Some(Hit::Cell(d)) if clicks >= 2 => { self.pressed = None; let t = d.and_hms_opt(9, 0, 0).unwrap(); self.new_at(t) }
            Some(Hit::Slot(_)) | Some(Hit::Cell(_)) => { self.sel = None; Act::Select(String::new()) }
            Some(_) => Act::Redraw,
            None => Act::None,
        }
    }

    /// A new event at `t`, on the hour; a day cell starts at 09:00.
    fn new_at(&self, t: NaiveDateTime) -> Act {
        let all_day = matches!(self.view, View::Month) && false;
        Act::New(t, t + Duration::hours(1), all_day)
    }

    /// The top of an occurrence's block as last drawn (to take a drag at the right place).
    fn event_top(&self, o: &Occ) -> Option<f32> {
        self.hits.iter().find(|(h, _)| matches!(h, Hit::Event(id) if *id == o.id)).map(|(_, r)| r.y)
    }

    pub fn release(&mut self, x: f32, y: f32) -> Act {
        if self.ask.is_none() { if let Some(ed) = self.editor.as_mut() { let a = ed.release(x, y); return self.editor_act(a); } }
        if let Some(m) = self.ctx.as_mut() {
            if !m.contains(x, y) { return Act::None; }
            m.pointer(x, y);
            return match m.activate() { Some((a, _)) => { self.ctx = None; self.ctx_chose(a) } None => Act::None };
        }
        if self.ask.is_none() && self.view == View::Tasks {
            if let Some(tp) = self.task_panel.as_mut().filter(|tp| tp.pressing() || tp.contains(x, y)) { let a = tp.release(x, y); return self.panel_act(a); }
        }
        if let Some(d) = self.drag.take() {
            self.pressed = None;
            if d.moved {
                let Some(to) = d.to.filter(|t| *t != d.start) else { return Act::Redraw };
                return self.ask_move(d.id, to, d.all_day);
            }
        }
        let Some(p) = self.pressed.take() else { return Act::None };
        if self.hit(x, y).as_ref() != Some(&p) { return Act::Redraw; }
        match p {
            Hit::New if self.view == View::Tasks => Act::NewTaskButton,
            Hit::New => {
                let t = if self.anchor == self.today { (self.now + Duration::hours(1)).date().and_hms_opt((self.now.hour() + 1).min(23), 0, 0).unwrap_or(self.now) } else { self.anchor.and_hms_opt(9, 0, 0).unwrap() };
                Act::New(t, t + Duration::hours(1), false)
            }
            Hit::Today => self.nav("today"),
            Hit::Prev => self.nav("prev"),
            Hit::Next => self.nav("next"),
            Hit::Seg(i) => { self.set_view(VIEWS[i.min(VIEWS.len() - 1)]); Act::Range }
            Hit::TaskClose => self.close_task_panel(),
            Hit::More => {
                let anchor = self.hits.iter().find(|(h, _)| *h == Hit::More).map(|(_, r)| *r).unwrap_or_default();
                self.menu = Some(MenuState { anchor, items: vec![("Refresh".into(), MenuAct::Refresh), ("Go to today".into(), MenuAct::GoToday)] });
                Act::Redraw
            }
            Hit::Menu(i) => {
                let Some(m) = self.menu.take() else { return Act::None };
                match m.items.get(i).map(|x| x.1) {
                    Some(MenuAct::Refresh) => Act::Refresh,
                    Some(MenuAct::GoToday) => self.nav("today"),
                    None => Act::Redraw,
                }
            }
            Hit::Rsvp(i) => self.rsvp_answer(i),
            Hit::MiniPrev => { self.mini_step(-1); Act::Redraw }
            Hit::MiniNext => { self.mini_step(1); Act::Redraw }
            Hit::MiniDay(d) => { self.goto(d); if self.view == View::Month { self.view = View::Day; } Act::Range }
            Hit::Cal(i) => self.toggle_cal(i),
            Hit::TaskList(i) => {
                let id = self.task_lists.get(i).map(|l| l.0.clone());
                self.task_list = if self.task_list == id { None } else { id };
                Act::Range
            }
            Hit::Sec(k) => { if let Some(o) = self.sections_open.get_mut(k as usize) { *o = !*o; } Act::Redraw }
            Hit::DayHead(d) => { self.goto(d); self.set_view(View::Day); Act::Range }
            Hit::More1(d) => { self.goto(d); self.set_view(View::Day); Act::Range }
            Hit::TaskBox(id) => {
                if !self.task_writable(&id) { return Act::Say("This calendar is read-only.".into()); }
                let done = self.tasks.iter().find(|t| t.id == id).is_some_and(|t| t.done);
                Act::TaskDone(id, !done)
            }
            Hit::DetailsEdit => match self.details.as_ref().map(|d| d.id.clone()) { Some(id) => Act::Edit(id), None => Act::None },
            Hit::DetailsMore => match self.sel.clone() { Some(id) => self.ask_delete(id), None => Act::None },
            Hit::ScopeOpt(n) => self.answer_scope(n),
            Hit::ScopeCancel | Hit::ConfirmNo => { self.ask = None; if let Some(ed) = self.editor.as_mut() { ed.take_pending(); } Act::Redraw }
            Hit::ConfirmYes => match self.ask.take() { Some(Ask::Delete(id)) => Act::Delete(id, 2), _ => Act::Redraw },
            _ => Act::Redraw,
        }
    }

    /// Delete the occurrence: a plain event asks "sure?", a series asks which ones.
    pub fn ask_delete(&mut self, id: String) -> Act {
        let Some(o) = self.occ(&id).cloned() else { return Act::None };
        if o.kind != 0 { return Act::Say("Delete it from its own view.".into()); }
        if !self.writable(&o.calendar) { return Act::Say("This calendar is read-only.".into()); }
        self.confirm_focus = super::confirm::Choice::Cancel;
        self.ask = Some(if o.rid.is_some() { Ask::Scope(ScopeFor::Delete(id)) } else { Ask::Delete(id) });
        Act::Redraw
    }

    fn ask_move(&mut self, id: String, to: NaiveDateTime, all_day: bool) -> Act {
        let series = self.occ(&id).is_some_and(|o| o.rid.is_some());
        if series { self.ask = Some(Ask::Scope(ScopeFor::Move(id, to, all_day))); Act::Redraw } else { Act::Move(id, to, all_day, 2) }
    }

    fn answer_scope(&mut self, n: i32) -> Act {
        match self.ask.take() {
            Some(Ask::Scope(ScopeFor::Delete(id))) => Act::Delete(id, n),
            Some(Ask::Delete(id)) => Act::Delete(id, 2),
            Some(Ask::Scope(ScopeFor::Move(id, to, all_day))) => Act::Move(id, to, all_day, n),
            Some(Ask::SaveScope) => match self.editor.as_mut().and_then(|e| e.take_pending().map(|o| (e, o))) {
                Some((ed, out)) => { ed.busy = true; ed.error = None; Act::Save(Box::new(SaveReq { out, scope: n })) }
                None => Act::Redraw,
            },
            _ => Act::Redraw,
        }
    }

    /// What the editor asked for with its last press or key: close, delete, save (a series asks
    /// which occurrences first).
    fn editor_act(&mut self, a: Act) -> Act {
        let Some(ed) = self.editor.as_mut() else { return a };
        match ed.take_act() {
            EdAct::None | EdAct::Redraw => a,
            EdAct::Close => { self.editor = None; Act::Redraw }
            EdAct::Delete(id) => { self.editor = None; self.ask_delete(id) }
            EdAct::Save => match ed.save_out() {
                None => Act::Redraw,
                Some(out) if out.series => { ed.keep_pending(out); self.ask = Some(Ask::SaveScope); Act::Redraw }
                Some(out) => { ed.busy = true; ed.error = None; Act::Save(Box::new(SaveReq { out, scope: 2 })) }
            },
        }
    }

    /// The write the editor's save started has landed: the editor closes, or shows why not.
    pub fn editor_done(&mut self, res: Result<(), String>) {
        match res {
            Ok(()) => self.editor = None,
            Err(e) => if let Some(ed) = self.editor.as_mut() { ed.busy = false; ed.error = Some(e); },
        }
    }

    pub fn wheel(&mut self, dy: f32) -> bool {
        if self.editor.is_some() || self.ask.is_some() { return false; }
        if self.view == View::Tasks {
            if let Some(tp) = self.task_panel.as_mut().filter(|tp| tp.contains(tp.ptr.0, tp.ptr.1)) { return tp.wheel(dy); }
        }
        let max = match self.view {
            View::Day | View::Week => 24.0 * HOUR - self.grid_body.h.max(0.0),
            View::Agenda => (self.agenda.len() as f32 * 54.0 + 40.0 - self.content.h + HEAD_H).max(0.0),
            View::Tasks => (self.tasks.len() as f32 * 46.0 + 200.0 - self.content.h).max(0.0),
            View::Month => 0.0,
        };
        let s = (self.scroll + dy).clamp(0.0, max.max(0.0));
        let changed = s != self.scroll;
        self.scroll = s;
        self.scroll_set = true;
        changed
    }

    // ---------------- keys ----------------

    pub fn new_event(&self) -> Act {
        let start = self.anchor.and_hms_opt(9, 0, 0).unwrap();
        Act::New(start, start + Duration::hours(1), false)
    }

    pub fn key(&mut self, name: &KeyName, mods: Mods, typed: Option<&str>) -> Act {
        if self.ask.is_none() { if let Some(ed) = self.editor.as_mut() { let a = ed.key(name, mods, typed, self.today); return self.editor_act(a); } }
        if let Some(m) = self.ctx.as_mut() {
            return match name {
                KeyName::Escape | KeyName::Tab => { self.ctx = None; Act::Redraw }
                KeyName::Down => { m.step(true); Act::Redraw }
                KeyName::Up => { m.step(false); Act::Redraw }
                KeyName::Enter | KeyName::Space => match m.activate() { Some((a, _)) => { self.ctx = None; self.ctx_chose(a) } None => Act::Redraw },
                KeyName::Char(c) => match m.access_key(*c) { Some(a) => { self.ctx = None; self.ctx_chose(a) } None => Act::None },
                _ => Act::None,
            };
        }
        if let Some(a) = &self.ask {
            let scope = matches!(a, Ask::Scope(_) | Ask::SaveScope);
            if !scope {
                use super::confirm::{Choice, Key};
                return match self.confirm_focus.on_key(name, false) {
                    Some(Key::Move(choice)) => { self.confirm_focus = choice; Act::Redraw }
                    Some(Key::Answer(Choice::Cancel)) => { self.cancel_ask(); Act::Redraw }
                    Some(Key::Answer(Choice::Action)) => match self.ask.take() {
                        Some(Ask::Delete(id)) => Act::Delete(id, 2), _ => Act::Redraw,
                    },
                    None => Act::None,
                };
            }
            return match name {
                KeyName::Escape => { self.ask = None; if let Some(ed) = self.editor.as_mut() { ed.take_pending(); } Act::Redraw }
                KeyName::Char('1') => self.answer_scope(0),
                KeyName::Char('2') => self.answer_scope(1),
                KeyName::Char('3') => self.answer_scope(2),
                _ => Act::None,
            };
        }
        if self.menu.is_some() && *name == KeyName::Escape { self.menu = None; return Act::Redraw; }
        if self.view == View::Tasks {
            if let Some(tp) = self.task_panel.as_mut().filter(|tp| tp.captures()) { let a = tp.key(name, mods, typed); return self.panel_act(a); }
        }
        if self.task_focus && self.view == View::Tasks {
            match name {
                KeyName::Escape if self.task_field.is_empty() => { self.task_focus = false; return Act::Redraw; }
                KeyName::Enter => {
                    let t = self.task_field.text().trim().to_string();
                    if t.is_empty() { return Act::None; }
                    self.task_field.field_mut().set_text("");
                    return Act::NewTask(t);
                }
                _ => return match self.task_field.key(name, mods, typed, true, false) { field::Outcome::Unused => Act::Unused, _ => Act::Redraw },
            }
        }
        if self.rsvp_focus && self.details.as_ref().is_some_and(|d| d.rsvp.is_some()) {
            match name {
                KeyName::Escape if self.rsvp_note.is_empty() => { self.rsvp_focus = false; return Act::Redraw; }
                KeyName::Tab => { self.rsvp_focus = false; return Act::Redraw; }
                // Enter sends the note with the answer already given
                KeyName::Enter => {
                    let cur = self.details.as_ref().and_then(|d| d.rsvp.clone()).and_then(|s| ANSWERS.iter().position(|a| a.1 == s));
                    return match cur { Some(i) => self.rsvp_answer(i), None => Act::Say("Choose Accept, Maybe or Decline to send the note with it.".into()) };
                }
                _ => return match self.rsvp_note.key(name, mods, typed, true, false) { field::Outcome::Unused => Act::Unused, _ => Act::Redraw },
            }
        }
        if mods.ctrl || mods.alt { return Act::Unused; }
        match name {
            KeyName::Char(c) => match c.to_ascii_lowercase() {
                't' => self.nav("today"),
                'j' | 'n' => self.nav("next"),
                'k' | 'p' => self.nav("prev"),
                'd' => { self.set_view(View::Day); Act::Range }
                'w' => { self.set_view(View::Week); Act::Range }
                'm' => { self.set_view(View::Month); Act::Range }
                'a' => { self.set_view(View::Agenda); Act::Range }
                'l' => { self.set_view(View::Tasks); Act::Range }
                'c' => self.new_event(),
                _ => Act::Unused,
            },
            KeyName::Enter => match self.sel.clone() { Some(id) => Act::Edit(id), None => Act::Unused },
            KeyName::Delete => match self.sel.clone() { Some(id) => self.ask_delete(id), None => Act::Unused },
            KeyName::F(5) => Act::Refresh,
            KeyName::Left | KeyName::PageUp if self.view != View::Tasks => self.nav("prev"),
            KeyName::Right | KeyName::PageDown if self.view != View::Tasks => self.nav("next"),
            KeyName::Escape if self.sel.is_some() => { self.sel = None; self.details = None; self.rsvp_focus = false; Act::Select(String::new()) }
            _ => Act::Unused,
        }
    }

    // ---------------- drawing ----------------

    /// Draws the sidebar in `side` and the page in `r` (the content area). `win`: the whole
    /// window, for the dialogs.
    pub fn draw(&mut self, p: &mut Painter, cols: &super::metrics::Colours, side: Rect, r: Rect, win: Rect, m: &Metrics, focused: bool) {
        let pal = &cols.pal;
        self.hits.clear();
        self.cols.clear();
        self.win = win;
        self.draw_side(p, pal, side, m);
        p.fill(r, pal.page);
        self.content = r;
        self.draw_head(p, pal, r, m);
        let body = Rect::new(r.x, r.y + HEAD_H, r.w, (r.h - HEAD_H).max(0.0));
        if self.loading {
            let clip = p.clip(body);
            self.draw_loading(p, pal, body);
            p.restore(clip);
        } else if let Some(n) = self.note.clone() {
            p.text_center(Face::Ui, m.text, Rect::new(body.x, body.y, body.w, body.h.min(160.0)), &n, pal.muted);
        } else {
            let clip = p.clip(body);
            match self.view {
                View::Day | View::Week => self.draw_grid(p, cols, body, m, focused),
                View::Month => self.draw_month(p, pal, body, m),
                View::Agenda => self.draw_agenda(p, pal, body, m),
                View::Tasks => self.draw_tasks(p, pal, body, m, focused),
            }
            p.restore(clip);
        }
        if let Some(b) = &self.busy {
            let w = (p.measure(Face::Ui, m.text_small, b) + 28.0).min(r.w - 24.0);
            let br = Rect::new((r.cx() - w / 2.0).round(), r.bottom() - 46.0, w, 30.0);
            crate::ui::elevation::mid(p, br, 6.0, pal.dark);
            p.frame(br, 6.0, pal.popup, pal.line);
            p.text_center(Face::Ui, m.text_small, br, b, pal.text);
        }
        self.draw_menu(p, pal, m);
        if let Some(menu) = self.ctx.as_mut() { menu.draw_in(p, pal, win); }
        if let Some(ed) = self.editor.as_mut() { ed.draw(p, pal, win, m, focused, self.today); }
        self.draw_ask(p, pal, m);
    }

    fn icon_btn(&mut self, p: &mut Painter, pal: &Palette, r: Rect, icon: &str, hit: Hit, on: bool) {
        let hot = self.hover.as_ref() == Some(&hit);
        let look = button::Look { hovered: hot, pressed: self.pressed.as_ref() == Some(&hit), ..Default::default() };
        if on { p.rbox(r, 5.0, if hot { mix(pal.on, pal.text, 0.06) } else { pal.on }); }
        button::draw_with_icon(p, pal, r, Some(icon), "", button::Kind::Subtle, if on { button::Look::default() } else { look });
        self.hits.push((hit, r));
    }

    fn draw_head(&mut self, p: &mut Painter, pal: &Palette, r: Rect, m: &Metrics) {
        let head = Rect::new(r.x, r.y, r.w, HEAD_H);
        let cy = head.cy();
        // the right side, from the end (padding 12, gap 8): More, then the view switcher, which
        // stays in every view (Tasks is its fifth segment)
        let more = Rect::new(head.right() - 12.0 - 32.0, cy - 16.0, 32.0, 32.0);
        self.icon_btn(p, pal, more, icons::MORE, Hit::More, self.menu.is_some());
        let sw = segments::bar_width(p, &SEGMENTS);
        let seg = Rect::new(more.x - 8.0 - sw, cy - 14.0, sw, 28.0);
        let hov = match self.hover { Some(Hit::Seg(i)) => Some(i), _ => None };
        let rects = segments::draw_selector(p, pal, seg, &SEGMENTS, Some(self.view as usize), hov);
        for (i, rr) in rects.into_iter().enumerate() { self.hits.push((Hit::Seg(i), rr)); }
        let room = (seg.x - 16.0 - head.x).max(0.0);
        if self.view == View::Tasks {
            let tt = self.tasks_title();
            let tw = p.text(Face::Semibold, 20.0, head.x + 16.0, cy, &tt, pal.text, (room - 16.0).max(0.0));
            let open = self.tasks.iter().filter(|t| !t.done).count();
            p.text(Face::Ui, m.text_small, head.x + 16.0 + tw + 12.0, cy + 1.0, &format!("{open} open"), pal.muted, (room - tw - 28.0).max(0.0));
        } else {
            let mut x = head.x + 16.0;
            let tw = button::width(p, "Today", button::Kind::Secondary);
            let today = Rect::new(x, cy - 14.0, tw, 28.0);
            button::draw(p, pal, today, "Today", button::Kind::Secondary, button::Look { hovered: self.hover == Some(Hit::Today), pressed: self.pressed == Some(Hit::Today), ..Default::default() });
            self.hits.push((Hit::Today, today));
            x = today.right() + 8.0;
            let prev = Rect::new(x, cy - 14.0, 28.0, 28.0);
            self.icon_btn(p, pal, prev, icons::CHEV_LEFT, Hit::Prev, false);
            let next = Rect::new(prev.right() + 8.0, cy - 14.0, 28.0, 28.0);
            self.icon_btn(p, pal, next, icons::CHEV_RIGHT, Hit::Next, false);
            let title = self.title();
            let tx = next.right() + 16.0;
            p.text(Face::Semibold, 20.0, tx, cy, &title, pal.text, (seg.x - 16.0 - tx).max(0.0));
        }
    }

    fn draw_menu(&mut self, p: &mut Painter, pal: &Palette, m: &Metrics) {
        let Some(menu) = self.menu.clone() else { return };
        let w = menu.items.iter().map(|(l, _)| p.measure(Face::Ui, 13.5, l)).fold(120.0f32, f32::max) + 32.0;
        let h = menu.items.len() as f32 * 32.0 + 8.0;
        let x = (menu.anchor.right() - w).max(8.0);
        let r = Rect::new(x, menu.anchor.bottom() + 4.0, w, h);
        crate::ui::elevation::mid(p, r, 8.0, pal.dark);
        p.frame(r, 8.0, pal.popup, pal.popup_line);
        for (i, (label, _)) in menu.items.iter().enumerate() {
            let row = Rect::new(r.x + 4.0, r.y + 4.0 + i as f32 * 32.0, r.w - 8.0, 32.0);
            if self.hover == Some(Hit::Menu(i)) { p.rbox(row, 5.0, pal.hover); }
            p.text(Face::Ui, 13.5, row.x + 12.0, row.cy(), label, pal.text, row.w - 24.0);
            self.hits.push((Hit::Menu(i), row));
        }
        let _ = m;
    }

    /// The question over the page: which occurrences, or are you sure.
    fn draw_ask(&mut self, p: &mut Painter, pal: &Palette, m: &Metrics) {
        let Some(ask) = self.ask.clone() else { return };
        let (title, text, opts): (&str, &str, Vec<(&str, i32)>) = match &ask {
            Ask::Scope(ScopeFor::Delete(_)) => ("Delete a repeating event", "Which events do you want to delete?", vec![("This event", 0), ("This and following events", 1), ("All events", 2)]),
            Ask::Scope(ScopeFor::Move(..)) => ("Move a repeating event", "Which events do you want to move?", vec![("This event", 0), ("This and following events", 1), ("All events", 2)]),
            Ask::SaveScope => ("Change a repeating event", "Which events do you want to change?", vec![("This event", 0), ("This and following events", 1), ("All events", 2)]),
            Ask::Delete(id) if self.tasks.iter().any(|t| &t.id == id) => ("Delete this task?", "It is removed from its list.", vec![]),
            Ask::Delete(_) => ("Delete this event?", "If you organise it, guests are told.\nThe event is removed from the calendar.", vec![]),
        };
        let w = self.win;
        if opts.is_empty() {
            let title = if let Ask::Delete(id) = &ask {
                self.occ(id).map(|o| o.title.as_str()).or_else(|| self.tasks.iter().find(|t| &t.id == id).map(|t| t.title.as_str()))
                    .filter(|name| !name.trim().is_empty()).map(|name| format!("Delete “{name}”?")).unwrap_or_else(|| title.into())
            } else { title.into() };
            let hover = match self.hover { Some(Hit::ConfirmYes) => Some(true), Some(Hit::ConfirmNo) => Some(false), _ => None };
            let (cancel, del) = super::confirm::draw(p, pal, w, m.text, &title, text, "Delete", hover, self.pressed == Some(Hit::ConfirmYes), self.confirm_focus);
            self.hits.push((Hit::ConfirmYes, del));
            self.hits.push((Hit::ConfirmNo, cancel));
            return;
        }
        p.fill_a(w, [0, 0, 0], if pal.dark { 0.45 } else { 0.28 });
        let body_h = 100.0 + opts.len() as f32 * 36.0;
        let c0 = overlay::dialog_card(420.0, body_h + overlay::DIALOG_FOOTER, w.w, w.h);
        let card = Rect::new(c0.x + w.x, c0.y + w.y, c0.w, c0.h);
        let foot = crate::ui::elevation::dialog_card(p, pal, card);
        p.text(Face::Semibold, 17.0, card.x + overlay::DIALOG_PAD, card.y + 34.0, title, pal.text, card.w - 2.0 * overlay::DIALOG_PAD);
        p.text(Face::Ui, m.text, card.x + overlay::DIALOG_PAD, card.y + 66.0, text, pal.muted, card.w - 2.0 * overlay::DIALOG_PAD);
        let by = foot.y + (overlay::DIALOG_FOOTER - 32.0) / 2.0;
        let mut y = card.y + 90.0;
        for (label, n) in &opts {
            let r = Rect::new(card.x + overlay::DIALOG_PAD, y, card.w - 2.0 * overlay::DIALOG_PAD, 32.0);
            let hot = self.hover == Some(Hit::ScopeOpt(*n));
            p.frame(r, 5.0, if hot { pal.hover } else { mix(pal.popup, pal.text, 0.04) }, pal.popup_line);
            p.text(Face::Ui, m.text, r.x + 14.0, r.cy(), label, pal.text, r.w - 28.0);
            p.text_right(Face::Ui, m.text_small, r.right() - 12.0, r.cy(), &format!("{}", n + 1), pal.faint);
            self.hits.push((Hit::ScopeOpt(*n), r));
            y += 36.0;
        }
        let cw = overlay::dialog_button_w(p, "Cancel");
        let cancel = Rect::new(foot.right() - overlay::DIALOG_PAD - cw, by, cw, 32.0);
        overlay::draw_dialog_button(p, pal, cancel, "Cancel", false, self.hover == Some(Hit::ScopeCancel), false);
        self.hits.push((Hit::ScopeCancel, cancel));
    }

    // ---------------- sidebar ----------------

    fn draw_side(&mut self, p: &mut Painter, pal: &Palette, side: Rect, m: &Metrics) {
        let s = layout::side_parts(side, m, false, false);
        let label = if self.view == View::Tasks { "New task" } else { "New event" };
        let bw = button::width_with_icon(p, label, button::Kind::Primary) + 10.0;
        let nb = Rect::new(s.compose.x, s.compose.y, bw.max(s.compose.w.min(bw)), s.compose.h);
        button::draw_with_icon(p, pal, nb, Some(icons::PLUS), label, button::Kind::Primary, button::Look { hovered: self.hover == Some(Hit::New), pressed: self.pressed == Some(Hit::New), ..Default::default() });
        self.hits.push((Hit::New, nb));
        let area = s.tree;
        let clip = p.clip(Rect::new(side.x, nb.bottom(), side.w, side.bottom() - nb.bottom()));
        // the month head: its name bold, two small arrows
        let hy = nb.bottom() + 10.0;
        let head = Rect::new(area.x, hy, area.w, 28.0);
        p.text(Face::Semibold, m.text, head.x + 12.0, head.cy(), &self.fmt.month_year(self.mini), pal.text, head.w - 80.0);
        let nx = Rect::new(head.right() - 28.0, head.y, 28.0, 28.0);
        let pv = Rect::new(nx.x - 28.0, head.y, 28.0, 28.0);
        self.icon_btn(p, pal, pv, icons::CHEV_LEFT, Hit::MiniPrev, false);
        self.icon_btn(p, pal, nx, icons::CHEV_RIGHT, Hit::MiniNext, false);
        // the mini month: weekday letters, six weeks
        let grid = Rect::new(area.x + 8.0, head.bottom() + 4.0, (area.w - 16.0).max(0.0), 0.0);
        let cw = grid.w / 7.0;
        let letters = ["S", "M", "T", "W", "T", "F", "S"];
        for c in 0..7 {
            let l = letters[((self.first_dow as usize) + c) % 7];
            p.text_center(Face::Ui, m.text_label, Rect::new(grid.x + c as f32 * cw, grid.y, cw, 22.0), l, pal.faint);
        }
        let first = week_start(self.mini, self.first_dow);
        let (rf, rt) = self.range();
        for i in 0..42 {
            let d = first + Duration::days(i);
            let (col, row) = ((i % 7) as f32, (i / 7) as f32);
            let cell = Rect::new(grid.x + col * cw + 2.0, grid.y + 24.0 + row * 30.0, (cw - 4.0).max(0.0), 28.0);
            let out = d.month() != self.mini.month();
            let today = d == self.today;
            let in_range = self.view != View::Month && self.view != View::Tasks && d >= rf && d < rt || (self.view == View::Month && d == self.anchor);
            let hot = self.hover == Some(Hit::MiniDay(d));
            if today { p.rbox(cell, 14.0, pal.accent); } else if in_range { p.rbox(cell, 14.0, pal.on); } else if hot { p.rbox(cell, 14.0, pal.hover); }
            let ink = if today { pal.on_accent } else if out { pal.faint } else { pal.text };
            p.text_center(if today { Face::Semibold } else { Face::Ui }, m.text_small, cell, &d.day().to_string(), ink);
            self.hits.push((Hit::MiniDay(d), cell));
        }
        let mut y = grid.y + 24.0 + 6.0 * 30.0 + 6.0;
        // the calendar lists
        let groups: [(Group, &str); 3] = [(Group::Mine, "My calendars"), (Group::Shared, "Shared with me"), (Group::Subscribed, "Subscribed")];
        let tasks_view = self.view == View::Tasks;
        if tasks_view && !self.task_lists.is_empty() {
            // the lists the tasks live in, with what is open in each
            let hr = Rect::new(area.x, y, area.w, 32.0);
            let open = self.sections_open[3];
            if self.hover == Some(Hit::Sec(3)) { p.rbox(hr, 6.0, pal.hover); }
            p.icon(if open { icons::DOWN } else { icons::CHEV_RIGHT }, 12.0, hr.x + 16.0, hr.cy(), pal.muted);
            p.text(Face::Ui, m.text, hr.x + 32.0, hr.cy(), "Task lists", pal.text, hr.w - 48.0);
            self.hits.push((Hit::Sec(3), hr));
            y = hr.bottom();
            if open {
                for i in 0..self.task_lists.len() {
                    let row = Rect::new(area.x, y, area.w, m.row_h);
                    y += m.row_pitch;
                    if row.bottom() > side.bottom() { break; }
                    let (id, name, _color, n) = self.task_lists[i].clone();
                    let on = self.task_list.as_deref() == Some(id.as_str());
                    let hot = self.hover == Some(Hit::TaskList(i));
                    pane::draw_row_fill(p, pal, row, hot, hot && self.pressed == Some(Hit::TaskList(i)), on);
                    p.icon(icons::CHECK_CIRCLE, 16.0, row.x + 20.0, row.cy(), if on { pal.accent } else { pal.muted });
                    let cw = if n > 0 { p.measure(Face::Ui, m.text_small, &n.to_string()) + 8.0 } else { 0.0 };
                    p.text(Face::Ui, m.text, row.x + 36.0, row.cy() - 1.0, &name, pal.text, row.w - 36.0 - cw - 16.0);
                    if n > 0 { p.text_right(Face::Ui, m.text_small, row.right() - 12.0, row.cy(), &n.to_string(), pal.muted); }
                    self.hits.push((Hit::TaskList(i), row));
                }
                y += 6.0;
            }
        }
        for (gi, (g, title)) in groups.iter().enumerate() {
            let members: Vec<usize> = (0..self.cals.len()).filter(|&i| self.cals[i].group == *g).collect();
            if members.is_empty() { continue; }
            let hr = Rect::new(area.x, y, area.w, 32.0);
            let open = self.sections_open[gi];
            if self.hover == Some(Hit::Sec(gi as u8)) { p.rbox(hr, 6.0, pal.hover); }
            p.icon(if open { icons::DOWN } else { icons::CHEV_RIGHT }, 12.0, hr.x + 16.0, hr.cy(), pal.muted);
            p.text(Face::Ui, m.text, hr.x + 32.0, hr.cy(), title, pal.text, hr.w - 48.0);
            self.hits.push((Hit::Sec(gi as u8), hr));
            y = hr.bottom();
            if !open { continue; }
            for i in members {
                let row = Rect::new(area.x, y, area.w, m.row_h);
                y += m.row_pitch;
                if row.bottom() > side.bottom() { break; }
                let c = self.cals[i].clone();
                let hot = self.hover == Some(Hit::Cal(i));
                pane::draw_row_fill(p, pal, row, hot, hot && self.pressed == Some(Hit::Cal(i)), false);
                let tick = Rect::new(row.x + 12.0, row.cy() - 8.0, 16.0, 16.0);
                if c.shown { p.rbox(tick, 4.0, c.color); p.icon(icons::CHECK, 12.0, tick.cx(), tick.cy(), on_color(c.color)); } else { p.frame(tick, 4.0, pal.field, c.color); }
                p.text(Face::Ui, m.text, tick.right() + 8.0, row.cy() - 1.0, &c.name, pal.text, row.right() - tick.right() - 16.0);
                self.hits.push((Hit::Cal(i), row));
            }
            y += 6.0;
        }
        p.restore(clip);
    }

    // ---------------- the time grid (Day and Week) ----------------

    fn draw_grid(&mut self, p: &mut Painter, cols: &super::metrics::Colours, body: Rect, m: &Metrics, keyed: bool) {
        let pal = &cols.pal;
        let (from, to) = self.range();
        let days: Vec<NaiveDate> = (0..(to - from).num_days()).map(|i| from + Duration::days(i)).collect();
        let n = days.len().max(1);
        let det_w = if self.view == View::Day && self.details.is_some() && body.w > 820.0 { DETAILS_W } else { 0.0 };
        let main = Rect::new(body.x, body.y, body.w - det_w, body.h);
        let colw = ((main.w - GUTTER) / n as f32).floor().max(40.0);
        let x0 = main.x + GUTTER;
        let vis: Vec<Occ> = self.visible().into_iter().cloned().collect();
        // day heads
        let head = Rect::new(main.x, main.y, main.w, DAYS_H);
        p.fill(Rect::new(head.x, head.bottom() - 1.0, head.w, 1.0), pal.line);
        for (i, d) in days.iter().enumerate() {
            let cell = Rect::new(x0 + i as f32 * colw, head.y, colw, DAYS_H);
            p.fill(Rect::new(cell.x, cell.y, 1.0, cell.h), pal.line);
            let today = *d == self.today;
            let wd = upper(&d.format("%a").to_string());
            p.text(Face::Semibold, m.text_label, cell.x + 8.0, cell.y + 14.0, &wd, if today { pal.accent } else { pal.muted }, cell.w - 12.0);
            let dd = Rect::new(cell.x + 4.0, cell.y + 22.0, 34.0, 34.0);
            if today { p.rbox(dd, 17.0, pal.accent); }
            p.text_center(if today { Face::Semibold } else { Face::Ui }, 22.0, dd, &d.day().to_string(), if today { pal.on_accent } else { pal.text });
            self.hits.push((Hit::DayHead(*d), Rect::new(cell.x, cell.y, cell.w, cell.h)));
        }
        // the all-day row: chips stacked per day
        let ad_rows = days.iter().map(|d| vis.iter().filter(|o| (o.all_day || o.end - o.start >= Duration::days(1)) && o.start.date() <= *d && crate::calendar::covers_last(o) >= *d).count()).max().unwrap_or(0);
        let ad_h = (ad_rows as f32 * (CHIP_H + 2.0) + 6.0).max(ALLDAY_MIN);
        let ad = Rect::new(main.x, head.bottom(), main.w, ad_h);
        p.fill(Rect::new(ad.x, ad.bottom() - 1.0, ad.w, 1.0), pal.line);
        p.text_right(Face::Ui, 10.5, ad.x + GUTTER - 8.0, ad.bottom() - 10.0, "all day", pal.muted);
        for (i, d) in days.iter().enumerate() {
            let cell = Rect::new(x0 + i as f32 * colw, ad.y, colw, ad.h);
            p.fill(Rect::new(cell.x, cell.y, 1.0, cell.h), pal.line);
            self.cols.push((*d, cell));
            let mut y = cell.y + 3.0;
            for o in vis.iter().filter(|o| (o.all_day || o.end - o.start >= Duration::days(1)) && o.start.date() <= *d && crate::calendar::covers_last(o) >= *d) {
                let r = Rect::new(cell.x + 4.0, y, cell.w - 8.0, CHIP_H);
                self.draw_chip(p, pal, r, o, m);
                y += CHIP_H + 2.0;
            }
        }
        // the hours
        let grid = Rect::new(main.x, ad.bottom(), main.w, (main.bottom() - ad.bottom()).max(0.0));
        self.grid_body = grid;
        let max = (24.0 * HOUR - grid.h).max(0.0);
        self.scroll = self.scroll.clamp(0.0, max);
        let clip = p.clip(grid);
        for h in 0..24 {
            let y = grid.y + h as f32 * HOUR - self.scroll;
            if y + HOUR < grid.y || y > grid.bottom() { continue; }
            p.fill(Rect::new(x0, y, main.w - GUTTER, 1.0), pal.line);
            if h > 0 && y > grid.y + 4.0 { p.text_right(Face::Ui, m.text_label, x0 - 8.0, y, &fmt_hour(h, self.h12), pal.faint); }
        }
        let working = [1u32, 2, 3, 4, 5];
        for (i, d) in days.iter().enumerate() {
            let col = Rect::new(x0 + i as f32 * colw, grid.y, colw, grid.h);
            p.fill(Rect::new(col.x, col.y, 1.0, col.h), pal.line);
            let dow = d.weekday().num_days_from_sunday();
            if !working.contains(&dow) && n > 1 { p.fill_a(col, pal.text, 0.025); }
            self.cols.push((*d, Rect::new(col.x, grid.y, col.w, grid.h)));
            // empty slots take a double click (a new event on that hour)
            let slot_hits = (0..24).map(|h| (Hit::Slot(d.and_hms_opt(h, 0, 0).unwrap()), Rect::new(col.x, grid.y + h as f32 * HOUR - self.scroll, col.w, HOUR))).collect::<Vec<_>>();
            for (h, r) in slot_hits { if r.bottom() > grid.y && r.y < grid.bottom() { self.hits.push((h, r)); } }
            // timed events: side by side only inside a group of events that overlap
            let day: Vec<&Occ> = vis.iter().filter(|o| !o.all_day && o.end - o.start < Duration::days(1) && o.start.date() == *d).collect();
            let lanes = crate::calendar::overlap_layout(&day);
            for (k, o) in day.iter().enumerate() {
                let mins = (o.start.hour() * 60 + o.start.minute()) as f32;
                let dur = ((o.end - o.start).num_minutes() as f32).max(15.0);
                let top = grid.y + mins / 60.0 * HOUR - self.scroll;
                let h = (dur / 60.0 * HOUR - 2.0).max(18.0);
                let (lx, lw) = lane_rect(col.x, col.w, lanes[k]);
                let r = Rect::new(lx, top, lw, h);
                if r.bottom() < grid.y || r.y > grid.bottom() { continue; }
                self.draw_block(p, pal, r, o, m);
            }
            if *d == self.today {
                let y = grid.y + (self.now.hour() * 60 + self.now.minute()) as f32 / 60.0 * HOUR - self.scroll;
                p.fill(Rect::new(col.x, y - 1.0, col.w, 2.0), pal.danger);
                p.rbox(Rect::new(col.x - 5.0, y - 5.0, 10.0, 10.0), 5.0, pal.danger);
            }
        }
        // a drag's landing
        if let Some(d) = self.drag.as_ref().filter(|d| d.moved) {
            if let Some(to) = d.to {
                if let Some((_, col)) = self.cols.iter().find(|(day, _)| *day == to.date()) {
                    let mins = (to.hour() * 60 + to.minute()) as f32;
                    let r = if d.all_day { Rect::new(col.x + 4.0, ad.y + 3.0, col.w - 8.0, CHIP_H) } else { Rect::new(col.x + 2.0, grid.y + mins / 60.0 * HOUR - self.scroll, col.w - 6.0, (d.dur.num_minutes() as f32 / 60.0 * HOUR - 2.0).max(18.0)) };
                    p.frame(r, 4.0, mix(pal.page, pal.accent, 0.25), pal.accent);
                }
            }
        }
        p.restore(clip);
        if det_w > 0.0 { self.draw_details(p, cols, Rect::new(body.right() - det_w, body.y, det_w, body.h), m, keyed); }
    }

    fn event_ink(&self, pal: &Palette, c: Rgb) -> (Rgb, Rgb) {
        let _ = pal;
        (mix(pal.page, c, 0.16), c)
    }

    /// An event of the time grid: tinted, a bar on its left, its title and time.
    /// Whether event `id` is a right-click menu's target just now.
    fn ctx_target(&self, id: &str) -> bool { self.ctx.is_some() && self.ctx_for.as_deref() == Some(id) }

    fn draw_block(&mut self, p: &mut Painter, pal: &Palette, r: Rect, o: &Occ, m: &Metrics) {
        let c = self.color_of_occ(o);
        let sel = self.sel.as_deref() == Some(o.id.as_str()) || self.ctx_target(&o.id);
        let dragging = self.drag.as_ref().is_some_and(|d| d.moved && d.id == o.id);
        let (bg, bar) = self.event_ink(pal, c);
        if sel { crate::ui::elevation::mid(p, r, 4.0, pal.dark); }
        p.rbox(r, 4.0, if dragging { mix(pal.page, c, 0.06) } else { bg });
        p.rbox(Rect::new(r.x, r.y, 3.0, r.h), 1.5, bar);
        if sel { p.frame(r, 4.0, bg, c); p.rbox(Rect::new(r.x, r.y, 3.0, r.h), 1.5, bar); }
        let clip = p.clip(r);
        let tx = r.x + 8.0;
        let mut ty = r.y + 11.0;
        let w = r.w - 12.0;
        p.text(Face::Semibold, m.text_small, tx, ty, &o.title, pal.text, w);
        if r.h >= 34.0 {
            ty += 15.0;
            let range = self.fmt.time_range(o.start, o.end);
            let sub = if o.location.is_empty() { range } else { format!("{range} \u{b7} {}", o.location) };
            p.text(Face::Ui, 11.5, tx, ty, &sub, pal.muted, w);
        }
        p.restore(clip);
        self.hits.push((Hit::Event(o.id.clone()), r));
    }

    fn color_of_occ(&self, o: &Occ) -> Rgb {
        if o.kind == 2 { return rgb_of(crate::calendar::color_for(&[], crate::calendar::BIRTHDAY_CAL)); }
        if let Some(c) = self.ev_colors.get(&o.base) { return *c; }
        self.color_for(&o.calendar)
    }

    /// A chip of the month grid or the all-day row: the calendar's colour at the tint the timed
    /// blocks use, the text in the page's ink (readable in light and dark). An all-day event
    /// carries the blocks' bar on its left, a timed one a dot (and its time).
    fn draw_chip(&mut self, p: &mut Painter, pal: &Palette, r: Rect, o: &Occ, m: &Metrics) {
        let c = self.color_of_occ(o);
        let sel = self.sel.as_deref() == Some(o.id.as_str()) || self.ctx_target(&o.id);
        let (bg, bar) = self.event_ink(pal, c);
        p.rbox(r, 4.0, bg);
        if sel { p.frame(r, 4.0, bg, c); }
        let mut x = r.x + 6.0;
        if o.all_day {
            p.rbox(Rect::new(r.x, r.y, 3.0, r.h), 1.5, bar);
            x = r.x + 9.0;
            if o.kind == 2 {
                p.icon(icons::USER, 12.0, x + 6.0, r.cy(), c);
                x += 18.0;
            }
        } else {
            p.rbox(Rect::new(x, r.cy() - 3.5, 7.0, 7.0), 1.5, c);
            x += 12.0;
            if self.month_time {
                let t = self.fmt.time(o.start);
                x += p.text(Face::Ui, 11.5, x, r.cy(), &t, pal.muted, r.right() - x) + 5.0;
            }
        }
        p.text(Face::Ui, 11.5, x, r.cy(), &o.title, pal.text, (r.right() - x - 4.0).max(0.0));
        self.hits.push((Hit::Event(o.id.clone()), r));
        let _ = m;
    }

    // ---------------- month ----------------

    /// The page's frame while the calendars load, in the real layout's places: the day heads and
    /// hour lines, the month's cells, the agenda's rows or the task list; the shapes (events,
    /// day numbers) come in once `skel` is due.
    fn draw_loading(&mut self, p: &mut Painter, pal: &Palette, body: Rect) {
        use super::skeleton::{bar, fill};
        let c = self.skel.map(|ph| fill(pal, ph));
        let shape = |p: &mut Painter, r: Rect| if let Some(c) = c { p.rbox(r, 4.0, c); };
        let lbar = |p: &mut Painter, x: f32, cy: f32, w: f32, h: f32| if let Some(c) = c { bar(p, c, x, cy, w, h); };
        match self.view {
            View::Day | View::Week => {
                let (from, to) = self.range();
                let n = ((to - from).num_days().max(1)) as usize;
                let colw = ((body.w - GUTTER) / n as f32).floor().max(40.0);
                let x0 = body.x + GUTTER;
                p.fill(Rect::new(body.x, body.y + DAYS_H - 1.0, body.w, 1.0), pal.line);
                let grid = Rect::new(body.x, body.y + DAYS_H + ALLDAY_MIN, body.w, (body.h - DAYS_H - ALLDAY_MIN).max(0.0));
                p.fill(Rect::new(body.x, grid.y - 1.0, body.w, 1.0), pal.line);
                for i in 0..n {
                    let col = Rect::new(x0 + i as f32 * colw, body.y, colw, body.h);
                    p.fill(Rect::new(col.x, col.y, 1.0, col.h), pal.line);
                    lbar(p, col.x + 8.0, body.y + 14.0, 28.0, 9.0);
                    if let Some(c) = c { p.rbox(Rect::new(col.x + 4.0, body.y + 22.0, 34.0, 34.0), 17.0, c); }
                    let k = (i * 5 + 1) % 3;
                    for j in 0..=k {
                        let y = grid.y + 20.0 + (((i * 3 + j * 5) % 7) as f32) * 54.0 + j as f32 * 70.0;
                        if y + 80.0 < grid.bottom() { shape(p, Rect::new(col.x + 4.0, y, colw - 8.0, 44.0 + ((i + j) % 3) as f32 * 16.0)); }
                    }
                }
                let mut y = grid.y;
                while y < grid.bottom() { p.fill(Rect::new(x0, y, body.w - GUTTER, 1.0), pal.line); y += HOUR; }
            }
            View::Month => {
                p.fill(Rect::new(body.x, body.y, body.w, 1.0), pal.line);
                let colw = (body.w / 7.0).floor();
                let cell_h = ((body.h - MONTH_HEAD) / 6.0).floor().max(40.0);
                for col in 0..7 {
                    let x = body.x + col as f32 * colw;
                    p.fill(Rect::new(x, body.y + 1.0, 1.0, MONTH_HEAD), pal.line);
                    lbar(p, x + 8.0, body.y + 1.0 + MONTH_HEAD / 2.0, 26.0, 8.0);
                    for row in 0..6 {
                        let cell = Rect::new(x, body.y + 1.0 + MONTH_HEAD + row as f32 * cell_h, colw, cell_h);
                        p.fill(Rect::new(cell.x, cell.y, 1.0, cell.h), pal.line);
                        p.fill(Rect::new(cell.x, cell.bottom() - 1.0, cell.w, 1.0), pal.line);
                        lbar(p, cell.x + 10.0, cell.y + 15.0, 12.0, 8.0);
                        if (col + row * 3) % 3 == 0 { shape(p, Rect::new(cell.x + 4.0, cell.y + 28.0, cell.w - 8.0, CHIP_H)); }
                        if (col * 2 + row) % 5 == 0 { shape(p, Rect::new(cell.x + 4.0, cell.y + 50.0, (cell.w - 8.0) * 0.7, CHIP_H)); }
                    }
                }
            }
            View::Agenda => {
                let w = body.w.min(860.0);
                let mut y = body.y;
                let mut i = 0;
                while y < body.bottom() {
                    lbar(p, body.x + 20.0, y + 18.0, 120.0, 10.0);
                    y += 36.0;
                    for _ in 0..(1 + i % 2) {
                        let row = Rect::new(body.x + 8.0, y, w - 16.0, 52.0);
                        lbar(p, row.x + 12.0, row.y + 16.0, 70.0, 9.0);
                        if let Some(c) = c { p.rbox(Rect::new(row.x + 12.0 + 92.0 + 14.0, row.y + 12.0, 10.0, 10.0), 5.0, c); }
                        lbar(p, row.x + 150.0, row.y + 16.0, (row.w - 190.0) * [0.6, 0.45, 0.75][i % 3], 11.0);
                        lbar(p, row.x + 150.0, row.y + 36.0, (row.w - 190.0) * 0.3, 9.0);
                        y += 54.0;
                    }
                    i += 1;
                }
            }
            View::Tasks => {
                let fr = Rect::new(body.x + 16.0, body.y, (body.w - 32.0).max(0.0), 36.0);
                p.frame(fr, 6.0, pal.page, pal.line);
                let mut y = body.y + 36.0 + 8.0;
                let mut i = 0;
                while y < body.bottom() {
                    lbar(p, body.x + 20.0, y + 16.0, 60.0, 9.0);
                    y += 32.0;
                    for _ in 0..3 {
                        let row = Rect::new(body.x + 8.0, y, body.w - 16.0, 44.0);
                        if let Some(c) = c { p.rbox(Rect::new(row.x + 12.0, row.cy() - 8.0, 16.0, 16.0), 8.0, c); }
                        lbar(p, row.x + 40.0, row.cy(), (row.w - 120.0) * [0.55, 0.4, 0.7][i % 3], 11.0);
                        y += 46.0;
                        i += 1;
                    }
                }
            }
        }
    }

    fn draw_month(&mut self, p: &mut Painter, pal: &Palette, body: Rect, m: &Metrics) {
        let (from, _) = self.range();
        let vis: Vec<Occ> = self.visible().into_iter().cloned().collect();
        p.fill(Rect::new(body.x, body.y, body.w, 1.0), pal.line);
        let colw = (body.w / 7.0).floor();
        let rows = 6.0;
        let cell_h = ((body.h - MONTH_HEAD) / rows).floor().max(40.0);
        for c in 0..7 {
            let d = from + Duration::days(c);
            let r = Rect::new(body.x + c as f32 * colw, body.y + 1.0, colw, MONTH_HEAD);
            p.fill(Rect::new(r.x, r.y, 1.0, r.h), pal.line);
            p.text(Face::Semibold, m.text_label, r.x + 8.0, r.cy(), &upper(&d.format("%a").to_string()), pal.muted, r.w - 12.0);
        }
        let by_day = crate::calendar::bucket_by_day(&vis.iter().map(|o| (*o).clone()).collect::<Vec<_>>(), from, from + Duration::days(42));
        for i in 0..42 {
            let d = from + Duration::days(i);
            let (col, row) = (i % 7, i / 7);
            let cell = Rect::new(body.x + col as f32 * colw, body.y + 1.0 + MONTH_HEAD + row as f32 * cell_h, colw, cell_h);
            let out = d.month() != self.anchor.month();
            if out { p.fill_a(cell, pal.text, 0.025); }
            p.fill(Rect::new(cell.x, cell.y, 1.0, cell.h), pal.line);
            p.fill(Rect::new(cell.x, cell.bottom() - 1.0, cell.w, 1.0), pal.line);
            self.cols.push((d, cell));
            self.hits.push((Hit::Cell(d), cell));
            let label = if d.day() == 1 { self.fmt.day_month(d) } else { d.day().to_string() };
            let lw = (p.measure(Face::Ui, m.text_small, &label) + 8.0).max(22.0);
            let dr = Rect::new(cell.x + 4.0, cell.y + 4.0, lw, 22.0);
            let today = d == self.today;
            if today { p.rbox(dr, 11.0, pal.accent); }
            p.text_center(if today { Face::Semibold } else { Face::Ui }, m.text_small, dr, &label, if today { pal.on_accent } else if out { pal.faint } else { pal.text });
            let day: Vec<&Occ> = by_day.get(&d).map(|v| v.iter().collect()).unwrap_or_default();
            let avail = cell.h - 8.0 - 24.0;
            let fit_all = day.len() as f32 * (CHIP_H + 2.0) <= avail + 2.0;
            let k = if fit_all { day.len() } else { (((avail - 12.0) / (CHIP_H + 2.0)).floor().max(0.0)) as usize };
            let mut y = cell.y + 4.0 + 24.0;
            for o in day.iter().take(k) {
                let r = Rect::new(cell.x + 4.0, y, cell.w - 8.0, CHIP_H);
                self.draw_chip(p, pal, r, o, m);
                y += CHIP_H + 2.0;
            }
            if day.len() > k {
                let r = Rect::new(cell.x + 4.0, y, cell.w - 8.0, 16.0);
                let more = format!("{} more", day.len() - k);
                if self.hover == Some(Hit::More1(d)) { p.rbox(r, 4.0, pal.hover); }
                p.text(Face::Ui, 11.5, r.x + 6.0, r.cy(), &more, pal.muted, r.w - 8.0);
                self.hits.push((Hit::More1(d), r));
            }
        }
    }

    // ---------------- agenda ----------------

    fn draw_agenda(&mut self, p: &mut Painter, pal: &Palette, body: Rect, m: &Metrics) {
        let w = body.w.min(860.0);
        let area = Rect::new(body.x, body.y, w, body.h);
        let total: f32 = self.agenda.iter().map(|r| (if r.header.is_empty() { 0.0 } else { 36.0 }) + if r.empty { 0.0 } else { 54.0 }).sum();
        self.scroll = self.scroll.clamp(0.0, (total + 8.0 - area.h).max(0.0));
        if self.agenda.is_empty() { p.text_center(Face::Ui, m.text, Rect::new(area.x, area.y, area.w, 120.0), "Nothing planned in the next 30 days.", pal.muted); return; }
        let mut y = area.y - self.scroll;
        for r in self.agenda.clone() {
            if !r.header.is_empty() {
                let h = Rect::new(area.x, y, area.w, 36.0);
                if h.bottom() > area.y && h.y < area.bottom() {
                    p.text(Face::Semibold, m.text, h.x + 20.0, h.cy(), &r.header, if r.today { pal.accent } else { pal.muted }, h.w - 40.0);
                }
                y += 36.0;
            }
            if r.empty { continue; }
            let row = Rect::new(area.x + 8.0, y, area.w - 16.0, 52.0);
            y += 54.0;
            if row.bottom() < area.y || row.y > area.bottom() { continue; }
            let sel = self.sel.as_deref() == Some(r.id.as_str());
            let hot = self.hover == Some(Hit::Row(r.id.clone()));
            if sel { p.rbox(row, 5.0, pal.on); } else if hot { p.rbox(row, 5.0, pal.hover); }
            if self.ctx_target(&r.id) { p.outline(row.inset(0.5), 5.0, mix(pal.page, pal.accent, 0.6)); }
            p.text(Face::Ui, m.text_small, row.x + 12.0, row.y + 16.0, &r.time, pal.muted, 92.0);
            let c = self.occ(&r.id).and_then(|o| self.ev_colors.get(&o.base)).copied().unwrap_or([r.color.red(), r.color.green(), r.color.blue()]);
            p.rbox(Rect::new(row.x + 12.0 + 92.0 + 14.0, row.y + 12.0, 10.0, 10.0), 5.0, c);
            let tx = row.x + 12.0 + 92.0 + 14.0 + 10.0 + 14.0;
            p.text(Face::Semibold, m.text, tx, row.y + 17.0, &r.title, pal.text, row.right() - tx - 12.0);
            let sub = if r.location.is_empty() { self.cal_name_of(&r.id) } else { r.location.clone() };
            p.text(Face::Ui, m.text_small, tx, row.y + 35.0, &sub, pal.muted, row.right() - tx - 12.0);
            self.hits.push((Hit::Row(r.id.clone()), row));
        }
    }

    fn cal_name_of(&self, id: &str) -> String {
        self.occ(id).and_then(|o| self.cals.iter().find(|c| c.id == o.calendar)).map(|c| c.name.clone()).unwrap_or_default()
    }

    // ---------------- tasks ----------------

    fn draw_tasks(&mut self, p: &mut Painter, pal: &Palette, body: Rect, m: &Metrics, focused: bool) {
        self.sync_panel();
        let panel = self.task_sel.as_ref().and_then(|id| self.tasks.iter().find(|t| &t.id == id)).cloned();
        let w = body.w - if panel.is_some() { TASKS_DETAILS_W } else { 0.0 };
        let fr = Rect::new(body.x + 16.0, body.y, (w - 32.0).max(0.0), 36.0);
        field::draw(p, pal, fr, &mut self.task_field, field::Look { focused: self.task_focus, ..Default::default() }, crate::ui::caret::on(self.task_focus && focused, fr));
        self.hits.push((Hit::TaskAdd, fr));
        let list = Rect::new(body.x, fr.bottom() + 8.0, w, (body.bottom() - fr.bottom() - 8.0).max(0.0));
        let tone_of = |t: &TaskItem| if t.done { 3 } else if t.due_tone == 2 { 0 } else if t.due_tone == 1 { 1 } else { 2 };
        let titles = ["Overdue", "Today", "Later", "Done"];
        let mut y = list.y - self.scroll;
        let clip = p.clip(list);
        let mut any = false;
        for (s, title) in titles.iter().enumerate() {
            let items: Vec<TaskItem> = self.tasks.iter().filter(|t| tone_of(t) == s).cloned().collect();
            if items.is_empty() { continue; }
            any = true;
            let h = Rect::new(list.x + 16.0, y, list.w - 32.0, 32.0);
            p.text(Face::Semibold, m.text_small, h.x + 4.0, h.cy(), title, if s == 0 { pal.danger } else { pal.muted }, h.w);
            y += 32.0;
            for t in items {
                let row = Rect::new(list.x + 8.0, y, list.w - 16.0, 44.0);
                y += 46.0;
                if row.bottom() < list.y || row.y > list.bottom() { continue; }
                let hot = self.hover == Some(Hit::TaskRow(t.id.clone()));
                if hot { p.rbox(row, 5.0, pal.hover); }
                let rad = Rect::new(row.x + 12.0, row.cy() - 8.0, 16.0, 16.0);
                let edge = if t.done { pal.accent } else { mix(pal.line, pal.text, 0.35) };
                if t.done { p.rbox(rad, 8.0, pal.accent); p.icon(icons::CHECK, 11.0, rad.cx(), rad.cy(), pal.on_accent); } else { p.frame(rad, 8.0, pal.field, edge); }
                self.hits.push((Hit::TaskBox(t.id.clone()), Rect::new(row.x, row.y, 44.0, row.h)));
                let tx = rad.right() + 12.0;
                let mut right = row.right() - 12.0;
                if !t.due.is_empty() {
                    let cw = p.measure(Face::Ui, m.text_small, &t.due) + 24.0;
                    let cr = Rect::new(right - cw, row.cy() - 11.0, cw, 22.0);
                    let tone = match t.due_tone { 2 => pal.danger, 1 => pal.warn, _ => pal.muted };
                    p.frame(cr, 11.0, mix(pal.page, tone, 0.12), mix(pal.page, tone, 0.35));
                    p.text_center(Face::Ui, m.text_small, cr, &t.due, if t.due_tone == 0 { pal.muted } else { tone });
                    right = cr.x - 8.0;
                }
                let ink = if t.done { pal.faint } else { pal.text };
                let ty = if t.notes.is_empty() { row.cy() } else { row.cy() - 8.0 };
                let tw = p.text(Face::Ui, m.text, tx, ty, &t.title, ink, (right - tx).max(0.0));
                if t.done { p.fill(Rect::new(tx, ty, tw, 1.0), pal.faint); }
                if !t.notes.is_empty() { p.text(Face::Ui, 11.5, tx, row.cy() + 9.0, &t.notes, pal.muted, (right - tx).max(0.0)); }
                self.hits.push((Hit::TaskRow(t.id.clone()), row));
            }
        }
        if !any { p.text_center(Face::Ui, m.text, Rect::new(list.x, list.y, list.w, 100.0), "No tasks. Type one above and press Enter.", pal.muted); }
        p.restore(clip);
        if panel.is_some() {
            let r = Rect::new(body.right() - TASKS_DETAILS_W, body.y - 1.0, TASKS_DETAILS_W, body.h + 1.0);
            let today = self.today;
            if let Some(tp) = self.task_panel.as_mut() { tp.draw(p, pal, r, m, focused, today); }
        }
    }

    // ---------------- details ----------------

    fn draw_details(&mut self, p: &mut Painter, cols: &super::metrics::Colours, r: Rect, m: &Metrics, keyed: bool) {
        let pal = &cols.pal;
        let Some(d) = self.details.clone() else { return };
        p.fill(Rect::new(r.x, r.y, 1.0, r.h), pal.line);
        p.fill(r, pal.page);
        p.fill(Rect::new(r.x, r.y, 1.0, r.h), pal.line);
        let head = Rect::new(r.x, r.y, r.w, 48.0);
        let mut right = head.right() - 8.0;
        if d.editable {
            let more = Rect::new(right - 28.0, head.cy() - 14.0, 28.0, 28.0);
            self.icon_btn(p, pal, more, icons::DELETE, Hit::DetailsMore, false);
            let edit = Rect::new(more.x - 4.0 - 28.0, more.y, 28.0, 28.0);
            self.icon_btn(p, pal, edit, icons::EDIT, Hit::DetailsEdit, false);
            right = edit.x - 8.0;
        }
        p.text(Face::Semibold, m.text_title, head.x + 16.0, head.cy(), &d.title, pal.text, right - head.x - 24.0);
        let mut y = head.bottom() + 8.0;
        let line = |p: &mut Painter, icon: &str, text: &str, y: &mut f32| {
            if text.is_empty() { return; }
            p.icon(icon, 16.0, r.x + 24.0, *y + 10.0, pal.muted);
            let h = p.paragraph_height(Face::Ui, m.text, r.w - 64.0, text).max(20.0);
            p.paragraph(Face::Ui, m.text, r.x + 44.0, *y, r.w - 64.0, text, pal.text);
            *y += h + 12.0;
        };
        line(p, icons::CLOCK, &d.when, &mut y);
        line(p, icons::RELOAD, &d.repeat, &mut y);
        line(p, icons::INFO, &d.location, &mut y);
        p.rbox(Rect::new(r.x + 20.0, y + 6.0, 8.0, 8.0), 4.0, d.color);
        p.text(Face::Ui, m.text, r.x + 44.0, y + 10.0, &d.calendar, pal.text, r.w - 64.0);
        y += 32.0;
        if let Some(st) = d.rsvp.clone() {
            y = self.draw_rsvp(p, pal, r, y, &d, &st, m, keyed);
        }
        if !d.guests.is_empty() {
            p.fill(Rect::new(r.x + 16.0, y, r.w - 32.0, 1.0), pal.line);
            y += 12.0;
            p.text(Face::Semibold, m.text, r.x + 16.0, y + 8.0, &format!("{} guests", d.guests.len()), pal.text, r.w - 32.0);
            y += 20.0;
            p.text(Face::Ui, m.text_small, r.x + 16.0, y + 8.0, &d.guests_line, pal.muted, r.w - 32.0);
            y += 24.0;
            for (name, status, tone) in &d.guests {
                if y + 24.0 > r.bottom() { break; }
                let person = name.strip_suffix(" (you)").or_else(|| name.strip_suffix(" (organiser)")).unwrap_or(name);
                super::list::draw_tile(p, cols, Rect::new(r.x + 16.0, y, 24.0, 24.0), person, &crate::app::initials(person));
                let sw = p.measure(Face::Ui, 11.5, status) + 16.0;
                p.text(Face::Ui, m.text, r.x + 48.0, y + 12.0, name, pal.text, r.w - 48.0 - sw - 24.0);
                let cr = Rect::new(r.right() - 16.0 - sw, y + 2.0, sw, 20.0);
                let ink = match tone { 1 => [0x2e, 0x8b, 0x57], 2 => pal.muted, _ => pal.muted };
                p.frame(cr, 10.0, mix(pal.page, ink, 0.12), mix(pal.page, ink, 0.3));
                p.text_center(Face::Ui, 11.5, cr, status, ink);
                y += 32.0;
            }
        }
        if !d.notes.is_empty() && y + 40.0 < r.bottom() {
            p.fill(Rect::new(r.x + 16.0, y, r.w - 32.0, 1.0), pal.line);
            y += 12.0;
            p.paragraph(Face::Ui, m.text_small, r.x + 16.0, y, r.w - 32.0, &d.notes, pal.muted);
        }
    }

    /// The details' answer to an invitation: what the user said, Accept / Maybe / Decline (the
    /// one given filled), and a note for the organizer that goes with the next answer. Returns
    /// where the panel goes on.
    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_arguments)]
    fn draw_rsvp(&mut self, p: &mut Painter, pal: &Palette, r: Rect, mut y: f32, d: &Details, st: &str, m: &Metrics, keyed: bool) -> f32 {
        if self.rsvp_for != d.id { self.rsvp_note.field_mut().set_text(&d.rsvp_note); self.rsvp_for = d.id.clone(); }
        p.fill(Rect::new(r.x + 16.0, y, r.w - 32.0, 1.0), pal.line);
        y += 12.0;
        p.text(Face::Semibold, m.text, r.x + 16.0, y + 8.0, rsvp_said(st), pal.text, r.w - 32.0);
        y += 22.0;
        let gap = 8.0;
        let bw = ((r.w - 32.0 - 2.0 * gap) / 3.0).floor();
        for (i, (label, status)) in ANSWERS.iter().enumerate() {
            let b = Rect::new(r.x + 16.0 + i as f32 * (bw + gap), y, bw, 30.0);
            let on = *status == st;
            let look = button::Look { hovered: self.hover == Some(Hit::Rsvp(i)), pressed: self.pressed == Some(Hit::Rsvp(i)), ..Default::default() };
            button::draw(p, pal, b, label, if on { button::Kind::Primary } else { button::Kind::Secondary }, look);
            self.hits.push((Hit::Rsvp(i), b));
        }
        y += 30.0 + 10.0;
        let fr = Rect::new(r.x + 16.0, y, r.w - 32.0, 32.0);
        let focused = self.rsvp_focus;
        field::draw(p, pal, fr, &mut self.rsvp_note, field::Look { focused, ..Default::default() }, crate::ui::caret::on(focused && keyed, fr));
        self.hits.push((Hit::RsvpNote, fr));
        y + 32.0 + 16.0
    }

    /// An answer pressed (or Enter in the note): the status, and the note when it changed. The
    /// answer already given with the same note sends nothing.
    fn rsvp_answer(&mut self, i: usize) -> Act {
        let Some(d) = self.details.as_ref() else { return Act::None };
        let Some((_, st)) = ANSWERS.get(i) else { return Act::None };
        let typed = self.rsvp_note.text().trim().to_string();
        let note = (typed != d.rsvp_note.trim()).then_some(typed);
        if note.is_none() && d.rsvp.as_deref() == Some(*st) { return Act::Say("That is your answer already.".into()); }
        self.rsvp_focus = false;
        Act::Rsvp(d.id.clone(), st.to_string(), note)
    }

    // ---------------- the right-click menu ----------------

    /// A right click at `x`, `y`: the menu of the event there or of the empty slot or day there.
    /// The event is outlined as the menu's target (`ctx_for`); the selection and the details stay
    /// as they are (a right click opens nothing).
    pub fn context(&mut self, x: f32, y: f32) -> Act {
        if self.modal() { return Act::None; }
        self.menu = None;
        self.ctx = None;
        self.ctx_for = None;
        let (items, act): (Vec<MarkedItem<CtxAct>>, Act) = match self.hit(x, y) {
            Some(Hit::Event(id)) | Some(Hit::Row(id)) => {
                self.ctx_for = Some(id.clone());
                (self.event_menu(&id), Act::Redraw)
            }
            Some(Hit::Slot(t)) => (vec![Item::new(CtxAct::New(t, false), "&New event here").icon(icons::PLUS).hint("C").into(),
                Item::new(CtxAct::New(t.date().and_hms_opt(0, 0, 0).unwrap_or(t), true), "New &all-day event").icon(icons::CALENDAR).into()], Act::Redraw),
            Some(Hit::Cell(d)) => (vec![Item::new(CtxAct::New(d.and_hms_opt(9, 0, 0).unwrap_or_default(), false), "&New event").icon(icons::PLUS).hint("C").into(),
                Item::new(CtxAct::New(d.and_hms_opt(0, 0, 0).unwrap_or_default(), true), "New &all-day event").icon(icons::CALENDAR).into()], Act::Redraw),
            _ => return Act::None,
        };
        if items.is_empty() { return act; }
        self.ctx = Some(Menu::new_marked(items, x, y, false).access_keys(true).min_width(220.0));
        act
    }

    /// The rows of an event's menu: open, edit, duplicate; the answer when the user is a guest;
    /// another calendar and a colour; delete (a series asks which ones).
    fn event_menu(&self, id: &str) -> Vec<MarkedItem<CtxAct>> {
        let Some(o) = self.occ(id) else { return vec![] };
        let id = id.to_string();
        let event = o.kind == 0;
        let mine = event && self.writable(&o.calendar);
        let mut v: Vec<MarkedItem<CtxAct>> = vec![Item::new(CtxAct::Open(id.clone()), "&Open").icon(icons::FOLDER_OPEN).into()];
        if !event { return v; }
        if mine { v.push(Item::new(CtxAct::Edit(id.clone()), "&Edit\u{2026}").icon(icons::EDIT).hint("Enter").into()); }
        v.push(Item::new(CtxAct::Duplicate(id.clone()), "D&uplicate\u{2026}").icon(icons::PLUS).into());
        if let Some(st) = self.rsvp_of.get(&o.base) {
            for (k, (label, status)) in ANSWERS.iter().enumerate() {
                let mut it = Item::new(CtxAct::Rsvp(id.clone(), status), *label);
                if k == 0 { it = it.sep(); }
                v.push(it.radio(st == status));
            }
        }
        if mine {
            let others = self.move_targets(&o.calendar);
            v.push(Item::new(CtxAct::MoveMenu(id.clone()), "&Move to calendar\u{2026}").icon(icons::MOVE_TO).enabled(!others.is_empty()).sep().into());
            v.push(Item::new(CtxAct::ColorMenu(id.clone()), "Co&lour\u{2026}").icon(icons::PALETTE).into());
            v.push(Item::new(CtxAct::Delete(id), "&Delete\u{2026}").icon(icons::DELETE).hint("Del").sep().danger());
        }
        v
    }

    /// The calendars an event of `cal` can move to: the other writable ones of its account.
    fn move_targets(&self, cal: &str) -> Vec<&CalInfo> {
        let acc = crate::calendar::split_ns(cal).0;
        self.cals.iter().filter(|c| c.id != cal && c.writable && !c.tasks && c.group != Group::Subscribed && c.id != crate::calendar::BIRTHDAY_CAL && crate::calendar::split_ns(&c.id).0 == acc).collect()
    }

    /// A row of the right-click menu was chosen.
    pub fn ctx_chose(&mut self, a: CtxAct) -> Act {
        let anchor = self.ctx_anchor();
        match a {
            CtxAct::Open(id) => {
                let Some(day) = self.occ(&id).map(|o| o.start.date()) else { return Act::None };
                if self.view != View::Day || self.anchor != day { self.goto(day); self.set_view(View::Day); }
                self.sel = Some(id.clone());
                Act::Seq(vec![Act::Range, Act::Select(id)])
            }
            CtxAct::Edit(id) => Act::Edit(id),
            CtxAct::Duplicate(id) => Act::Duplicate(id),
            CtxAct::Delete(id) => self.ask_delete(id),
            CtxAct::Rsvp(id, st) => Act::Rsvp(id, st.to_string(), None),
            CtxAct::MoveTo(id, cal) => Act::SetCalendar(id, cal),
            CtxAct::Color(id, c) => Act::SetColor(id, c),
            CtxAct::New(t, all_day) => Act::New(t, t + Duration::hours(1), all_day),
            CtxAct::MoveMenu(id) => {
                let Some(cal) = self.occ(&id).map(|o| o.calendar.clone()) else { return Act::None };
                let items: Vec<MarkedItem<CtxAct>> = self.move_targets(&cal).into_iter()
                    .map(|c| Item::new(CtxAct::MoveTo(id.clone(), c.id.clone()), c.name.clone()).two_line("").lead(Lead::Round { text: String::new(), fill: c.color })).collect();
                self.ctx = Some(Menu::new_marked(items, anchor.0, anchor.1, false).min_width(220.0));
                Act::Redraw
            }
            CtxAct::ColorMenu(id) => {
                let Some(o) = self.occ(&id).cloned() else { return Act::None };
                let own = self.ev_colors.get(&o.base).copied();
                let cal = self.color_for(&o.calendar);
                let mut items: Vec<MarkedItem<CtxAct>> = vec![Item::new(CtxAct::Color(id.clone(), None), "Calendar colour").two_line(self.cals.iter().find(|c| c.id == o.calendar).map(|c| c.name.clone()).unwrap_or_default()).lead(Lead::Round { text: String::new(), fill: cal })];
                for (name, hex) in EVENT_COLORS {
                    let fill = crate::calendar::hex_color(hex).map(rgb_of).unwrap_or(cal);
                    let label = if own == Some(fill) { format!("{name} (now)") } else { name.to_string() };
                    items.push(Item::new(CtxAct::Color(id.clone(), Some(hex.to_string())), label).two_line("").lead(Lead::Round { text: String::new(), fill }));
                }
                self.ctx = Some(Menu::new_marked(items, anchor.0, anchor.1, false).min_width(220.0));
                Act::Redraw
            }
        }
    }

    /// Where the open right-click menu hangs (a second menu opens in its place).
    fn ctx_anchor(&self) -> (f32, f32) { self.ctx.as_ref().map(|m| { let r = m.rect(); (r.x, r.y) }).unwrap_or((self.win.cx(), self.win.cy())) }

    /// The right-click menu's rows (labels, for the automation channel and tests).
    pub fn ctx_labels(&self) -> Vec<String> { self.ctx.as_ref().map(|m| m.items.iter().map(|i| i.label.replace('&', "")).collect()).unwrap_or_default() }

    /// Chooses the row of the open right-click menu whose label starts with `label`.
    pub fn ctx_pick(&mut self, label: &str) -> Option<Act> {
        let m = self.ctx.as_ref()?;
        let want = label.to_lowercase();
        let i = m.items.iter().position(|it| it.enabled && it.label.replace('&', "").to_lowercase().starts_with(&want))?;
        let a = m.items[i].id.clone();
        self.ctx = None;
        Some(self.ctx_chose(a))
    }

    pub fn close_ctx(&mut self) { self.ctx = None; }

    // ---------------- queries for the automation channel and tests ----------------

    pub fn rect_of_event(&self, id: &str) -> Option<Rect> {
        self.hits.iter().find(|(h, _)| matches!(h, Hit::Event(i) if i == id)).map(|(_, r)| *r)
    }

    /// The pointer press and release of a drawn event's centre, as a click would do.
    pub fn click_event(&mut self, id: &str, clicks: u8) -> Act {
        let Some(r) = self.rect_of_event(id) else { return Act::None };
        let a = self.press(r.cx(), r.cy(), clicks);
        let b = self.release(r.cx(), r.cy());
        if matches!(a, Act::Edit(_)) { a } else if matches!(b, Act::None | Act::Redraw) { a } else { b }
    }

    pub fn has_ask(&self) -> bool { self.ask.is_some() }
    pub fn has_ask_pub(&self) -> bool { self.ask.is_some() }

    pub fn state_json(&self) -> serde_json::Value {
        let (from, to) = self.range();
        serde_json::json!({
            "view": self.view.name(), "anchor": self.anchor.to_string(), "title": self.title(), "range": [from.to_string(), to.to_string()],
            "occurrences": self.occs.len(), "visible": self.visible().len(), "selected": self.sel,
            "calendars": self.cals.iter().map(|c| serde_json::json!({"id": c.id, "name": c.name, "shown": c.shown, "writable": c.writable})).collect::<Vec<_>>(),
            "tasks": self.tasks.len(), "ask": self.ask.is_some(), "editor": self.editor.is_some(), "editor_form": self.editor.as_ref().map(|e| e.summary()), "note": self.note, "busy": self.busy,
        })
    }
}

/// The screen's single-line fields, for the pointer's editing (`ui::textin`): the editor's, the
/// task panel's, the task field and the answer's note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextKey { Ed(ced::TextKey), Panel(super::task_panel::TextKey), Task, Rsvp }

impl Page {
    /// The task panel when it is the Tasks view's and nothing is asked over it.
    fn panel_shown(&self) -> bool { self.ask.is_none() && self.editor.is_none() && self.view == View::Tasks && self.task_panel.is_some() }
}

impl Fields for Page {
    type Key = TextKey;

    fn text_at(&self, x: f32, y: f32) -> Option<TextKey> {
        if self.ask.is_some() { return None; }
        if let Some(ed) = self.editor.as_ref() { return ed.text_at(x, y).map(TextKey::Ed); }
        // the right-click menu and a dropdown close on a press, and take it
        if self.ctx.is_some() || self.menu.is_some() { return None; }
        if self.panel_shown() {
            let tp = self.task_panel.as_ref().unwrap();
            if tp.contains(x, y) { return tp.text_at(x, y).map(TextKey::Panel); }
        }
        match self.hit(x, y) {
            Some(Hit::TaskAdd) if self.view == View::Tasks => Some(TextKey::Task),
            Some(Hit::RsvpNote) if self.details.is_some() => Some(TextKey::Rsvp),
            _ => None,
        }
    }

    fn text_focus(&self) -> Option<TextKey> {
        if let Some(ed) = self.editor.as_ref() { return if self.ask.is_none() { ed.text_focus().map(TextKey::Ed) } else { None }; }
        if self.panel_shown() {
            if let Some(k) = self.task_panel.as_ref().and_then(|t| t.text_focus()) { return Some(TextKey::Panel(k)); }
        }
        if self.task_focus && self.view == View::Tasks { return Some(TextKey::Task); }
        if self.rsvp_focus && self.details.is_some() { return Some(TextKey::Rsvp); }
        None
    }

    fn text_slots(&mut self) -> Vec<Slot<'_, TextKey>> {
        let at = |h: Hit| self.hits.iter().rev().find(|(k, _)| *k == h).map(|(_, r)| *r).unwrap_or_default();
        let (task_r, rsvp_r) = (at(Hit::TaskAdd), at(Hit::RsvpNote));
        let mut v: Vec<Slot<'_, TextKey>> = vec![];
        if let Some(ed) = self.editor.as_mut() {
            v.extend(ed.text_slots().into_iter().map(|s| Slot { key: TextKey::Ed(s.key), field: s.field, input: s.input, r: s.r }));
        }
        if let Some(tp) = self.task_panel.as_mut() {
            v.extend(tp.text_slots().into_iter().map(|s| Slot { key: TextKey::Panel(s.key), field: s.field, input: s.input, r: s.r }));
        }
        v.push(Slot { key: TextKey::Task, field: textin::Field::Framed(&mut self.task_field), input: &mut self.task_in, r: task_r });
        v.push(Slot { key: TextKey::Rsvp, field: textin::Field::Framed(&mut self.rsvp_note), input: &mut self.rsvp_in, r: rsvp_r });
        v
    }

    fn text_edited(&mut self, k: TextKey) {
        match k {
            TextKey::Ed(k) => if let Some(ed) = self.editor.as_mut() { ed.text_edited(k) },
            TextKey::Panel(k) => if let Some(tp) = self.task_panel.as_mut() { tp.text_edited(k) },
            TextKey::Task | TextKey::Rsvp => {}
        }
    }

    fn text_menu_open(&self) -> bool {
        self.task_in.menu_open() || self.rsvp_in.menu_open()
            || self.editor.as_ref().is_some_and(|e| e.text_menu_open())
            || self.task_panel.as_ref().is_some_and(|t| t.text_menu_open())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Page {
        let today = NaiveDate::from_ymd_opt(2026, 11, 25).unwrap();
        Page::new(today, today.and_hms_opt(11, 42, 0).unwrap())
    }

    #[test]
    fn the_ranges_follow_the_view() {
        let mut p = page();
        p.view = View::Week;
        assert_eq!(p.range(), (NaiveDate::from_ymd_opt(2026, 11, 23).unwrap(), NaiveDate::from_ymd_opt(2026, 11, 30).unwrap()));
        assert_eq!(p.title(), "23\u{2013}29 November 2026");
        p.view = View::Month;
        let (f, t) = p.range();
        assert_eq!((f, t - f), (NaiveDate::from_ymd_opt(2026, 10, 26).unwrap(), Duration::days(42)));
        p.view = View::Day;
        assert_eq!(p.title(), "Wednesday 25 November 2026");
        p.fmt = DateFmt::new(crate::cal_fmt::Region::Us, false);
        assert_eq!(p.title(), "Wednesday, November 25, 2026");
        p.fmt = DateFmt::default();
        p.first_dow = 0;
        p.view = View::Week;
        assert_eq!(p.range().0, NaiveDate::from_ymd_opt(2026, 11, 22).unwrap());
    }

    #[test]
    fn previous_and_next_step_by_the_view() {
        let mut p = page();
        p.view = View::Month;
        p.nav("next");
        assert_eq!(p.anchor, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap());
        p.nav("prev");
        p.nav("prev");
        assert_eq!(p.anchor, NaiveDate::from_ymd_opt(2026, 10, 1).unwrap());
        p.set_view(View::Week);
        p.nav("today");
        p.nav("next");
        assert_eq!(p.anchor, NaiveDate::from_ymd_opt(2026, 12, 2).unwrap());
        assert_eq!(p.mini, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap());
    }

    #[test]
    fn a_hidden_calendar_leaves_the_views() {
        let mut p = page();
        p.cals = vec![
            CalInfo { id: "a".into(), name: "A".into(), color: [1, 2, 3], shown: true, writable: true, group: Group::Mine, tasks: false },
            CalInfo { id: "b".into(), name: "B".into(), color: [4, 5, 6], shown: true, writable: false, group: Group::Mine, tasks: false },
        ];
        let o = |id: &str, cal: &str| Occ { id: id.into(), base: id.into(), rid: None, title: id.into(), start: p.now, end: p.now + Duration::hours(1), all_day: false, calendar: cal.into(), location: String::new(), kind: 0, done: false };
        p.occs = vec![o("1", "a"), o("2", "b")];
        assert_eq!(p.visible().len(), 2);
        assert!(matches!(p.toggle_cal(1), Act::Shown(id, false) if id == "b"));
        assert_eq!(p.visible().len(), 1);
        assert!(!p.writable("b") && p.writable("a"));
    }

    #[test]
    fn a_series_asks_which_occurrences_before_a_delete_or_a_move() {
        let mut p = page();
        p.cals = vec![CalInfo { id: "a".into(), name: "A".into(), color: [1, 2, 3], shown: true, writable: true, group: Group::Mine, tasks: false }];
        let mk = |id: &str, rid: Option<&str>| Occ { id: id.into(), base: "e".into(), rid: rid.map(String::from), title: "T".into(), start: p.now, end: p.now + Duration::hours(1), all_day: false, calendar: "a".into(), location: String::new(), kind: 0, done: false };
        p.occs = vec![mk("e", None), mk("s|2026-11-25T11:42:00", Some("2026-11-25T11:42:00"))];
        // A plain event defaults to Cancel. Moving to Delete confirms the one event.
        assert!(matches!(p.ask_delete("e".into()), Act::Redraw));
        assert!(p.has_ask());
        assert!(matches!(p.key(&KeyName::Enter, Mods::default(), None), Act::Redraw));
        assert!(!p.has_ask());
        assert!(matches!(p.ask_delete("e".into()), Act::Redraw));
        assert!(matches!(p.key(&KeyName::Right, Mods::default(), None), Act::Redraw));
        assert!(matches!(p.key(&KeyName::Enter, Mods::default(), None), Act::Delete(id, 2) if id == "e"));
        // a series: three answers
        assert!(matches!(p.ask_delete("s|2026-11-25T11:42:00".into()), Act::Redraw));
        assert!(matches!(p.key(&KeyName::Char('2'), Mods::default(), None), Act::Delete(_, 1)));
        let to = p.now + Duration::days(1);
        assert!(matches!(p.ask_move("s|2026-11-25T11:42:00".into(), to, false), Act::Redraw));
        assert!(matches!(p.key(&KeyName::Char('1'), Mods::default(), None), Act::Move(_, t, false, 0) if t == to));
        assert!(matches!(p.ask_move("e".into(), to, false), Act::Move(_, _, false, 2)));
        // read-only calendars do not delete
        p.cals[0].writable = false;
        assert!(matches!(p.ask_delete("e".into()), Act::Say(_)));
    }

    #[test]
    fn keys_navigate() {
        let mut p = page();
        assert!(matches!(p.key(&KeyName::Char('m'), Mods::default(), None), Act::Range));
        assert_eq!(p.view, View::Month);
        assert!(matches!(p.key(&KeyName::Char('j'), Mods::default(), None), Act::Range));
        assert_eq!(p.anchor.month(), 12);
        assert!(matches!(p.key(&KeyName::Char('c'), Mods::default(), None), Act::New(..)));
        assert!(matches!(p.key(&KeyName::Char('x'), Mods::default(), None), Act::Unused));
    }

    #[test]
    fn a_drop_lands_on_the_quarter_hour_of_the_column() {
        let body = Rect::new(0.0, 100.0, 800.0, 500.0);
        let day = NaiveDate::from_ymd_opt(2026, 11, 26).unwrap();
        let cols = vec![(day, Rect::new(56.0, 100.0, 100.0, 500.0))];
        let d = Drag { id: "e".into(), start: day.and_hms_opt(9, 0, 0).unwrap(), dur: Duration::hours(1), all_day: false, grab_dy: 0.0, from: (0.0, 0.0), moved: true, to: None };
        // 10:07 at the pointer with the grid scrolled to 07:00: (y - 100 + 336) / 48 h
        let y = 100.0 + 3.0 * HOUR + 3.5 * 4.0 - FIRST_HOUR as f32 * HOUR + FIRST_HOUR as f32 * HOUR;
        let t = Page::drop_at(&View::Week, &cols, body, FIRST_HOUR as f32 * HOUR, &d, 80.0, y).unwrap();
        assert_eq!(t.date(), day);
        assert_eq!(t.minute() % 15, 0);
        assert!(Page::drop_at(&View::Week, &cols, body, 0.0, &d, 20.0, y).is_none(), "off the columns");
    }

    #[test]
    fn a_timed_drop_on_the_all_day_strip_keeps_its_time() {
        let body = Rect::new(0.0, 100.0, 800.0, 500.0);
        let day = NaiveDate::from_ymd_opt(2026, 11, 26).unwrap();
        let cols = vec![(day, Rect::new(56.0, 100.0, 100.0, 500.0))];
        let d = Drag { id: "e".into(), start: day.and_hms_opt(9, 30, 0).unwrap(), dur: Duration::hours(1), all_day: false, grab_dy: 0.0, from: (0.0, 0.0), moved: true, to: None };
        let t = Page::drop_at(&View::Week, &cols, body, 0.0, &d, 80.0, 90.0).unwrap();
        assert_eq!(t, day.and_hms_opt(9, 30, 0).unwrap());
    }

    fn with_event(rsvp: Option<&str>) -> Page {
        let mut p = page();
        let cal = |id: &str, g: Group, w: bool| CalInfo { id: id.into(), name: id.to_uppercase(), color: [1, 2, 3], shown: true, writable: w, group: g, tasks: false };
        p.cals = vec![cal("a", Group::Mine, true), cal("b", Group::Mine, true), cal("s", Group::Subscribed, false), cal("X~c", Group::Shared, true)];
        p.occs = vec![Occ { id: "e".into(), base: "e".into(), rid: None, title: "Q3".into(), start: p.now, end: p.now + Duration::hours(1), all_day: false, calendar: "a".into(), location: String::new(), kind: 0, done: false }];
        if let Some(st) = rsvp { p.rsvp_of.insert("e".into(), st.into()); }
        p.sel = Some("e".into());
        p.details = Some(Details { id: "e".into(), rsvp: rsvp.map(String::from), ..Default::default() });
        p
    }

    #[test]
    fn tasks_is_a_view_of_the_switcher_with_its_own_key() {
        let mut p = page();
        assert_eq!(SEGMENTS.len(), VIEWS.len());
        assert!(VIEWS.iter().enumerate().all(|(i, v)| *v as usize == i && v.name().eq_ignore_ascii_case(SEGMENTS[i])));
        assert!(matches!(p.key(&KeyName::Char('l'), Mods::default(), None), Act::Range));
        assert_eq!(p.view, View::Tasks);
        // the head keeps its switcher in Tasks: d goes back
        assert!(matches!(p.key(&KeyName::Char('d'), Mods::default(), None), Act::Range));
        assert_eq!(p.view, View::Day);
    }

    #[test]
    fn an_answer_sends_its_status_and_a_changed_note_only() {
        let mut p = with_event(Some("needs-action"));
        assert!(matches!(p.rsvp_answer(0), Act::Rsvp(id, st, None) if id == "e" && st == "accepted"));
        // a note typed goes with the answer; the same answer with the same note sends nothing
        p.details.as_mut().unwrap().rsvp = Some("accepted".into());
        assert!(matches!(p.rsvp_answer(0), Act::Say(_)));
        p.rsvp_note.field_mut().set_text("Late by ten minutes");
        assert!(matches!(p.rsvp_answer(0), Act::Rsvp(_, st, Some(n)) if st == "accepted" && n == "Late by ten minutes"));
        // a note taken away is sent as empty (the server drops it)
        p.details.as_mut().unwrap().rsvp_note = "Late by ten minutes".into();
        p.rsvp_note.field_mut().set_text("");
        assert!(matches!(p.rsvp_answer(2), Act::Rsvp(_, st, Some(n)) if st == "declined" && n.is_empty()));
        // Enter in the note field sends it with the answer given
        p.rsvp_focus = true;
        p.rsvp_note.field_mut().set_text("Sorry");
        assert!(matches!(p.key(&KeyName::Enter, Mods::default(), None), Act::Rsvp(_, st, Some(n)) if st == "accepted" && n == "Sorry"));
        assert_eq!(rsvp_said("tentative"), "You might go");
        assert_eq!(rsvp_said("needs-action"), "Are you going?");
    }

    #[test]
    fn the_right_click_menu_of_an_event_offers_what_it_may_do() {
        let p = with_event(Some("tentative"));
        let menu = Menu::new_marked(p.event_menu("e"), 0.0, 0.0, false);
        let labels: Vec<String> = menu.items.iter().map(|i| i.label.replace('&', "")).collect();
        assert_eq!(labels, ["Open", "Edit\u{2026}", "Duplicate\u{2026}", "Accept", "Maybe", "Decline", "Move to calendar\u{2026}", "Colour\u{2026}", "Delete\u{2026}"]);
        assert!(menu.is_radio(4) && menu.items[4].checked && !menu.items[3].checked, "the answer given is marked");
        // no two rows share an access key
        let keys: Vec<char> = menu.items.iter().filter_map(|i| mdshared_ui::menu::access_key_of(&i.label)).map(|c| c.to_ascii_lowercase()).collect();
        assert!(keys.iter().enumerate().all(|(i, k)| !keys[..i].contains(k)), "{keys:?}");
        // only the other writable calendars of the event's own account
        let to: Vec<&str> = p.move_targets("a").iter().map(|c| c.id.as_str()).collect();
        assert_eq!(to, ["b"]);
        // a read-only calendar's event: open and copy only; no answers without an invitation
        let mut q = with_event(None);
        q.occs[0].calendar = "s".into();
        let labels: Vec<String> = Menu::new_marked(q.event_menu("e"), 0.0, 0.0, false).items.iter().map(|i| i.label.replace('&', "")).collect();
        assert_eq!(labels, ["Open", "Duplicate\u{2026}"]);
    }

    #[test]
    fn a_right_click_targets_the_event_and_opens_nothing() {
        let mut p = with_event(Some("needs-action"));
        p.sel = None;
        p.details = None;
        // the event as the last frame drew it
        p.hits = vec![(Hit::Event("e".into()), Rect::new(10.0, 10.0, 100.0, 40.0))];
        assert!(matches!(p.context(50.0, 30.0), Act::Redraw), "no Select: the details do not follow");
        assert!(p.sel.is_none() && p.details.is_none(), "a right click selects nothing");
        assert!(p.ctx_open() && p.ctx_target("e"));
        // the menu gone: no target
        p.close_ctx();
        assert!(!p.ctx_target("e"));
        // a right click on another place while the menu is up retargets (an empty spot: no target)
        p.context(50.0, 30.0);
        p.hits.push((Hit::Cell(p.today), Rect::new(200.0, 10.0, 100.0, 40.0)));
        p.context(250.0, 30.0);
        assert!(!p.ctx_target("e") && p.ctx_open());
    }

    #[test]
    fn menu_rows_turn_into_acts() {
        let mut p = with_event(Some("needs-action"));
        p.view = View::Week;
        assert!(matches!(p.ctx_chose(CtxAct::Rsvp("e".into(), "declined")), Act::Rsvp(_, st, None) if st == "declined"));
        assert!(matches!(p.ctx_chose(CtxAct::Duplicate("e".into())), Act::Duplicate(_)));
        assert!(matches!(p.ctx_chose(CtxAct::Color("e".into(), None)), Act::SetColor(_, None)));
        assert!(matches!(p.ctx_chose(CtxAct::MoveMenu("e".into())), Act::Redraw));
        assert_eq!(p.ctx_labels(), ["B"], "the second menu lists the calendars");
        assert!(matches!(p.ctx_pick("b"), Some(Act::SetCalendar(_, c)) if c == "b"));
        assert!(!p.ctx_open());
        // Open: the day of the event, its details
        assert!(matches!(p.ctx_chose(CtxAct::Open("e".into())), Act::Seq(_)));
        assert_eq!((p.view, p.anchor), (View::Day, p.today));
        assert!(matches!(p.ctx_chose(CtxAct::Delete("e".into())), Act::Redraw) && p.has_ask());
        p.cancel_ask();
        let t = p.now;
        assert!(matches!(p.ctx_chose(CtxAct::New(t, false)), Act::New(s, e, false) if s == t && e == t + Duration::hours(1)));
    }

    #[test]
    fn a_week_event_that_overlaps_nothing_is_drawn_full_width() {
        let col = (100.0, 134.0);
        let full = lane_rect(col.0, col.1, crate::calendar::Lane { col: 0, span: 1, cols: 1 });
        assert_eq!(full, (102.0, 128.0));
        let left = lane_rect(col.0, col.1, crate::calendar::Lane { col: 0, span: 1, cols: 2 });
        let right = lane_rect(col.0, col.1, crate::calendar::Lane { col: 1, span: 1, cols: 2 });
        assert_eq!(left.0, full.0);
        assert!((right.0 + right.1 - (full.0 + full.1)).abs() < 0.01, "the last column ends where a lone event does");
        assert!(left.0 + left.1 < right.0, "a gap between neighbours");
        let wide = lane_rect(col.0, col.1, crate::calendar::Lane { col: 0, span: 2, cols: 2 });
        assert_eq!(wide, full);
    }

    #[test]
    fn a_copy_is_a_new_event_and_one_occurrence_does_not_repeat() {
        let cals = vec![serde_json::json!({"id": "a", "name": "A", "isDefault": true, "myRights": {"mayWriteAll": true, "mayWriteOwn": true, "mayAddItems": true}}),
            serde_json::json!({"id": "s", "name": "Sub", "myRights": {"mayReadItems": true}})];
        let ev = serde_json::json!({"id": "x", "title": "Standup", "start": "2026-11-02T09:00:00", "duration": "PT30M", "calendarIds": {"s": true},
            "recurrenceRules": [{"@type": "RecurrenceRule", "frequency": "weekly"}]});
        let at = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap().and_hms_opt(9, 0, 0).unwrap();
        let ed = ced::Editor::duplicate(ev, Some(("2026-11-16T09:00:00".into(), at, at + Duration::minutes(30))), &cals, vec!["me@x.org".into()]);
        assert!(ed.is_new());
        let f = ed.form();
        assert_eq!((f.title.as_str(), f.start, f.repeat), ("Standup", at, 0));
        assert_eq!(f.calendar, "a", "a read-only calendar's event is copied into one the user can add to");
        // someone else's meeting: no guests on the copy; the user's own: its guests stay
        let theirs = serde_json::json!({"id": "m", "title": "Q3", "start": "2026-11-26T09:30:00", "duration": "PT1H", "calendarIds": {"a": true}, "participants": {
            "o": {"calendarAddress": "mailto:ada@x.org", "roles": {"owner": true, "attendee": true}},
            "g": {"calendarAddress": "mailto:basil@x.org", "roles": {"attendee": true}},
            "m": {"calendarAddress": "mailto:me@x.org", "roles": {"attendee": true}}}});
        assert!(ced::Editor::duplicate(theirs.clone(), None, &cals, vec!["me@x.org".into()]).form().attendees.is_empty());
        let own = ced::Editor::duplicate(theirs, None, &cals, vec!["ada@x.org".into()]).form();
        assert_eq!(own.attendees.iter().map(|p| p.email.as_str()).collect::<Vec<_>>(), ["basil@x.org", "me@x.org"]);
        assert!(own.organizer);
        // my own event that lists me (by an identity) as a guest: the copy does not invite me
        let mine = serde_json::json!({"id": "n", "title": "Mine", "start": "2026-11-26T09:30:00", "duration": "PT1H", "calendarIds": {"a": true}, "participants": {
            "o": {"calendarAddress": "mailto:me@x.org", "roles": {"owner": true, "attendee": true}},
            "g": {"calendarAddress": "mailto:basil@x.org", "roles": {"attendee": true}},
            "i": {"calendarAddress": "mailto:Me.Work@x.org", "roles": {"attendee": true}}}});
        let f = ced::Editor::duplicate(mine, None, &cals, vec!["me@x.org".into(), "me.work@x.org".into()]).form();
        assert_eq!(f.attendees.iter().map(|p| p.email.as_str()).collect::<Vec<_>>(), ["basil@x.org"]);
    }

    #[test]
    fn a_copy_from_a_read_only_shared_calendar_goes_to_a_writable_one_of_any_account() {
        let rights = |w: bool| serde_json::json!({"mayReadItems": true, "mayWriteAll": w, "mayWriteOwn": w, "mayAddItems": w});
        let cals = vec![
            serde_json::json!({"id": "a", "name": "Mine", "isDefault": true, "myRights": rights(true)}),
            serde_json::json!({"id": "X~r", "name": "Team", "_shared": true, "myRights": rights(false)}),
            serde_json::json!({"id": "X~w", "name": "Team rw", "_shared": true, "myRights": rights(true)}),
        ];
        let ev = serde_json::json!({"id": "X~e", "title": "Read only", "start": "2026-11-26T09:30:00", "duration": "PT1H", "calendarIds": {"X~r": true}});
        let ed = ced::Editor::duplicate(ev, None, &cals, vec!["me@x.org".into()]);
        assert_eq!(ed.form().calendar, "a", "the default calendar, not the read-only one");
        assert_eq!(ed.calendar_ids(), ["a", "X~w"], "every writable calendar, of any account; not the read-only one");
        // the event's own calendar when it is writable, even in another account
        let ev = serde_json::json!({"id": "X~f", "title": "Shared rw", "start": "2026-11-26T09:30:00", "duration": "PT1H", "calendarIds": {"X~w": true}});
        assert_eq!(ced::Editor::duplicate(ev, None, &cals, vec!["me@x.org".into()]).form().calendar, "X~w");
    }

    #[test]
    fn a_shared_account_task_is_offered_only_its_own_accounts_calendars() {
        let mut p = page();
        let cal = |id: &str, g: Group| CalInfo { id: id.into(), name: id.into(), color: [1, 2, 3], shown: true, writable: true, group: g, tasks: false };
        p.cals = vec![cal("c1", Group::Mine), cal("B~c5", Group::Shared), cal("B~c6", Group::Shared)];
        let mut item = TaskItem { id: "B~t1".into(), ..Default::default() };
        item.form.list = "B~c5".into();
        p.tasks = vec![item];
        p.task_sel = Some("B~t1".into());
        p.sync_panel();
        let tp = p.task_panel.as_mut().unwrap();
        tp.set_list("c1");
        assert_eq!(tp.summary()["list"], "B~c5", "a primary calendar is not offered");
        tp.set_list("B~c6");
        assert_eq!(tp.summary()["list"], "B~c6");
    }
}
