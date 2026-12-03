use super::*;
use std::collections::BTreeSet;

pub(super) struct Activity {
    addrs: BTreeSet<String>,
    cursor: timeline::Cursor,
    previous: Vec<timeline::Cursor>,
    expanded: bool,
    mail_pending: bool,
    events_pending: bool,
    mail: Option<Result<timeline::MailPage, timeline::MailError>>,
    events: Option<Result<timeline::Upcoming, String>>,
}

pub(super) fn detail_action(hit: Hit) -> bool {
    matches!(hit, Hit::MailPages | Hit::MailPrevious | Hit::MailNext | Hit::MailRetry | Hit::EventRetry
        | Hit::ActivityMail(_) | Hit::ActivityEvent(_) | Hit::Related(_) | Hit::CreateRelated(_))
}

impl Page {
    pub(super) fn reset_activity(&mut self) {
        self.activity_generation = self.activity_generation.wrapping_add(1);
        self.activity = self.detail.as_ref().filter(|d| !d.emails.is_empty()).map(|d| Activity {
            addrs: timeline::addresses(&d.emails),
            cursor: Default::default(),
            previous: vec![],
            expanded: false,
            mail_pending: true,
            events_pending: true,
            mail: None,
            events: None,
        });
        self.pressed = None;
        if matches!(self.kb, Kb::Detail(_)) { self.kb = Kb::List; }
    }

    pub fn mail_wanted(&mut self) -> Option<(u64, BTreeSet<String>, timeline::Cursor)> {
        if !matches!(self.mode, Mode::View) { return None; }
        let a = self.activity.as_mut()?;
        std::mem::take(&mut a.mail_pending).then(|| (self.activity_generation, a.addrs.clone(), a.cursor.clone()))
    }

    pub fn events_wanted(&mut self) -> Option<(u64, BTreeSet<String>)> {
        if !matches!(self.mode, Mode::View) { return None; }
        let a = self.activity.as_mut()?;
        std::mem::take(&mut a.events_pending).then(|| (self.activity_generation, a.addrs.clone()))
    }

    pub fn mail_loaded(&mut self, generation: u64, page: Result<timeline::MailPage, timeline::MailError>) {
        if generation == self.activity_generation {
            if let Some(a) = self.activity.as_mut() { a.mail = Some(page); }
        }
    }

    pub fn events_loaded(&mut self, generation: u64, events: Result<timeline::Upcoming, String>) {
        if generation == self.activity_generation {
            if let Some(a) = self.activity.as_mut() { a.events = Some(events); }
        }
    }

    pub fn activity_summary(&self) -> String {
        let Some(a) = &self.activity else { return "No activity".into() };
        let mail = match &a.mail {
            Some(Ok(m)) => m.rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>().join(" | "),
            Some(Err(_)) => "Could not load mail".into(),
            None => "Loading mail".into(),
        };
        let events = match &a.events {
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
        let viewport = self.detail_area;
        let offset = (rect.bottom() - viewport.bottom() + 6.0).max(0.0) + (rect.y - viewport.y - 6.0).min(0.0);
        self.detail_scroll = (self.detail_scroll + offset).clamp(0.0, (self.detail_h - viewport.h).max(0.0));
        Act::Redraw
    }

    pub(super) fn activate_detail(&mut self, hit: Hit, anchor: Rect) -> Act {
        if let Hit::Related(i) | Hit::CreateRelated(i) = hit { return self.related_action(i, hit, anchor); }
        let Some(a) = self.activity.as_mut() else { return Act::None };
        let mail = a.mail.as_ref().and_then(|r| r.as_ref().ok());
        match hit {
            Hit::ActivityMail(i) => return mail.and_then(|p| p.rows.get(i)).cloned().map_or(Act::None, Act::OpenMail),
            Hit::ActivityEvent(i) => return a.events.as_ref().and_then(|r| r.as_ref().ok()).and_then(|p| p.rows.get(i))
                .cloned().map_or(Act::None, Act::OpenEvent),
            Hit::MailPages => {
                a.expanded = !a.expanded;
                if !a.expanded && !a.previous.is_empty() {
                    a.cursor = Default::default();
                    a.previous.clear();
                    a.mail = None;
                    a.mail_pending = true;
                }
            }
            Hit::MailPrevious => {
                if let Some(previous) = a.previous.pop() {
                    a.cursor = previous;
                    a.mail = None;
                    a.mail_pending = true;
                }
            }
            Hit::MailNext => {
                if let Some(next) = mail.and_then(|m| m.next.clone()) {
                    a.previous.push(std::mem::replace(&mut a.cursor, next));
                    a.mail = None;
                    a.mail_pending = true;
                }
            }
            Hit::MailRetry => {
                if matches!(a.mail, Some(Err(timeline::MailError::Changed))) {
                    a.cursor = Default::default();
                    a.previous.clear();
                }
                a.mail = None;
                a.mail_pending = true;
            }
            Hit::EventRetry => {
                a.events = None;
                a.events_pending = true;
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
                let name = key.trim();
                let lowered = name.to_ascii_lowercase();
                let (name, email) = if lowered.starts_with("mailto:") { ("", name[7..].trim()) }
                    else if name.contains(':') { ("", "") }
                    else if name.contains('@') { ("", name) }
                    else { (name, "") };
                let books = &source["addressBookIds"];
                let filter = self.filter();
                let mut books = books.as_object().into_iter().flatten()
                    .filter(|(id, on)| **on == true && contacts::book(id).is_some()).map(|(id, _)| id);
                let book = books.clone().find(|id| filter.strip_prefix("book:") == Some(id.as_str()))
                    .or_else(|| books.next()).cloned();
                self.start_new_for(name, email);
                if let Mode::Edit(ed) = &mut self.mode { if book.is_some() { ed.book = book; } }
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
        let page = a.mail.as_ref().and_then(|r| r.as_ref().ok());
        let rows = page.map(|m| m.rows.as_slice()).unwrap_or_default();
        let status = match &a.mail {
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
                ("Previous", Hit::MailPrevious, !a.previous.is_empty() && a.mail.is_some()),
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

        let rows = a.events.as_ref().and_then(|r| r.as_ref().ok()).map(|e| e.rows.as_slice()).unwrap_or_default();
        let status = match &a.events {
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
