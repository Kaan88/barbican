use super::*;
use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

const CACHE_AGE: Duration = Duration::from_secs(45);
const CACHE_SIZE: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityKey {
    pub account: String,
    contact: String,
    revision: u64,
    pub addrs: BTreeSet<String>,
}

pub struct Request {
    pub key: ActivityKey,
    ticket: Weak<()>,
}

impl Request {
    pub fn current(&self) -> bool { self.ticket.strong_count() > 0 }
}

struct Slot<T> {
    result: Option<T>,
    ticket: Option<Arc<()>>,
    fetched: Option<Instant>,
    refresh: bool,
}

impl<T> Default for Slot<T> {
    fn default() -> Self { Self { result: None, ticket: None, fetched: None, refresh: false } }
}

impl<T> Slot<T> {
    fn start(&mut self, key: &ActivityKey) -> Option<Request> {
        if self.result.is_some() || self.ticket.is_some() { return None; }
        let ticket = Arc::new(());
        let request = Request { key: key.clone(), ticket: Arc::downgrade(&ticket) };
        self.ticket = Some(ticket);
        Some(request)
    }

    fn land(&mut self, request: &Request, result: T) -> bool {
        if !self.ticket.as_ref().is_some_and(|ticket| request.ticket.ptr_eq(&Arc::downgrade(ticket))) { return false; }
        self.ticket = None;
        if std::mem::take(&mut self.refresh) { return false; }
        self.result = Some(result);
        self.fetched = Some(Instant::now());
        true
    }

    fn invalidate(&mut self) {
        self.result = None;
        self.fetched = None;
        self.refresh = self.ticket.is_some();
    }
}

pub(super) struct Activity {
    key: ActivityKey,
    cursor: timeline::Cursor,
    previous: Vec<timeline::Cursor>,
    expanded: bool,
    focus_result: bool,
    first_page: Option<(Instant, timeline::MailPage)>,
    mail_access: bool,
    calendar_access: bool,
    mail: Slot<Result<timeline::MailPage, timeline::MailError>>,
    events: Slot<Result<timeline::Upcoming, String>>,
}

impl Activity {
    fn new(key: ActivityKey) -> Self {
        Self {
            key, cursor: Default::default(), previous: vec![], expanded: false, focus_result: false,
            first_page: None, mail_access: true, calendar_access: true, mail: Slot::default(), events: Slot::default(),
        }
    }

    fn mail_landed(&mut self, request: &Request, page: Result<timeline::MailPage, timeline::MailError>) -> bool {
        if !self.mail.land(request, page) { return false; }
        if self.cursor.position == 0 {
            self.first_page = self.mail.fetched.zip(self.mail.result.as_ref().and_then(|p| p.as_ref().ok()).cloned());
        }
        true
    }

    fn clear_mail(&mut self) {
        self.mail = Slot::default();
        self.reset_mail_paging();
    }

    fn invalidate_mail(&mut self) {
        self.mail.invalidate();
        self.reset_mail_paging();
    }

    fn reset_mail_paging(&mut self) {
        self.cursor = Default::default();
        self.previous.clear();
        self.first_page = None;
        self.expanded = false;
        self.focus_result = false;
    }

    fn maintain(&mut self, now: Instant, session: Option<&Value>) -> (bool, bool) {
        let allowed = |cap| session.is_none_or(|s| timeline::account_supports(s, contacts::CAP, &self.key.account)
            && timeline::account_supports(s, cap, &self.key.account));
        let mail_access = allowed(timeline::MAIL);
        let calendar_access = allowed(crate::calendar::CAL);
        let expired = |fetched: Option<Instant>| fetched.is_some_and(|at| now.saturating_duration_since(at) >= CACHE_AGE);
        let reset_mail = self.mail_access != mail_access || expired(self.mail.fetched);
        let reset_events = self.calendar_access != calendar_access || expired(self.events.fetched);
        if reset_mail { self.clear_mail(); }
        if reset_events { self.events = Slot::default(); }
        if self.first_page.as_ref().is_some_and(|(at, _)| expired(Some(*at))) { self.first_page = None; }
        self.mail_access = mail_access;
        self.calendar_access = calendar_access;
        (reset_mail, reset_events)
    }
}

fn event_row(a: &Activity, i: usize) -> Option<&timeline::EventRow> {
    a.events.result.as_ref()?.as_ref().ok()?.rows.get(i)
}

pub(super) fn detail_action(hit: Hit) -> bool {
    matches!(hit, Hit::MailPages | Hit::MailPrevious | Hit::MailNext | Hit::MailRetry | Hit::EventRetry | Hit::MailHeading | Hit::EventHeading
        | Hit::ActivityMail(_) | Hit::ActivityEvent(_) | Hit::Related(_) | Hit::CreateRelated(_) | Hit::RetryRead)
}

impl Page {
    pub(super) fn sync_activity(&mut self) {
        let key = self.detail.as_ref().filter(|d| !d.emails.is_empty()).and_then(|d| Some(ActivityKey {
            account: d.account.clone(), contact: d.id.clone(), revision: contacts::card_revision(&d.id)?,
            addrs: timeline::addresses(&d.emails),
        }));
        let exists = |a: &Activity| contacts::card_revision(&a.key.contact) == Some(a.key.revision);
        self.activity_cache.retain(exists);
        if key.as_ref() == self.activity.as_ref().map(|a| &a.key) { return; }

        let next = key.map(|key| {
            self.activity_cache.iter().position(|a| a.key == key)
                .map(|i| self.activity_cache.remove(i)).unwrap_or_else(|| Activity::new(key))
        });
        if let Some(mut previous) = self.activity.take().filter(exists) {
            previous.focus_result = false;
            self.activity_cache.push(previous);
            if self.activity_cache.len() > CACHE_SIZE { self.activity_cache.remove(0); }
        }
        self.activity = next;
        self.activity_event_focus = None;
        self.pressed = None;
        if matches!(self.kb, Kb::Detail(_)) { self.kb = Kb::List; }
        self.maintain_cached_activity();
    }

    /// Refresh grants immediately before using held results, including inactive entries.
    pub fn maintain_cached_activity(&mut self) {
        let client = contacts::client();
        let snapshot = client.map(|c| if c.is_rejected() { Value::Null } else { c.session_snapshot() });
        self.maintain_at(Instant::now(), snapshot.as_ref());
    }

    fn maintain_at(&mut self, now: Instant, session: Option<&Value>) {
        for cached in &mut self.activity_cache { cached.maintain(now, session); }
        if let Some((mail, events)) = self.activity.as_mut().map(|a| a.maintain(now, session)) {
            if mail { self.hold_mail_focus(); }
            if events { self.hold_event_focus(); }
        }
    }

    fn hold_mail_focus(&mut self) {
        self.pressed = None;
        if matches!(self.kb, Kb::Detail(Hit::ActivityMail(_) | Hit::MailNext | Hit::MailPrevious | Hit::MailRetry | Hit::MailPages)) {
            self.kb = Kb::Detail(Hit::MailHeading);
            self.reveal_activity_focus = true;
        }
    }

    fn hold_event_focus(&mut self) {
        self.pressed = None;
        if matches!(self.kb, Kb::Detail(Hit::ActivityEvent(_) | Hit::EventRetry)) {
            self.kb = Kb::Detail(Hit::EventHeading);
            self.reveal_activity_focus = true;
        }
    }

    pub(super) fn focus_activity(&mut self, hit: Hit) {
        self.activity_event_focus = match hit {
            Hit::ActivityEvent(i) => self.activity.as_ref().and_then(|a| event_row(a, i)).map(|r| r.id.clone()),
            _ => None,
        };
        self.kb = Kb::Detail(hit);
    }

    pub(super) fn reset_activity(&mut self) {
        if let Some(a) = self.activity.as_mut() { *a = Activity::new(a.key.clone()); }
        self.activity_cache.clear();
        self.activity_event_focus = None;
        self.pressed = None;
        if matches!(self.kb, Kb::Detail(_)) { self.kb = Kb::List; }
    }

    pub fn evict_activity_for(&mut self, id: &str) {
        self.activity_cache.retain(|a| a.key.contact != id);
        if self.activity.as_ref().is_some_and(|a| a.key.contact == id) {
            self.activity = None;
            self.activity_event_focus = None;
            self.pressed = None;
            if matches!(self.kb, Kb::Detail(_)) { self.kb = Kb::List; }
        }
    }

    pub fn activity_account(&self) -> Option<&str> { self.activity.as_ref().map(|a| a.key.account.as_str()) }

    pub fn mail_wanted(&mut self) -> Option<(Request, timeline::Cursor)> {
        if !matches!(self.mode, Mode::View) { return None; }
        let a = self.activity.as_mut()?;
        if !a.mail_access { return None; }
        Some((a.mail.start(&a.key)?, a.cursor.clone()))
    }

    pub fn events_wanted(&mut self) -> Option<Request> {
        if !matches!(self.mode, Mode::View) { return None; }
        let a = self.activity.as_mut()?;
        a.calendar_access.then(|| a.events.start(&a.key)).flatten()
    }

    pub fn mail_loaded(&mut self, request: &Request, page: Result<timeline::MailPage, timeline::MailError>) {
        if let Some(a) = self.activity.as_mut().filter(|a| a.key == request.key) {
            if a.mail_landed(request, page) && std::mem::take(&mut a.focus_result)
                && self.kb == Kb::Detail(Hit::MailPages)
            {
                let focus = match &a.mail.result {
                    Some(Ok(p)) if !p.rows.is_empty() => Hit::ActivityMail(0),
                    Some(Err(_)) => Hit::MailRetry,
                    _ if !a.previous.is_empty() => Hit::MailPrevious,
                    Some(Ok(p)) if p.next.is_some() => Hit::MailNext,
                    _ => Hit::MailPages,
                };
                self.kb = Kb::Detail(focus);
                self.reveal_activity_focus = true;
            }
        } else if let Some(a) = self.activity_cache.iter_mut().find(|a| a.key == request.key) {
            a.mail_landed(request, page);
        }
    }

    pub fn events_loaded(&mut self, request: &Request, events: Result<timeline::Upcoming, String>) {
        if let Some(a) = self.activity.as_mut().filter(|a| a.key == request.key) {
            if a.events.land(request, events) && self.kb == Kb::Detail(Hit::EventHeading) {
                if let Some(id) = self.activity_event_focus.take() {
                    let row = a.events.result.as_ref().and_then(|r| r.as_ref().ok())
                        .and_then(|e| e.rows.iter().position(|r| r.id == id));
                    if let Some(row) = row { self.focus_activity(Hit::ActivityEvent(row)); }
                    self.reveal_activity_focus = true;
                }
            }
        } else if let Some(a) = self.activity_cache.iter_mut().find(|a| a.key == request.key) {
            a.events.land(request, events);
        }
    }

    pub fn invalidate_events(&mut self, accounts: Option<&HashSet<String>>) {
        for a in &mut self.activity_cache {
            if accounts.is_none_or(|ids| ids.contains(&a.key.account)) { a.events.invalidate(); }
        }
        if let Some(a) = self.activity.as_mut().filter(|a| accounts.is_none_or(|ids| ids.contains(&a.key.account))) {
            a.events.invalidate();
            self.hold_event_focus();
        }
    }

    pub fn invalidate_mail(&mut self, accounts: Option<&HashSet<String>>) {
        for a in &mut self.activity_cache {
            if accounts.is_none_or(|ids| ids.contains(&a.key.account)) { a.invalidate_mail(); }
        }
        if let Some(a) = self.activity.as_mut().filter(|a| accounts.is_none_or(|ids| ids.contains(&a.key.account))) {
            a.invalidate_mail();
            self.hold_mail_focus();
        }
    }

    pub fn activity_push(&mut self, push: Option<&crate::livesync::ActivityPush>) {
        self.maintain_cached_activity();
        self.invalidate_mail(push.map(|p| &p.mail));
        self.invalidate_events(push.map(|p| &p.calendar));
    }

    pub fn event_source(&self, row: &timeline::EventRow) -> Option<ActivityKey> {
        let a = self.activity.as_ref()?;
        let rows = &a.events.result.as_ref()?.as_ref().ok()?.rows;
        rows.contains(row).then(|| a.key.clone())
    }

    pub fn activity_summary(&mut self) -> String {
        self.maintain_cached_activity();
        let Some(a) = &self.activity else { return "No activity".into() };
        let mail = match &a.mail.result {
            Some(Ok(m)) => m.rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>().join(" | "),
            Some(Err(_)) => "Could not load mail".into(),
            None if !a.mail_access => String::new(),
            None => "Loading mail".into(),
        };
        let events = match &a.events.result {
            Some(Ok(ev)) => ev.rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>().join(" | "),
            Some(Err(_)) => "Could not load events".into(),
            None if !a.calendar_access => String::new(),
            None => "Loading events".into(),
        };
        format!("Mail page {} | {mail} | Upcoming events | {events}", a.previous.len() + 1)
    }

    pub fn activity_hit(&self, hit: Hit) -> Option<Rect> {
        self.hits.iter().find(|(h, _)| *h == hit).map(|(_, r)| *r)
    }

    pub(super) fn detail_tab(&mut self, back: bool) -> Act {
        if self.kb == Kb::Detail(Hit::MailPages) && self.activity.as_ref().is_some_and(|a| a.focus_result) {
            return Act::Redraw;
        }
        let hits: Vec<_> = self.hits.iter().filter(|(h, _)| detail_action(*h)).collect();
        let target = match self.kb {
            Kb::Detail(hit) => hits.iter().position(|(h, _)| *h == hit)
                .and_then(|i| if back { i.checked_sub(1) } else { Some(i + 1) })
                .and_then(|i| hits.get(i)),
            Kb::List if !back => hits.first(),
            _ => None,
        };
        let Some(&&(hit, rect)) = target else {
            let from_detail = matches!(self.kb, Kb::Detail(_));
            if from_detail { self.kb = Kb::List; }
            return if from_detail && back { Act::Redraw } else { Act::Unused };
        };
        self.focus_activity(hit);
        self.reveal_detail_rect(rect);
        Act::Redraw
    }

    pub(super) fn reveal_detail_rect(&mut self, rect: Rect) {
        let viewport = self.detail_area;
        let offset = (rect.bottom() - viewport.bottom() + 6.0).max(0.0) + (rect.y - viewport.y - 6.0).min(0.0);
        self.detail_scroll = (self.detail_scroll + offset).clamp(0.0, (self.detail_h - viewport.h).max(0.0));
    }

    pub(super) fn activate_detail(&mut self, hit: Hit, anchor: Rect) -> Act {
        if hit == Hit::RetryRead { return self.retry_saved_read(); }
        if let Hit::Related(i) | Hit::CreateRelated(i) = hit { return self.related_action(i, hit, anchor); }
        self.maintain_cached_activity();
        let Some(a) = self.activity.as_mut() else { return Act::None };
        let mail = a.mail.result.as_ref().and_then(|r| r.as_ref().ok());
        match hit {
            Hit::ActivityMail(i) => return mail.and_then(|p| p.rows.get(i)).cloned().map_or(Act::None, Act::OpenMail),
            Hit::ActivityEvent(i) => return event_row(a, i).filter(|r| self.activity_event_focus.as_ref() == Some(&r.id))
                .cloned().map_or(Act::None, Act::OpenEvent),
            Hit::MailHeading | Hit::EventHeading => return Act::Redraw,
            Hit::MailPages => {
                a.expanded = !a.expanded;
                if !a.expanded && (a.cursor.position != 0 || a.focus_result) {
                    a.cursor = Default::default();
                    a.previous.clear();
                    a.mail = Slot::default();
                    if let Some((at, page)) = a.first_page.clone() {
                        a.mail.result = Some(Ok(page));
                        a.mail.fetched = Some(at);
                    }
                    a.focus_result = false;
                }
            }
            Hit::MailPrevious => {
                if let Some(previous) = a.previous.pop() {
                    a.expanded = true;
                    a.cursor = previous;
                    a.mail = Slot::default();
                    a.focus_result = true;
                    self.kb = Kb::Detail(Hit::MailPages);
                    self.reveal_activity_focus = true;
                }
            }
            Hit::MailNext => {
                if let Some(next) = mail.and_then(|m| m.next.clone()) {
                    a.expanded = true;
                    a.previous.push(std::mem::replace(&mut a.cursor, next));
                    a.mail = Slot::default();
                    a.focus_result = true;
                    self.kb = Kb::Detail(Hit::MailPages);
                    self.reveal_activity_focus = true;
                }
            }
            Hit::MailRetry => {
                if matches!(a.mail.result, Some(Err(timeline::MailError::Changed))) {
                    a.cursor = Default::default();
                    a.previous.clear();
                    a.first_page = None;
                }
                a.expanded = true;
                a.mail = Slot::default();
                a.focus_result = true;
                self.kb = Kb::Detail(Hit::MailPages);
                self.reveal_activity_focus = true;
            }
            Hit::EventRetry => {
                self.kb = Kb::List;
                a.events = Slot::default();
            }
            _ => return Act::None,
        }
        Act::Redraw
    }

    pub(super) fn open_related(&mut self, key: &str, id: &str) -> Act {
        let source = self.detail.as_ref().and_then(|d| contacts::card(&d.id));
        if !source.is_some_and(|s| s["relatedTo"].get(key).is_some()
            && timeline::related_people(&s, key, &contacts::cards()).iter().any(|p| p.id == id)) {
            self.refresh();
            return Act::Say("That related contact is no longer available.".into());
        }
        let hidden = !self.rows.iter().any(|r| r.id == id);
        if hidden {
            // A search, group or category can hide the target; reveal it in the same account.
            self.group = None;
            contacts::set_filter("");
            self.set_query("");
        }
        self.select(id);
        if hidden { Act::ClearSearch } else { Act::Redraw }
    }

    fn related_action(&mut self, i: usize, hit: Hit, anchor: Rect) -> Act {
        let Some((source, key)) = self.detail.as_ref().and_then(|d| Some((contacts::card(&d.id)?, d.lines.get(i)?.value.clone()))) else {
            return Act::None;
        };
        let matches = timeline::related_people(&source, &key, &contacts::cards());
        match matches.as_slice() {
            [person] => self.open_related(&key, &person.id),
            [] if hit == Hit::CreateRelated(i) => {
                let filter = self.filter();
                let Some(editor) = Editor::for_related(&source, filter.strip_prefix("book:"), &key) else {
                    return Act::Say("This contact has no writable address book.".into());
                };
                self.mode = Mode::Edit(Box::new(editor));
                self.kb = Kb::List;
                Act::Redraw
            }
            [] => { self.refresh(); Act::Redraw }
            choices => Act::Menu(anchor, choices.iter().map(|person| {
                let label = if person.details.is_empty() { person.name.clone() }
                    else { format!("{} · {}", person.name, person.details) };
                mi(&label, MenuCmd::OpenRelated { key: key.clone(), id: person.id.clone() })
            }).collect()),
        }
    }

    pub(super) fn draw_activity(&mut self, p: &mut Painter, cols: &Colours, start: Rect, m: &Metrics) -> f32 {
        self.maintain_cached_activity();
        let Some(a) = self.activity.take() else { return start.y };
        let mut y = start.y;
        let page = a.mail.result.as_ref().and_then(|r| r.as_ref().ok());
        let rows = page.map(|m| m.rows.as_slice()).unwrap_or_default();
        let status = match &a.mail.result {
            None if !a.mail_access => Some(("No matching mail.", None)),
            None => Some(("Loading mail…", None)),
            Some(Err(timeline::MailError::Changed)) => Some(("Mail has changed.", Some(("Reload", Hit::MailRetry)))),
            Some(Err(timeline::MailError::Request)) => Some(("Could not load mail.", Some(("Retry", Hit::MailRetry)))),
            Some(Ok(m)) if m.rows.is_empty() && m.next.is_some() => Some(("No matching mail on this page.", None)),
            Some(Ok(m)) if m.rows.is_empty() && !a.previous.is_empty() => Some(("No more matching mail.", None)),
            Some(Ok(m)) if m.rows.is_empty() => Some(("No matching mail.", None)),
            _ => None,
        };
        let footer = a.expanded || (rows.is_empty() && page.is_some_and(|p| p.next.is_some()));
        let count = rows.len() + usize::from(status.is_some()) + usize::from(footer);
        let card = Rect::new(start.x, y, start.w, CARD_HEAD + count as f32 * 36.0);
        Self::activity_frame(p, cols, card, "Recent mail", m);
        self.hits.push((Hit::MailHeading, Rect::new(card.x + 8.0, card.y + 4.0, 100.0, CARD_HEAD - 8.0)));
        if a.expanded || (!rows.is_empty() && page.is_some_and(|p| p.next.is_some())) {
            let label = if a.expanded { "Show less" } else { "Show all" };
            let width = p.measure(Face::Ui, m.text_small, label) + 12.0;
            self.detail_link(p, &cols.pal, Rect::new(card.right() - width - 8.0, y + 4.0, width, CARD_HEAD - 8.0), label, Hit::MailPages, m.text_small);
        }
        y += CARD_HEAD;
        for (i, row) in rows.iter().enumerate() {
            self.activity_row(p, &cols.pal, Rect::new(card.x, y, card.w, 36.0), (&row.title, &row.date, glyph::MAIL), Hit::ActivityMail(i));
            y += 36.0;
        }
        if let Some((label, action)) = status {
            self.activity_status(p, &cols.pal, Rect::new(card.x, y, card.w, 36.0), label, action, m);
            y += 36.0;
        }
        if footer {
            let r = Rect::new(card.x, y, card.w, 36.0);
            p.fill(Rect::new(r.x, r.y, r.w, 1.0), cols.pal.line);
            let controls = [
                ("Previous", Hit::MailPrevious, !a.previous.is_empty() && a.mail.result.is_some()),
                ("Next", Hit::MailNext, page.is_some_and(|p| p.next.is_some())),
            ].map(|(label, hit, show)| (label, hit, show, p.measure(Face::Ui, m.text_small, label) + 16.0));
            let left = r.right() - 8.0 - controls.iter().map(|(_, _, _, w)| w).sum::<f32>();
            let mut x = left;
            for (label, hit, show, w) in controls {
                if show { self.detail_link(p, &cols.pal, Rect::new(x, y + 3.0, w, 30.0), label, hit, m.text_small); }
                x += w;
            }
            p.text(Face::Ui, m.text_small, r.x + 14.0, r.cy(), &format!("Page {}", a.previous.len() + 1), cols.pal.muted, (left - r.x - 14.0).max(0.0));
        }
        y = card.bottom() + 12.0;

        let rows = a.events.result.as_ref().and_then(|r| r.as_ref().ok()).map(|e| e.rows.as_slice()).unwrap_or_default();
        let status = match &a.events.result {
            None if !a.calendar_access => Some(("No upcoming events.", None)),
            None => Some(("Loading events…", None)),
            Some(Err(_)) => Some(("Could not load events.", Some(("Retry", Hit::EventRetry)))),
            Some(Ok(e)) if e.limited => Some(("Showing matches from the first 500 events.", None)),
            Some(Ok(e)) if e.rows.is_empty() => Some(("No upcoming events.", None)),
            _ => None,
        };
        let card = Rect::new(start.x, y, start.w, CARD_HEAD + (rows.len() + usize::from(status.is_some())) as f32 * 36.0);
        Self::activity_frame(p, cols, card, "Upcoming events", m);
        self.hits.push((Hit::EventHeading, Rect::new(card.x + 8.0, card.y + 4.0, 130.0, CARD_HEAD - 8.0)));
        y += CARD_HEAD;
        for (i, row) in rows.iter().enumerate() {
            self.activity_row(p, &cols.pal, Rect::new(card.x, y, card.w, 36.0), (&row.title, &row.date, icons::CALENDAR), Hit::ActivityEvent(i));
            y += 36.0;
        }
        if let Some((label, action)) = status {
            self.activity_status(p, &cols.pal, Rect::new(card.x, y, card.w, 36.0), label, action, m);
        }
        self.activity = Some(a);
        card.bottom() + 12.0
    }

    fn activity_frame(p: &mut Painter, cols: &Colours, r: Rect, title: &str, m: &Metrics) {
        p.frame(r, 8.0, cols.card_fill(), cols.pal.line);
        p.text(Face::Semibold, m.text, r.x + 14.0, r.y + CARD_HEAD / 2.0, title, cols.pal.text, r.w - 100.0);
    }

    fn activity_row(&mut self, p: &mut Painter, pal: &Palette, r: Rect, (title, date, icon): (&str, &str, &'static str), hit: Hit) {
        if self.hover == Some(hit) { p.rbox(r.inset(2.0), 5.0, pal.on); }
        p.fill(Rect::new(r.x, r.y, r.w, 1.0), pal.line);
        let mut grid = Self::contact_grid().with_columns(20.0, 4.0).with_overflow(propgrid::Overflow::Ellipsis);
        let row = grid.row("", title);
        let grid = grid.with_lead_icon(row, icon).with_note(row, date);
        let layout = propgrid::measure(p, pal, &grid, r.x + 14.0, r.y + 9.0, r.w - 28.0);
        propgrid::draw(p, pal, &grid, &layout, false);
        self.hits.push((hit, r));
    }

    fn activity_status(&mut self, p: &mut Painter, pal: &Palette, r: Rect, label: &str, action: Option<(&str, Hit)>, m: &Metrics) {
        p.fill(Rect::new(r.x, r.y, r.w, 1.0), pal.line);
        let mut right = r.right() - 14.0;
        if let Some((action, hit)) = action {
            let w = p.measure(Face::Ui, m.text_small, action) + 12.0;
            right -= w;
            self.detail_link(p, pal, Rect::new(right, r.y + 3.0, w, 30.0), action, hit, m.text_small);
        }
        p.text(Face::Ui, m.text_small, r.x + 14.0, r.cy(), label, pal.muted, right - r.x - 14.0);
    }

    pub(super) fn detail_link(&mut self, p: &mut Painter, pal: &Palette, r: Rect, label: &str, hit: Hit, size: f32) {
        p.text_right(Face::Ui, size, r.right() - 6.0, r.cy(), label, if self.hover == Some(hit) { pal.text } else { pal.accent });
        self.hits.push((hit, r));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page() -> Page {
        contacts::set_client(None);
        contacts::set_filter("");
        contacts::search("");
        let card = |account: &str, id: &str| json!({
            "_acc":account, "id":id, "name":{"full":id}, "emails":{"e":{"address":"bob@example.test"}}
        });
        contacts::install(vec![], vec![card("account-a", "a"), card("account-b", "b")]);
        let mut page = Page::new();
        page.refresh();
        page.select("a");
        page
    }

    fn mail(title: &str, next: bool) -> timeline::MailPage {
        timeline::MailPage {
            rows: vec![timeline::MailRow {account:"account-a".into(), id:title.into(), title:title.into(), date:String::new()}],
            next: next.then(|| timeline::Cursor::demo(5)),
        }
    }

    fn draw(page: &mut Page) {
        let mut bitmap = mdshared_text::Bitmap::new(1280, 800);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        page.draw(&mut Painter::new(&mut bitmap, &mut gfx, 1.0), &Colours::new(false),
            Rect::new(0.0, 0.0, 240.0, 800.0), Rect::new(240.0, 0.0, 1040.0, 800.0), &Metrics::DEFAULT, true, false);
    }

    fn start_second_page(page: &mut Page) -> Request {
        let (first, _) = page.mail_wanted().unwrap();
        page.mail_loaded(&first, Ok(mail("Newest", true)));
        page.activate_detail(Hit::MailPages, Rect::default());
        draw(page);
        page.kb = Kb::Detail(Hit::MailNext);
        assert_eq!(page.key(&KeyName::Enter, Mods::default(), None), Act::Redraw);
        let (next, cursor) = page.mail_wanted().unwrap();
        assert_eq!(cursor.position, 5);
        next
    }

    #[test]
    fn show_less_cancels_the_second_page_and_ignores_its_late_result() {
        let mut p = page();
        let next = start_second_page(&mut p);
        p.activate_detail(Hit::MailPages, Rect::default());
        assert!(!next.current());
        p.mail_loaded(&next, Ok(mail("Older", false)));
        assert!(p.activity_summary().contains("Mail page 1 | Newest"));
        assert!(p.mail_wanted().is_none());
    }

    #[test]
    fn keyboard_paging_uses_the_header_then_focuses_the_first_result() {
        let mut p = page();
        let next = start_second_page(&mut p);
        draw(&mut p);
        assert!(!p.hits.iter().any(|(h, _)| *h == Hit::MailNext));
        assert!(p.activity_hit(Hit::MailPages).is_some());
        assert_eq!(p.key(&KeyName::Tab, Mods::default(), None), Act::Redraw);
        assert_eq!(p.kb, Kb::Detail(Hit::MailPages));
        p.mail_loaded(&next, Ok(mail("Older", false)));
        draw(&mut p);
        assert_eq!(p.kb, Kb::Detail(Hit::ActivityMail(0)));
        assert_eq!(p.key(&KeyName::Enter, Mods::default(), None), Act::OpenMail(mail("Older", false).rows.remove(0)));
    }

    #[test]
    fn a_pending_contact_does_not_block_another_and_returning_reuses_its_result() {
        let mut p = page();
        let (a1, _) = p.mail_wanted().unwrap();
        p.select("b");
        let (b1, _) = p.mail_wanted().unwrap();
        assert_eq!(b1.key.account, "account-b");
        p.mail_loaded(&a1, Ok(mail("First contact", false)));
        assert!(p.activity_summary().contains("Loading mail"));
        p.select("a");
        assert!(p.mail_wanted().is_none());
        assert!(p.activity_summary().contains("First contact"));
        assert!(b1.current());
        p.mail_loaded(&b1, Ok(mail("Second contact", false)));
        *p.activity_cache[0].mail.fetched.as_mut().unwrap() -= CACHE_AGE;
        p.select("b");
        assert!(p.mail_wanted().is_some());
    }

    #[test]
    fn calendar_push_invalidates_only_its_account_in_active_and_cached_activity() {
        let mut p = page();
        let first = p.events_wanted().unwrap();
        p.select("b");
        let second = p.events_wanted().unwrap();
        let changed = crate::livesync::activity_push_accounts(&json!({"changed":{
            "account-a":{"CalendarEvent":"2"},"account-b":{"Email":"9"}
        }}));
        p.invalidate_events(Some(&changed.calendar));
        assert!(first.current());
        assert!(second.current());
        assert!(p.events_wanted().is_none());
        p.select("a");
        assert!(p.events_wanted().is_none());
        p.events_loaded(&first, Ok(timeline::Upcoming::default()));
        assert!(p.events_wanted().is_some());
    }

    #[test]
    fn create_for_an_unresolved_uuid_keeps_the_uid_and_offers_only_writable_source_books() {
        let mut c = crate::jmap::Client::fake("https://mail.example.test", "A", &[contacts::CAP], |_| panic!("editor is local"));
        c.session["primaryAccounts"][contacts::CAP] = json!("A");
        c.set_live_session(json!({"accounts":{"A":{"isReadOnly":false},"B":{"isReadOnly":false},"C":{"isReadOnly":true}}}));
        contacts::set_client(Some(Arc::new(c)));
        let books = vec![
            json!({"id":"B~read","_acc":"B","isDefault":true,"myRights":{"mayWrite":false}}),
            json!({"id":"B~write","_acc":"B","myRights":{"mayWrite":true}}),
            json!({"id":"B~unknown","_acc":"B"}),
            json!({"id":"other","_acc":"A","myRights":{"mayWrite":true}}),
        ];
        contacts::install(books, vec![]);
        let source = json!({"_acc":"B","addressBookIds":{"B~read":true,"B~write":true,"B~unknown":true,"other":true}});
        let uuid = "urn:uuid:1327aef3-ff69-4bc3-9794-f3d132d12372";
        let mut editor = Editor::for_related(&source, Some("B~read"), uuid).unwrap();
        assert_eq!(editor.book.as_deref(), Some("B~write"));
        assert_eq!(editor.books.iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["B~write"]);
        editor.prefill("Recovered person", "");
        assert_eq!(editor.collect().unwrap().0.referenced_uid.as_deref(), Some(uuid));
        assert!(Editor::for_related(&json!({"_acc":"B","addressBookIds":{"B~read":true}}), None, uuid).is_none());
    }

    #[test]
    fn revoking_mail_access_hides_cached_subjects_and_cancels_other_requests_for_the_account() {
        let mut p = page();
        let c = Arc::new(crate::jmap::Client::fake("https://mail.example.test", "account-a", &[contacts::CAP, timeline::MAIL], |_| panic!("view does not perform requests")));
        let access = json!({"accounts":{
            "account-a":{"accountCapabilities":{(contacts::CAP):{},(timeline::MAIL):{}}},
            "account-b":{"accountCapabilities":{(contacts::CAP):{},(timeline::MAIL):{}}}
        }});
        c.set_live_session(access.clone());
        contacts::set_client(Some(c.clone()));
        let (first, _) = p.mail_wanted().unwrap();
        p.mail_loaded(&first, Ok(mail("Private subject", true)));
        p.select("b");
        let (pending, _) = p.mail_wanted().unwrap();
        let mut revoked = access;
        for id in ["account-a", "account-b"] {
            revoked["accounts"][id]["accountCapabilities"].as_object_mut().unwrap().remove(timeline::MAIL);
        }
        c.set_live_session(revoked);
        draw(&mut p);
        assert!(!pending.current());
        assert!(p.mail_wanted().is_none());
        p.select("a");
        draw(&mut p);
        assert!(p.activity_hit(Hit::ActivityMail(0)).is_none());
        assert!(!p.activity_summary().contains("Private subject"));
    }

    #[test]
    fn mail_cache_expires_at_fetch_time_and_mail_push_is_account_scoped() {
        let mut p = page();
        let (first, _) = p.mail_wanted().unwrap();
        p.mail_loaded(&first, Ok(mail("Cached", true)));
        let fetched = p.activity.as_ref().unwrap().mail.fetched.unwrap();
        for _ in 0..2 { p.select("b"); p.select("a"); }
        assert_eq!(p.activity.as_ref().unwrap().mail.fetched, Some(fetched));
        p.maintain_at(fetched + CACHE_AGE, None);
        let (a, cursor) = p.mail_wanted().unwrap();
        assert_eq!(cursor.position, 0);
        p.select("b");
        let (b, _) = p.mail_wanted().unwrap();
        let push = crate::livesync::activity_push_accounts(&json!({"changed":{"account-a":{"Email":"2"},"account-b":{"ContactCard":"1"}}}));
        p.activity_push(Some(&push));
        assert!(a.current());
        assert!(b.current());
        p.select("a");
        assert!(p.mail_wanted().is_none());
        p.mail_loaded(&a, Ok(mail("Superseded", false)));
        assert!(!p.activity_summary().contains("Superseded"));
        assert!(p.mail_wanted().is_some());
    }

    #[test]
    fn a_push_burst_queues_one_refresh_per_activity_type() {
        let mut p = page();
        let (mail_request, _) = p.mail_wanted().unwrap();
        let events_request = p.events_wanted().unwrap();
        let affected = HashSet::from(["account-a".into()]);
        for _ in 0..12 {
            p.invalidate_mail(Some(&affected));
            p.invalidate_events(Some(&affected));
            assert!(mail_request.current() && events_request.current());
            assert!(p.mail_wanted().is_none() && p.events_wanted().is_none());
        }
        p.mail_loaded(&mail_request, Ok(mail("Superseded", false)));
        p.events_loaded(&events_request, Ok(timeline::Upcoming::default()));
        let (mail_refresh, cursor) = p.mail_wanted().unwrap();
        let events_refresh = p.events_wanted().unwrap();
        assert_eq!(cursor.position, 0);
        p.mail_loaded(&mail_refresh, Ok(mail("Refreshed", false)));
        p.events_loaded(&events_refresh, Ok(timeline::Upcoming::default()));
        assert!(p.activity_summary().contains("Refreshed"));
        assert!(p.mail_wanted().is_none() && p.events_wanted().is_none());
    }

    #[test]
    fn failed_saved_read_keeps_the_card_locked_and_retry_installs_the_fresh_card() {
        let mut p = page();
        let (before, _) = p.mail_wanted().unwrap();
        p.await_saved_read("a");
        assert!(!before.current());
        let [(id, generation)] = p.start_saved_reads().try_into().unwrap();
        assert_eq!(id, "a");
        p.refresh();
        p.start_edit();
        assert!(!p.editing());
        assert!(p.mail_wanted().is_none() && p.events_wanted().is_none());
        p.finish_saved_read("a", generation, Err("Connection lost".into()));
        assert!(matches!(p.saved_reads.get("a"), Some(SavedRead::Failed(_, e)) if e == "Connection lost"));
        draw(&mut p);
        assert!(p.activity_hit(Hit::RetryRead).is_some());
        p.start_edit();
        assert!(!p.editing() && p.detail.is_none());
        assert!(p.mail_wanted().is_none());

        assert_eq!(p.key(&KeyName::Tab, Mods::default(), None), Act::Redraw);
        assert_eq!(p.key(&KeyName::Enter, Mods::default(), None), Act::RetryRead);
        let [(id, generation)] = p.start_saved_reads().try_into().unwrap();
        assert_eq!(id, "a");
        let mut card = contacts::card("a").unwrap();
        card["emails"]["e"]["address"] = json!("new@example.test");
        p.finish_saved_read("a", generation, Ok(Some(card)));
        let (after, _) = p.mail_wanted().unwrap();
        assert_eq!(after.key.addrs, BTreeSet::from(["new@example.test".into()]));
        p.start_edit();
        assert!(p.editing());
        p.close_editor();
        p.await_saved_read("a");
        assert!(!after.current());
        assert!(p.mail_wanted().is_none());
        let [(id, generation)] = p.start_saved_reads().try_into().unwrap();
        assert_eq!(id, "a");
        p.finish_saved_read("a", generation, Ok(None));
        assert_eq!(p.activity_account(), Some("account-b"));
    }

    #[test]
    fn bulk_contacts_reads_unlock_the_card_and_win_over_older_targeted_results() {
        let mut p = page();
        let (early, stale) = (contacts::begin_refresh(), contacts::cards());
        p.await_saved_read("a");
        let installed = contacts::install_bulk(vec![], stale.clone(), early);
        p.confirm_bulk_read(early, &installed);
        p.refresh();
        p.start_edit();
        assert!(!p.editing(), "a bulk read started before the write cannot unlock the card");

        let [(id, targeted)] = p.start_saved_reads().try_into().unwrap();
        assert_eq!(id, "a");
        let mut fresh = stale.clone();
        fresh.iter_mut().find(|c| c["id"] == "a").unwrap()["emails"]["e"]["address"] = json!("new@example.test");
        let bulk = contacts::begin_refresh();
        let installed = contacts::install_bulk(vec![], fresh, bulk);
        p.confirm_bulk_read(bulk, &installed);
        p.refresh();
        p.start_edit();
        assert!(p.editing());
        p.close_editor();

        assert!(!p.finish_saved_read("a", targeted, Ok(stale.iter().find(|c| c["id"] == "a").cloned())));
        assert!(contacts::install_bulk(vec![], stale, early).is_empty());
        assert_eq!(contacts::card("a").unwrap()["emails"]["e"]["address"], "new@example.test");
        let (next, _) = p.mail_wanted().unwrap();
        assert_eq!(next.key.addrs, BTreeSet::from(["new@example.test".into()]));
    }

    #[test]
    fn card_revisions_evict_cached_results_and_pending_work_even_with_the_same_address() {
        let mut p = page();
        let a = start_second_page(&mut p);
        p.select("b");
        let (b, _) = p.mail_wanted().unwrap();
        let mut cards = contacts::cards();
        cards.iter_mut().find(|c| c["id"] == "a").unwrap()["name"]["full"] = json!("Renamed");
        contacts::install(vec![], cards.clone());
        p.refresh();
        assert!(!a.current());
        assert!(b.current());
        p.select("a");
        let (new, cursor) = p.mail_wanted().unwrap();
        assert_eq!(cursor.position, 0);
        cards.retain(|c| c["id"] != "a");
        contacts::install(vec![], cards);
        p.refresh();
        assert!(!new.current());
        assert!(p.activity_cache.iter().all(|a| a.key.contact != "a"));
    }

    #[test]
    fn event_focus_survives_a_reorder_and_has_a_heading_fallback_when_removed() {
        let mut p = page();
        let event = |id: &str| timeline::EventRow {
            account: "account-a".into(), id: id.into(), title: id.into(), date: String::new(),
            day: chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
        };
        let upcoming = |ids: &[&str]| timeline::Upcoming {rows:ids.iter().map(|i| event(i)).collect(),limited:false};
        let start = p.events_wanted().unwrap();
        p.events_loaded(&start, Ok(upcoming(&["first", "selected"])));
        p.focus_activity(Hit::ActivityEvent(1));
        p.invalidate_events(None);
        draw(&mut p);
        assert_eq!(p.kb, Kb::Detail(Hit::EventHeading));
        assert!(p.activity_hit(Hit::EventHeading).is_some());
        let moved = p.events_wanted().unwrap();
        p.events_loaded(&moved, Ok(upcoming(&["selected", "first"])));
        assert_eq!(p.kb, Kb::Detail(Hit::ActivityEvent(0)));
        assert_eq!(p.activate_detail(Hit::ActivityEvent(0), Rect::default()), Act::OpenEvent(event("selected")));
        p.invalidate_events(None);
        let removed = p.events_wanted().unwrap();
        p.events_loaded(&removed, Ok(upcoming(&["first"])));
        assert_eq!(p.kb, Kb::Detail(Hit::EventHeading));
        assert_eq!(p.activate_detail(Hit::EventHeading, Rect::default()), Act::Redraw);
    }
}
