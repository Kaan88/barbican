//! Drafts set aside while the user goes on using the app: the rules, without the window.
//!
//! One composer is open at a time (`compose`, `autosave` and the editor's document are the open
//! composer's), but the app no longer locks around it. Opening another message under an inline
//! reply, a folder, the search, Compose, another reply or a draft first PARKS the open composer:
//! the whole composer (its fields, chips, priority, tags, quote and body) moves into a slot with
//! `compose`'s state and the editor's document, a save of its content to the server starts, and a
//! chip for it shows at the foot of the mail view. A click on the chip brings the composer back as
//! it was (parking the one open then); its close button takes the chip away once the server holds
//! the draft (it stays in Drafts).
//!
//! What may never happen is text lost. So a slot leaves the dock only when the server has its
//! content (`Save::Saved`): a close asked while the save runs waits for it, a failed save keeps
//! the chip (saying so) and is tried again on the next close or at quit, and quitting waits for
//! every slot as it waits for the open composer.

/// Where a parked draft's content stands with the server.
#[derive(Clone, Debug, PartialEq)]
pub enum Save {
    /// The server holds exactly this content (as draft `Snapshot::draft_id`).
    Saved,
    /// Our save of it runs.
    Saving,
    /// The open composer's autosave of generation `.0` was running when it was parked: its answer
    /// comes to the slot (and a save of the rest follows when the content moved on since).
    Waiting(u64),
    /// Not on the server yet (nothing ran).
    Unsaved,
    /// The last save failed; the text is kept here and saved again on the next close or at quit.
    Failed(String),
}

impl Save {
    /// A save of the slot is on its way.
    pub fn busy(&self) -> bool { matches!(self, Save::Saving | Save::Waiting(_)) }
}

/// What the slot does once its save lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Then { Stay, Resume, Close }

/// What a click asks of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Do it now.
    Now,
    /// Wait for the save in flight; the slot remembers what to do (`Then`).
    Later,
    /// Save the slot first (nothing is in flight); then do it.
    SaveFirst,
}

/// A click on the chip: the composer comes back now, or once the save in flight landed (the
/// composer then takes the draft id that save made, and no second draft is written).
pub fn on_resume(save: &Save, then: &mut Then) -> Step {
    if save.busy() { *then = Then::Resume; Step::Later } else { Step::Now }
}

/// The chip's close button: it goes only with its content on the server.
pub fn on_close(save: &Save, then: &mut Then) -> Step {
    match save {
        Save::Saved => Step::Now,
        Save::Saving | Save::Waiting(_) => { *then = Then::Close; Step::Later }
        Save::Unsaved | Save::Failed(_) => { *then = Then::Close; Step::SaveFirst }
    }
}

/// A save of the slot landed (`ok`: the server holds `saved_key`; `key` is the slot's content).
/// Returns the slot's new state and what to do now. A failed save keeps the slot whatever was
/// asked: the chip says so and nothing goes.
pub fn on_saved(ok: Result<u64, String>, key: u64, then: Then) -> (Save, Then) {
    match ok {
        // the autosave in flight at parking time carried older content: the rest is saved next
        Ok(saved) if saved != key => (Save::Unsaved, then),
        Ok(_) => (Save::Saved, then),
        Err(e) => (Save::Failed(e), Then::Stay),
    }
}

/// How many slots a quit must still wait for (or save): every one the server does not hold.
pub fn quit_waits(slots: &[&Save]) -> usize { slots.iter().filter(|s| !matches!(s, Save::Saved)).count() }

/// The words on a chip: the subject, else what kind of message it is.
pub fn chip_label(subject: &str, title: &str) -> String {
    let s = subject.trim();
    if s.is_empty() { if title.is_empty() { "New message".into() } else { title.to_string() } } else { s.to_string() }
}

/// The note after a chip's label, while its content is not on the server.
pub fn chip_note(save: &Save) -> Option<&'static str> {
    match save {
        Save::Saved => None,
        Save::Saving | Save::Waiting(_) | Save::Unsaved => Some("Saving\u{2026}"),
        Save::Failed(_) => Some("Not saved"),
    }
}

/// How the composer parked under a message comes back: under that message again when it is the
/// one open in the reading pane (`open_here`), else in the full composer (the message may be in
/// another folder, or gone).
pub fn back_inline(was_inline: bool, open_here: bool) -> bool { was_inline && open_here }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chip_resumes_now_or_after_its_save() {
        let mut then = Then::Stay;
        assert_eq!(on_resume(&Save::Saved, &mut then), Step::Now);
        assert_eq!(on_resume(&Save::Failed("x".into()), &mut then), Step::Now, "the text is in the slot");
        assert_eq!(then, Then::Stay);
        assert_eq!(on_resume(&Save::Saving, &mut then), Step::Later);
        assert_eq!(then, Then::Resume);
        let mut then = Then::Stay;
        assert_eq!(on_resume(&Save::Waiting(4), &mut then), Step::Later);
        assert_eq!(then, Then::Resume);
    }

    /// The close button never drops text the server does not have.
    #[test]
    fn a_chip_closes_only_once_the_server_has_it() {
        let mut then = Then::Stay;
        assert_eq!(on_close(&Save::Saved, &mut then), Step::Now);
        assert_eq!(on_close(&Save::Saving, &mut then), Step::Later);
        assert_eq!(then, Then::Close);
        let mut then = Then::Stay;
        assert_eq!(on_close(&Save::Unsaved, &mut then), Step::SaveFirst);
        assert_eq!(then, Then::Close);
        let mut then = Then::Stay;
        assert_eq!(on_close(&Save::Failed("offline".into()), &mut then), Step::SaveFirst);
        // the save fails again: the chip stays, and what was asked is forgotten
        let (s, then) = on_saved(Err("offline".into()), 7, then);
        assert_eq!(s, Save::Failed("offline".into()));
        assert_eq!(then, Then::Stay);
    }

    #[test]
    fn a_landed_save_settles_the_slot() {
        assert_eq!(on_saved(Ok(7), 7, Then::Close), (Save::Saved, Then::Close));
        assert_eq!(on_saved(Ok(7), 7, Then::Resume), (Save::Saved, Then::Resume));
        // the autosave in flight at parking carried older content: not saved yet
        assert_eq!(on_saved(Ok(6), 7, Then::Close), (Save::Unsaved, Then::Close));
    }

    #[test]
    fn quitting_waits_for_every_slot_the_server_lacks() {
        let a = Save::Saved; let b = Save::Saving; let c = Save::Failed("x".into()); let d = Save::Unsaved;
        assert_eq!(quit_waits(&[&a]), 0);
        assert_eq!(quit_waits(&[&a, &b, &c, &d]), 3);
    }

    #[test]
    fn chips_and_where_a_reply_comes_back() {
        assert_eq!(chip_label("  Re: Lunch  ", "Reply"), "Re: Lunch");
        assert_eq!(chip_label("", "Forward"), "Forward");
        assert_eq!(chip_label("", ""), "New message");
        assert_eq!(chip_note(&Save::Saved), None);
        assert_eq!(chip_note(&Save::Waiting(1)), Some("Saving\u{2026}"));
        assert_eq!(chip_note(&Save::Failed("x".into())), Some("Not saved"));
        assert!(back_inline(true, true));
        assert!(!back_inline(true, false));
        assert!(!back_inline(false, true));
    }
}
