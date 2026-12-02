//! The status line as toasts: what the window says about what it just did ("Message sent.",
//! "Could not load the list: ...") is drawn as the toolkit's rich toasts (`overlay::toast_stack`,
//! the mockups' shell-toasts), at the bottom centre of the window, piling up to three, rising and
//! fading in and out. `status` stays the model (the automation channel reads it, Escape clears
//! it); this file turns a change of it into a toast, ticks the stack, and answers a press on a
//! toast's Undo link or close button. A sent message held for undo keeps the Undo link and counts
//! its seconds down; a mail action (archive, delete, move, spam, a tag, a mark on several) has
//! an Undo link too ("3 messages archived · Undo", the mockups' "Moved to Archive"), for its own
//! entry on the undo stack (`window/undoing.rs`), and only the newest such toast stays up.
use super::*;
use mdshared_ui::anim::Animator;
use mdshared_ui::overlay::{toast_stack, toast_stack_new, RichToast, Toast, ToastHit};
use mdshared_ui::slider;
use std::time::Instant;

/// How long a toast stays: a plain one, and one that says something went wrong.
pub(super) const TOAST_SHOWS: Duration = Duration::from_secs(6);
pub(super) const TOAST_ERROR_SHOWS: Duration = Duration::from_secs(12);
/// A mail action's toast with its Undo link.
pub(super) const UNDO_SHOWS: Duration = Duration::from_secs(8);

/// The toasts on screen and what is needed to place and hit them.
pub(super) struct Toasts {
    stack: mdshared_ui::anim::Stack<Toast>,
    /// The status text the stack has been told of.
    seen: String,
    /// The toast for the current status, while it is up.
    key: Option<u64>,
    /// Each drawn toast's key and place, from the last draw.
    hits: Vec<(u64, RichToast)>,
    /// The status line just set is a mail action's: its undo entry and the toast's glyph.
    undo_next: Option<(u64, &'static str)>,
    /// The mail action toasts up: (toast key, undo entry).
    undo_keys: Vec<(u64, u64)>,
}

impl Toasts {
    pub(super) fn new() -> Toasts {
        Toasts { stack: toast_stack_new(), seen: String::new(), key: None, hits: Vec::new(), undo_next: None, undo_keys: Vec::new() }
    }

    /// The status line about to be set is mail action `seq`'s, shown with `glyph` and an Undo link.
    pub(super) fn offer_undo(&mut self, seq: u64, glyph: &'static str) { self.undo_next = Some((seq, glyph)); }

    /// The toast key of undo entry `seq`, while its toast is up.
    fn undo_key(&self, seq: u64) -> Option<u64> { self.undo_keys.iter().find(|x| x.1 == seq).map(|x| x.0) }
}

/// The warning triangle (the mockups' ic-warn).
const WARN: &str = "M8 2.2l6.2 10.9a.6 .6 0 0 1-.5 .9H2.3a.6 .6 0 0 1-.5-.9zM8 6.4v3.4M7.825 11.7a.175 .175 0 1 0 .35 0a.175 .175 0 1 0-.35 0z";

/// Whether a status line says something went wrong (the words the shell's messages use).
fn is_error(text: &str) -> bool {
    ["Could not", "could not", "No answer", "not built", "did not", "Nothing saved", "failed", "Failed", "error", "Error", "refused", "Send or close"]
        .iter().any(|w| text.contains(w))
}

impl Shell {
    /// Tells the stack of a change of the status line, counts the Undo toast down, ticks the stack
    /// and asks for a wake when the next toast is due to go.
    pub(super) fn sync_toasts(&mut self, cx: &mut Cx<'_, Msg>) {
        let now = Instant::now();
        let undo = self.undo_offered();
        let mail_undo = self.toasts.undo_next.take();
        // a toast that went (its time, its close button) takes its Undo link with it
        let stack = &self.toasts.stack;
        self.toasts.undo_keys.retain(|(k, _)| stack.current().any(|(c, _)| c == *k));
        // the same words again ("Message archived" twice) are a new action: a new toast
        if self.status != self.toasts.seen || mail_undo.is_some() {
            self.toasts.seen = self.status.clone();
            // the line was cleared (Escape): its toast goes; said again: the old one keeps its time
            if let Some(k) = self.toasts.key.take() {
                if self.status.is_empty() { self.toasts.stack.hide(k); }
            }
            // an Undo toast does not stay when something else is said
            if !undo { self.hide_undo_toast(); }
            if let (Some((seq, glyph)), false) = (mail_undo, self.status.is_empty()) {
                // one mail Undo toast at a time: the newest (Ctrl+Z still reaches the older ones)
                for (k, _) in std::mem::take(&mut self.toasts.undo_keys) { self.toasts.stack.hide(k); }
                let toast = Toast::new(self.status.clone()).glyph(glyph).action("Undo").closable(true);
                let k = self.toasts.stack.show(toast, Some(now + UNDO_SHOWS));
                self.toasts.key = Some(k);
                self.toasts.undo_keys.push((k, seq));
            } else if !self.status.is_empty() {
                let err = is_error(&self.status);
                let toast = self.status_toast(undo, err);
                let until = (!undo).then(|| now + if err { TOAST_ERROR_SHOWS } else { TOAST_SHOWS });
                self.toasts.key = Some(self.toasts.stack.show(toast, until));
            }
        } else if undo {
            // the countdown moves in place
            if let Some(k) = self.toasts.key {
                let toast = self.status_toast(true, false);
                self.toasts.stack.replace(k, toast, None);
            }
        }
        if self.toasts.stack.tick(now) { cx.request_redraw_all(); }
        if let Some(at) = self.toasts.stack.deadline() {
            self.timers.arm_in(Timer::Toast, cx.now(), at.saturating_duration_since(now));
        }
    }

    /// The toast for the status line now.
    fn status_toast(&self, undo: bool, err: bool) -> Toast {
        let mut t = Toast::new(self.status.clone());
        if undo {
            let secs = self.undo.as_ref().map(|u| u.until.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u32).unwrap_or(0);
            return t.glyph(crate::ui::icons::SEND).action("Undo").countdown(Some(secs));
        }
        t = t.glyph(if err { WARN } else { crate::ui::icons::CHECK_CIRCLE });
        t.closable(err)
    }

    /// The Undo toast goes when its offer is over.
    fn hide_undo_toast(&mut self) {
        if let Some(k) = self.toasts.stack.find(|t| t.text() == "Message sent.").map(|(k, _)| k) { self.toasts.stack.hide(k); }
    }

    /// The timer: a toast's time is up. When it was the status line's own, the line is empty again.
    pub(super) fn toast_tick(&mut self, cx: &mut Cx<'_, Msg>) {
        self.sync_toasts(cx);
        if let Some(k) = self.toasts.key {
            if !self.toasts.stack.current().any(|(c, _)| c == k) {
                self.status.clear();
                self.toasts.seen.clear();
                self.toasts.key = None;
            }
        }
        cx.request_redraw_all();
    }

    /// Draws the stack over the window (`page`), and notes where each toast's parts are.
    pub(super) fn draw_toasts(&mut self, p: &mut Painter, anim: &mut Animator, page: Rect) {
        let pal = self.col.pal;
        let hover = match self.hover {
            Some(Target::Undo) => self.toasts.key.map(|k| (k, ToastHit::Action)),
            Some(Target::UndoMail(seq)) => self.toasts.undo_key(seq).map(|k| (k, ToastHit::Action)),
            Some(Target::ToastClose(k)) => Some((k, ToastHit::Close)),
            _ => None,
        };
        let placed = toast_stack(p, &pal, page, &mut self.toasts.stack, anim, "toasts", hover);
        self.comp.undo_link = None;
        let undo_key = if self.undo_offered() { self.toasts.key } else { None };
        for (key, rt) in &placed {
            // a toast with no glyph of its own for the spinner: the sending toast turns one
            if Some(*key) == undo_key {
                if let Some(a) = rt.action { self.comp.undo_link = Some(a); }
                if let Some(g) = rt.glyph_rect() {
                    p.fill(g.inset(-1.0), pal.popup);
                    slider::draw_spinner(p, &pal, anim, "toast-spinner", g.cx(), g.cy(), 7.0);
                }
            }
        }
        self.toasts.hits = placed;
    }

    /// What of a toast is at `x, y`: the Undo link of the sending toast, or a toast's close button.
    pub(super) fn toast_at(&self, x: f32, y: f32) -> Option<Target> {
        let undo_key = if self.undo_offered() { self.toasts.key } else { None };
        for (key, rt) in &self.toasts.hits {
            if !self.toasts.stack.current().any(|(k, _)| k == *key) { continue; }
            match rt.hit(x, y) {
                Some(ToastHit::Action) if Some(*key) == undo_key => return Some(Target::Undo),
                Some(ToastHit::Action) => if let Some(seq) = self.toasts.undo_keys.iter().find(|x| x.0 == *key).map(|x| x.1) { return Some(Target::UndoMail(seq)); },
                Some(ToastHit::Close) => return Some(Target::ToastClose(*key)),
                _ => {}
            }
        }
        None
    }

    /// The close button of toast `key`.
    pub(super) fn close_toast(&mut self, key: u64) {
        self.toasts.stack.hide(key);
        if self.toasts.key == Some(key) { self.status.clear(); self.toasts.seen.clear(); self.toasts.key = None; }
    }

    /// The toast of mail action `seq` goes (it was undone, or its write failed); when it was the
    /// status line's own, the line is empty again.
    pub(super) fn hide_undo_mail_toast(&mut self, seq: u64) {
        let Some(k) = self.toasts.undo_key(seq) else { return };
        self.toasts.undo_keys.retain(|x| x.0 != k);
        self.close_toast(k);
    }

    /// The mail action toasts up, newest last: (text, undo entry), for the automation channel.
    pub(super) fn undo_toasts(&self) -> Vec<(String, u64)> {
        self.toasts.undo_keys.iter().filter_map(|(k, seq)| self.toasts.stack.current().find(|(c, _)| c == k).map(|(_, t)| (t.text().to_string(), *seq))).collect()
    }

    /// Whether anything of the toasts is on screen or on its way.
    pub(super) fn toasts_shown(&self) -> bool { !self.toasts.stack.is_empty() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_told_from_the_rest() {
        assert!(is_error("Could not load the list: timeout"));
        assert!(is_error("Switching to another saved account comes with account management (not built yet)."));
        assert!(!is_error("Message sent."));
        assert!(!is_error("Event saved to Work"));
    }
}
