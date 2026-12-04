//! Event-backed transcript. Row indices stay stable for pending replies and selection.
use super::*;

pub(super) const GAP: f32 = 12.0;

pub(super) type ReplyTarget = tools::mail::DraftTarget;

pub(super) enum Row {
    User { text: String, passage: String },
    Answer { text: String, reply: Option<ReplyTarget> },
    Step { call: ai::ToolCall, result: tools::Outcome, expanded: bool, undo_status: Option<String> },
    MailTransfer { change: tools::mail::MailChange, undo_status: Option<String> },
    Approval { card: Approval, approved: Option<bool>, automatic: bool, links_open: bool },
    Error(String),
    Copy { start: usize },
}

pub(super) struct Entry {
    pub row: Row,
    pub page: Option<super::render::Page>,
    pub top: f32,
}

#[derive(Default)]
pub(super) struct Log {
    pub id: Arc<()>,
    pub rows: Vec<Entry>,
    pub streaming: Option<usize>,
    pub pending: Option<usize>,
    pub scroll: f32,
    pub max_scroll: f32,
    pub dirty: Option<usize>,
    pub end: f32,
    pub undo_mail: std::collections::HashMap<usize, Arc<AppMail>>,
}

impl Log {
    pub fn push(&mut self, row: Row) -> usize {
        let index = self.rows.len();
        self.rows.push(Entry { row, page: None, top: 0.0 });
        self.changed(index);
        index
    }

    fn changed(&mut self, i: usize) {
        self.rows[i].page = None;
        self.mark_dirty(i);
    }

    fn mark_dirty(&mut self, i: usize) {
        self.dirty = Some(self.dirty.map_or(i, |old| old.min(i)));
    }

    pub fn event(&mut self, event: AnswerEvent, reply: Option<&ReplyTarget>) {
        match event {
            AnswerEvent::Text(text) if text.is_empty() => {}
            AnswerEvent::Text(text) => {
                if let Some(i) = self.streaming {
                    if let Row::Answer { text: old, .. } = &mut self.rows[i].row { old.push_str(&text); }
                    self.mark_dirty(i);
                } else {
                    self.streaming = Some(self.push(Row::Answer { text, reply: reply.cloned() }));
                }
            }
            AnswerEvent::TurnStart => self.finish_segment(),
            AnswerEvent::Step { call, result } => {
                self.finish_segment();
                if let Some(change) = result.mail_change.as_ref().filter(|_| !result.is_error) {
                    self.push(Row::MailTransfer { change: change.clone(), undo_status: None });
                } else {
                    self.push(Row::Step { call, result, expanded: false, undo_status: None });
                }
            }
            AnswerEvent::Approval(card) => {
                self.finish_segment();
                let automatic = card.reply.is_none();
                let index = self.push(Row::Approval { card, approved: None, automatic, links_open: false });
                if !automatic && self.pending.is_none() { self.pending = Some(index); }
            }
            AnswerEvent::Error(error) => {
                self.finish_segment();
                self.push(Row::Error(error));
            }
            AnswerEvent::Done => {
                self.finish_segment();
                let start = self.rows.iter().rposition(|entry| matches!(entry.row, Row::User { .. })).map_or(0, |i| i + 1);
                if self.rows[start..].iter().any(|entry| matches!(entry.row, Row::Answer { .. })) {
                    self.push(Row::Copy { start });
                }
            }
        }
    }

    fn finish_segment(&mut self) {
        let Some(i) = self.streaming.take() else { return; };
        if matches!(&self.rows[i].row, Row::Answer { text, .. } if text.trim().is_empty()) {
            self.rows.pop();
        }
        self.mark_dirty(i);
    }

    pub fn toggle(&mut self, i: usize) {
        if let Some(Entry { row: Row::Step { expanded, .. }, .. }) = self.rows.get_mut(i) {
            *expanded = !*expanded;
            self.changed(i);
        }
    }

    pub fn set_undo_status(&mut self, i: usize, status: String) {
        let Some(entry) = self.rows.get_mut(i) else { return; };
        let undo_status = match &mut entry.row {
            Row::Step { undo_status, .. } | Row::MailTransfer { undo_status, .. } => undo_status,
            _ => return,
        };
        *undo_status = Some(status);
        self.changed(i);
    }

    pub fn toggle_links(&mut self, i: usize) {
        if let Some(Entry { row: Row::Approval { links_open, .. }, .. }) = self.rows.get_mut(i) {
            *links_open = !*links_open;
            self.changed(i);
        }
    }

    pub fn answer(&mut self, i: usize, yes: bool) {
        let Some(Entry { row: Row::Approval { card, approved, .. }, .. }) = self.rows.get_mut(i) else { return; };
        let Some(reply) = card.reply.take() else { return; };
        *approved = Some(reply.send(yes).is_ok() && yes);
        if self.pending == Some(i) {
            self.pending = self.rows.iter().enumerate().skip(i + 1).find_map(|(index, entry)| {
                matches!(&entry.row, Row::Approval { card, .. } if card.reply.is_some()).then_some(index)
            });
        }
        self.changed(i);
    }

    pub fn resize_view(&mut self, content: f32, view: f32) {
        let stick = self.max_scroll - self.scroll <= 120.0;
        let max = (content - view).max(0.0);
        if max == self.max_scroll { return; }
        self.max_scroll = max;
        self.scroll = if stick { max } else { self.scroll.min(max) };
    }

    pub fn reveal_pending(&mut self, view: f32) {
        let Some(entry) = self.pending.and_then(|i| self.rows.get(i)) else { return; };
        let Some(page) = &entry.page else { return; };
        let bottom = entry.top + page.height;
        if entry.top < self.scroll || bottom > self.scroll + view {
            self.scroll = (bottom + 4.0 - view).clamp(0.0, self.max_scroll);
        }
    }

    pub fn scroll_by(&mut self, dy: f32) {
        self.scroll = (self.scroll + dy).clamp(0.0, self.max_scroll);
    }

    pub fn copy_answer(&self, i: usize) -> Option<String> {
        let Row::Copy { start } = self.rows.get(i)?.row else { return None; };
        Some(self.rows[start..i].iter().filter_map(|entry| match &entry.row {
            Row::Answer { text, .. } => Some(super::visible_text(text)),
            _ => None,
        }).collect::<Vec<_>>().join("\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticks_at_120_and_preserves_an_older_position() {
        let mut log = Log::default();
        log.resize_view(700.0, 300.0);
        assert_eq!(log.scroll, 400.0);
        log.scroll_by(-120.0);
        log.resize_view(700.0, 300.0);
        assert_eq!(log.scroll, 280.0);
        log.resize_view(800.0, 300.0);
        assert_eq!(log.scroll, 500.0);
        log.scroll_by(-121.0);
        log.resize_view(1000.0, 300.0);
        assert_eq!(log.scroll, 379.0);
    }

    #[test]
    fn keyboard_refocus_reveals_the_pending_card_without_answering_it() {
        let (event, reply) = approval_event("Send", tools::Approve {
            report_after: false, html_links: None, name: "send_message", details: None, confirm_label: None, always: true, danger: true,
        });
        let mut log = Log::default();
        log.event(event, None);
        let mut page = super::super::render::Page::new();
        page.height = 130.0;
        log.rows[0].page = Some(page);
        log.rows[0].top = 550.0;
        log.max_scroll = 800.0;
        log.reveal_pending(300.0);
        assert_eq!(log.scroll, 384.0);
        assert_eq!(log.pending, Some(0));
        assert_eq!(reply.unwrap().try_recv(), Err(mpsc::TryRecvError::Empty));
    }

    #[test]
    fn streaming_updates_only_the_current_segment_and_steps_toggle() {
        let mut log = Log::default();
        log.event(AnswerEvent::Text("One".into()), None);
        log.dirty = None;
        log.event(AnswerEvent::Text(" two".into()), None);
        assert_eq!(log.rows.len(), 1);
        assert_eq!(log.dirty, Some(0));
        assert!(matches!(&log.rows[0].row, Row::Answer { text, .. } if text == "One two"));
        let call = ai::ToolCall { name: "search_mail".into(), id: "call".into(), args: json!({"query":"two"}), invalid: false };
        log.event(AnswerEvent::Step { call, result: tools::Outcome::ok("Found it") }, None);
        assert!(matches!(log.rows[1].row, Row::Step { expanded: false, .. }));
        log.toggle(1);
        assert!(matches!(log.rows[1].row, Row::Step { expanded: true, .. }));
        log.toggle(1);
        assert!(matches!(log.rows[1].row, Row::Step { expanded: false, .. }));
        log.event(AnswerEvent::TurnStart, None);
        log.event(AnswerEvent::Text(" ".into()), None);
        log.event(AnswerEvent::TurnStart, None);
        log.event(AnswerEvent::Text("Three".into()), None);
        log.event(AnswerEvent::Done, None);
        assert_eq!(log.copy_answer(3).unwrap(), "One two\n\nThree");
    }
}
