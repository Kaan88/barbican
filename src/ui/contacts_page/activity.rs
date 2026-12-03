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
}

impl<T> Default for Slot<T> {
    fn default() -> Self { Self { result: None, ticket: None } }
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
        self.result = Some(result);
        true
    }
}

pub(super) struct Activity {
    key: ActivityKey,
    cursor: timeline::Cursor,
    previous: Vec<timeline::Cursor>,
    expanded: bool,
    focus_result: bool,
    first_page: Option<timeline::MailPage>,
    mail: Slot<Result<timeline::MailPage, timeline::MailError>>,
    events: Slot<Result<timeline::Upcoming, String>>,
}

impl Activity {
    fn new(key: ActivityKey) -> Self {
        Self {
            key, cursor: Default::default(), previous: vec![], expanded: false, focus_result: false,
            first_page: None, mail: Slot::default(), events: Slot::default(),
        }
    }

    fn mail_landed(&mut self, request: &Request, page: Result<timeline::MailPage, timeline::MailError>) -> bool {
        if !self.mail.land(request, page) { return false; }
        if self.cursor.position == 0 {
            self.first_page = self.mail.result.as_ref().and_then(|p| p.as_ref().ok()).cloned();
        }
        true
    }
}

pub(super) fn detail_action(hit: Hit) -> bool {
    matches!(hit, Hit::MailPages | Hit::MailPrevious | Hit::MailNext | Hit::MailRetry | Hit::EventRetry
        | Hit::ActivityMail(_) | Hit::ActivityEvent(_) | Hit::Related(_) | Hit::CreateRelated(_))
}

impl Page {
    pub(super) fn sync_activity(&mut self) {
        let key = self.detail.as_ref().filter(|d| !d.emails.is_empty()).map(|d| ActivityKey {
            account: d.account.clone(), contact: d.id.clone(), addrs: timeline::addresses(&d.emails),
        });
        if key.as_ref() == self.activity.as_ref().map(|a| &a.key) { return; }

        let now = Instant::now();
        self.activity_cache.retain(|(at, _)| now.saturating_duration_since(*at) < CACHE_AGE);
        let next = key.map(|key| {
            self.activity_cache.iter().position(|(_, a)| a.key == key)
                .map(|i| self.activity_cache.remove(i).1).unwrap_or_else(|| Activity::new(key))
        });
        if let Some(mut previous) = self.activity.take() {
            previous.focus_result = false;
            self.activity_cache.push((now, previous));
            if self.activity_cache.len() > CACHE_SIZE { self.activity_cache.remove(0); }
        }
        self.activity = next;
        self.pressed = None;
        if matches!(self.kb, Kb::Detail(_)) { self.kb = Kb::List; }
    }

    pub(super) fn reset_activity(&mut self) {
        if let Some(a) = self.activity.as_mut() { *a = Activity::new(a.key.clone()); }
        self.activity_cache.clear();
        self.pressed = None;
        if matches!(self.kb, Kb::Detail(_)) { self.kb = Kb::List; }
    }

    pub fn mail_wanted(&mut self) -> Option<(Request, timeline::Cursor)> {
        if !matches!(self.mode, Mode::View) { return None; }
        let a = self.activity.as_mut()?;
        Some((a.mail.start(&a.key)?, a.cursor.clone()))
    }

    pub fn events_wanted(&mut self) -> Option<Request> {
        if !matches!(self.mode, Mode::View) { return None; }
        let a = self.activity.as_mut()?;
        a.events.start(&a.key)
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
        } else if let Some((_, a)) = self.activity_cache.iter_mut().find(|(_, a)| a.key == request.key) {
            a.mail_landed(request, page);
        }
    }

    pub fn events_loaded(&mut self, request: &Request, events: Result<timeline::Upcoming, String>) {
        let activity = self.activity.as_mut().filter(|a| a.key == request.key)
            .or_else(|| self.activity_cache.iter_mut().find(|(_, a)| a.key == request.key).map(|(_, a)| a));
        if let Some(a) = activity { a.events.land(request, events); }
    }

    pub fn invalidate_events(&mut self, accounts: Option<&HashSet<String>>) {
        for a in self.activity.iter_mut().chain(self.activity_cache.iter_mut().map(|(_, a)| a)) {
            if accounts.is_none_or(|ids| ids.contains(&a.key.account)) { a.events = Slot::default(); }
        }
    }

    pub fn event_source(&self, row: &timeline::EventRow) -> Option<ActivityKey> {
        let a = self.activity.as_ref()?;
        let rows = &a.events.result.as_ref()?.as_ref().ok()?.rows;
        rows.contains(row).then(|| a.key.clone())
    }

    pub fn activity_summary(&self) -> String {
        let Some(a) = &self.activity else { return "No activity".into() };
        let mail = match &a.mail.result {
            Some(Ok(m)) => m.rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>().join(" | "),
            Some(Err(_)) => "Could not load mail".into(),
            None => "Loading mail".into(),
        };
        let events = match &a.events.result {
            Some(Ok(ev)) => ev.rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>().join(" | "),
            Some(Err(_)) => "Could not load events".into(),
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
        self.kb = Kb::Detail(hit);
        self.reveal_detail_rect(rect);
        Act::Redraw
    }

    pub(super) fn reveal_detail_rect(&mut self, rect: Rect) {
        let viewport = self.detail_area;
        let offset = (rect.bottom() - viewport.bottom() + 6.0).max(0.0) + (rect.y - viewport.y - 6.0).min(0.0);
        self.detail_scroll = (self.detail_scroll + offset).clamp(0.0, (self.detail_h - viewport.h).max(0.0));
    }

    pub(super) fn activate_detail(&mut self, hit: Hit, anchor: Rect) -> Act {
        if let Hit::Related(i) | Hit::CreateRelated(i) = hit { return self.related_action(i, hit, anchor); }
        let Some(a) = self.activity.as_mut() else { return Act::None };
        let mail = a.mail.result.as_ref().and_then(|r| r.as_ref().ok());
        match hit {
            Hit::ActivityMail(i) => return mail.and_then(|p| p.rows.get(i)).cloned().map_or(Act::None, Act::OpenMail),
            Hit::ActivityEvent(i) => return a.events.result.as_ref().and_then(|r| r.as_ref().ok()).and_then(|p| p.rows.get(i))
                .cloned().map_or(Act::None, Act::OpenEvent),
            Hit::MailPages => {
                a.expanded = !a.expanded;
                if !a.expanded && (a.cursor.position != 0 || a.focus_result) {
                    a.cursor = Default::default();
                    a.previous.clear();
                    a.mail = Slot::default();
                    a.mail.result = a.first_page.clone().map(Ok);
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
        let Some(a) = self.activity.take() else { return start.y };
        let mut y = start.y;
        let page = a.mail.result.as_ref().and_then(|r| r.as_ref().ok());
        let rows = page.map(|m| m.rows.as_slice()).unwrap_or_default();
        let status = match &a.mail.result {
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
            None => Some(("Loading events…", None)),
            Some(Err(_)) => Some(("Could not load events.", Some(("Retry", Hit::EventRetry)))),
            Some(Ok(e)) if e.limited => Some(("Showing matches from the first 500 events.", None)),
            Some(Ok(e)) if e.rows.is_empty() => Some(("No upcoming events.", None)),
            _ => None,
        };
        let card = Rect::new(start.x, y, start.w, CARD_HEAD + (rows.len() + usize::from(status.is_some())) as f32 * 36.0);
        Self::activity_frame(p, cols, card, "Upcoming events", m);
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
        p.activity_cache[0].0 -= CACHE_AGE;
        p.select("b");
        assert!(!b1.current());
        assert!(p.mail_wanted().is_some());
    }

    #[test]
    fn calendar_push_invalidates_only_its_account_in_active_and_cached_activity() {
        let mut p = page();
        let first = p.events_wanted().unwrap();
        p.select("b");
        let second = p.events_wanted().unwrap();
        let changed = crate::livesync::calendar_push_accounts(&json!({"changed":{
            "account-a":{"CalendarEvent":"2"},"account-b":{"Email":"9"}
        }}));
        p.invalidate_events(Some(&changed));
        assert!(!first.current());
        assert!(second.current());
        assert!(p.events_wanted().is_none());
        p.select("a");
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
}
