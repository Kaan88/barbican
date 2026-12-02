//! Undo in the window: a mail action goes on the undo stack (`crate::undo`) and its toast
//! offers Undo; the toast's link undoes that action, Ctrl+Z (and Bulwark's `z` in the list or
//! the reader) the newest one still undoable, a held send included. A move is undone by
//! putting the rows back where they were and sending every message back to the folders it was
//! in (one `Email/set` in the account's write lane, after the action's own write); a mark or
//! tag by the opposite mark on the messages it changed, as any mark is made.
use super::*;
use crate::ui::actions;
use crate::undo::{self, Entry, MailUndo};
use std::time::Instant;

/// The glyph of a mail action's toast (the mockups' "Moved to Archive" has the archive box).
fn glyph(action: &str) -> &'static str {
    match action {
        "archive" => icons::ARCHIVE,
        "delete" => icons::DELETE,
        "spam" | "notspam" => icons::SPAM,
        "star" | "unstar" => icons::STAR,
        "read" | "unread" => icons::UNREAD,
        a if a.starts_with("tag:") || a.starts_with("untag:") => icons::TAG,
        _ => icons::MOVE_TO,
    }
}

impl Shell {
    /// An action that can be undone was made: it goes on the stack, and its toast (a move, a
    /// tag, a mark on several messages) offers Undo. The entry's number, for its write.
    pub(super) fn record_undo(&mut self, u: Option<MailUndo>) -> Option<u64> {
        let u = u?;
        let n = u.rows.len();
        let (text, action) = (u.text.clone(), u.action.clone());
        let seq = self.undo_stack.push(Entry::Mail(u), Instant::now());
        if undo::shows_toast(&action, n) {
            self.status = text;
            self.toasts.offer_undo(seq, glyph(&action));
        }
        Some(seq)
    }

    /// The action's write failed: its rows are back already, so it has nothing to undo.
    pub(super) fn undo_failed_action(&mut self, seq: u64) {
        self.undo_stack.forget(seq);
        self.hide_undo_mail_toast(seq);
    }

    /// Whether Ctrl+Z has something to undo.
    pub(super) fn can_undo(&self) -> bool {
        let send_live = self.undo.as_ref().is_some_and(|u| Instant::now() < u.until);
        self.undo_stack.can_pop(Instant::now(), send_live)
    }

    /// Ctrl+Z / `z`: the newest action still undoable is undone. False: there was none.
    pub(super) fn undo_last(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        let send_live = self.undo.as_ref().is_some_and(|u| Instant::now() < u.until);
        match self.undo_stack.pop(Instant::now(), send_live) {
            Some((_, Entry::Send)) => self.undo_send(cx),
            Some((seq, Entry::Mail(u))) => { self.undo_mail(cx, seq, u); true }
            None => false,
        }
    }

    /// A toast's Undo link: its own action, wherever it is on the stack.
    pub(super) fn undo_entry(&mut self, cx: &mut Cx<'_, Msg>, seq: u64) {
        match self.undo_stack.take(seq) {
            Some(Entry::Mail(u)) => self.undo_mail(cx, seq, u),
            Some(Entry::Send) => { self.undo_send(cx); }
            // gone (too old, signed out): the toast goes with it
            None => self.hide_undo_mail_toast(seq),
        }
    }

    /// Undoes mail action `u` (entry `seq`): locally at once, then on the server.
    fn undo_mail(&mut self, cx: &mut Cx<'_, Msg>, seq: u64, u: MailUndo) {
        self.hide_undo_mail_toast(seq);
        self.rx.last = format!("undo {} {}", u.action, u.ids().join(","));
        if undo::moves(&u.action) {
            self.undo_move(cx, &u);
        } else {
            // a mark or tag: the opposite one, through the usual path (counts, list, the write
            // in order); it is not an action of its own to undo
            let folder = self.open.clone().unwrap_or_default();
            let open = self.reader.guard.current().unwrap_or("").to_string();
            for (back, ids) in undo::keyword_undo(&u) {
                let p = actions::run_resolved(&ids, &back, &folder, &open, &ids);
                self.applied_quiet(cx, p, &ids, &open);
            }
        }
        self.status = "Action undone".into();
        cx.request_redraw_all();
    }

    /// The mark that undoes a mark: done as any action, with no undo of its own.
    fn applied_quiet(&mut self, cx: &mut Cx<'_, Msg>, mut p: actions::Planned, ids: &[String], open: &str) {
        p.undo = None;
        self.applied(cx, p, ids, open, None);
    }

    /// A move undone: the rows back in the list (when it is the one they left), the folder
    /// counts back, and every message back in its folders on the server.
    fn undo_move(&mut self, cx: &mut Cx<'_, Msg>, u: &MailUndo) {
        if mail::restore_rows(u.generation, &u.rows) {
            self.mlist.rebuild(mail::list_rows());
            // the rows came back above what the list kept in view: the first of them shows
            if let Some(r) = u.ids().first().and_then(|id| self.mlist.index_of(id)) { self.mlist.reveal(r); }
        }
        actions::undo_counts(&u.deltas);
        self.folders_changed(cx);
        let Session::Live { client, .. } = &self.session else { return };
        let c = client.clone();
        // a message listed with no folder known is left where it is (an empty set is refused)
        let patches: Vec<(String, Value)> = u.rows.iter().filter_map(|(_, m)| {
            let id = m["id"].as_str()?;
            let p = undo::restore_patch(m, &u.action, u.read_after);
            p["mailboxIds"].as_object().is_some_and(|o| !o.is_empty()).then(|| (crate::unified::real_id(id).to_string(), p))
        }).collect();
        if patches.is_empty() { return; }
        let account = u.shared.clone();
        crate::writeq::other(crate::writeq::global(), client, move |c: &jmap::Client| {
            let acct = account.unwrap_or_else(|| c.account.clone());
            let (_, bad) = c.update("Email/set", &acct, patches)?;
            if bad.is_empty() { Ok(()) } else { Err(bad.join("; ")) }
        }, move |res| {
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                match res {
                    Ok(()) => { sh.writes_ok(); sh.reload_folders(); sh.sync_list(); }
                    Err(e) => {
                        // the server's own state is read again: the list and folders show what is true
                        sh.status = format!("Could not undo: {e}");
                        sh.writes_stale.failed();
                        sh.folders_changed(cx);
                        if !crate::writeq::unreachable(&e) { sh.writes_ok(); }
                    }
                }
                cx.request_redraw_all();
            });
        });
    }

    /// The automation channel: `undo` (Ctrl+Z), `undo list` (the stack and the Undo toasts up),
    /// `undo toast` (the newest toast's Undo link).
    pub(super) fn undo_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        match rest.trim() {
            "" => if self.undo_last(cx) { format!("ok {}", self.rx.last) } else { "nothing to undo".into() },
            "list" => serde_json::json!({"stack": self.undo_stack.len(), "can": self.can_undo(), "toasts": self.undo_toasts()}).to_string(),
            "toast" => match self.undo_toasts().last().map(|t| t.1) {
                Some(seq) => { self.undo_entry(cx, seq); format!("ok {}", self.rx.last) }
                None => "no undo toast".into(),
            },
            _ => "usage: undo [list|toast]".into(),
        }
    }
}
