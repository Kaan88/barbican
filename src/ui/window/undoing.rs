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
        "phish" => icons::SHIELD,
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

    /// One group's write of action `seq` failed: its rows and counts are back already, so they
    /// leave the undo; the entry (and its toast) stays while other groups' messages remain.
    pub(super) fn undo_failed_group(&mut self, seq: u64, ids: &[String], deltas: &[(String, i64, i64)]) {
        if !self.undo_stack.drop_group(seq, ids, deltas) { self.hide_undo_mail_toast(seq); }
    }

    /// Ctrl+Z that no field took (`key`): the mail stack where mail has the keyboard
    /// ([`mail_undo_here`]), else only a held send, as before. True: something was undone.
    pub(super) fn ctrl_z(&mut self, cx: &mut Cx<'_, Msg>, focused: Option<Fid>) -> bool {
        if mail_undo_here(self.view, focused, self.fm.rename.is_some()) && self.can_undo() { return self.undo_last(cx); }
        if self.undo.is_some() && focused != Some(Fid::Search) { return self.undo_send(cx); }
        false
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
            Some((_, Entry::Send)) => {
                let r = self.undo_send(cx);
                // the draft being written could not be parked (`undo_send` keeps the send held):
                // the send stays the newest thing Ctrl+Z reaches
                if self.undo.as_ref().is_some_and(|u| Instant::now() < u.until) { self.undo_stack.push(Entry::Send, Instant::now()); }
                r
            }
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
                // account by account, each through the login and lane its action went through
                for (_, ids) in super::reader_actions::by_source(&ids) {
                    let p = actions::run_resolved(&ids, &back, &folder, &open, &ids);
                    self.applied_quiet(cx, p, &ids, &open);
                }
            }
        }
        self.status = if u.action == "phish" && !self.demo {
            "Restoring message. The phishing report was already sent.".into()
        } else { "Action undone".into() };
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
        let phish = u.action == "phish";
        let listed: Vec<_> = u.rows.iter().filter(|(index, _)| *index != usize::MAX).cloned().collect();
        if mail::restore_rows(u.generation, &listed) {
            self.mlist.rebuild(mail::list_rows());
            // the rows came back above what the list kept in view: the first of them shows
            if let Some(r) = u.ids().first().and_then(|id| self.mlist.index_of(id)) { self.mlist.reveal(r); }
        }
        actions::undo_counts(&u.deltas);
        self.folders_changed(cx);
        if phish && self.demo {
            for id in u.ids() { self.demo_out.gone.remove(&id); }
            self.clear_phishing_mark(cx, &u.ids());
            return;
        }
        let Session::Live { client, .. } = &self.session else { return };
        let session = client.clone();
        // a message listed with no folder known is left where it is (an empty set is refused)
        // the open account's messages go back only into folders still there (else the Inbox);
        // another account's folders (a unified row) are not loaded here and are taken as they were
        let loaded: Vec<String> = mail::mailboxes().iter().filter_map(|m| m["id"].as_str().map(String::from)).collect();
        let inbox = mail::role_folder("inbox");
        // account by account: each group goes back through the login and the write lane its
        // action went through (`write_client`), never through the account on screen
        for (src, ids) in super::reader_actions::by_source(&u.ids()) {
            let patches: Vec<(String, Value)> = u.rows.iter().filter(|(_, m)| m["id"].as_str().is_some_and(|i| ids.iter().any(|x| x == i))).filter_map(|(_, m)| {
                let id = m["id"].as_str()?;
                let p = if !src.is_empty() { undo::restore_patch(m, &u.action, u.read_after) } else { undo::restore_patch_in(m, &u.action, u.read_after, &loaded, inbox.as_deref())? };
                p["mailboxIds"].as_object().is_some_and(|o| !o.is_empty()).then(|| (crate::unified::real_id(id).to_string(), p))
            }).collect();
            // nothing to send: the rows put back are not on the server either
            if patches.is_empty() { mail::unkeep(&ids); self.mlist.rebuild(mail::list_rows()); continue; }
            let owner = match self.write_client(&ids) {
                Ok(c) => c,
                Err(e) => {
                    // that login went away: nothing is sent, the rows go with the next sync
                    self.status = format!("Could not undo: {e}");
                    mail::unkeep(&ids);
                    self.mlist.rebuild(mail::list_rows());
                    continue;
                }
            };
            let (c, restored, kept_before) = (session.clone(), ids, u.kept.clone());
            crate::writeq::other(crate::writeq::global(), &owner, move |w: &jmap::Client| {
                // the client is scoped to the rows' account: its own id is theirs
                let acct = w.account.clone();
                if phish {
                    let junk = w.role_ids()?.remove("junk").ok_or("Junk folder no longer exists.")?;
                    let ids: Vec<Value> = patches.iter().map(|(id, _)| Value::from(id.clone())).collect();
                    let current = w.get_all("Email/get", &acct, &ids, Some(&json!(["id", "mailboxIds", "keywords"])))?;
                    if !ids.iter().all(|id| current.iter().any(|m| m["id"] == *id && m["mailboxIds"][&junk] == true && crate::phish::marked(m))) {
                        return Err("A reported message is no longer in Junk.".into());
                    }
                }
                let (_, bad) = w.update("Email/set", &acct, patches)?;
                if bad.is_empty() { Ok(()) } else { Err(bad.join("; ")) }
            }, move |res| {
                post::hop(move |sh, cx| {
                    if !sh.is_live(&c) { return; }
                    match res {
                        Ok(()) => {
                            if phish {
                                crate::bodycache::with(|b| for id in &restored { b.remove(&c.state_key(), id); });
                                sh.clear_phishing_mark(cx, &restored);
                                sh.status = "Message restored. The phishing report was already sent.".into();
                            }
                            // kept until a sync begun from now on lands, then the server's list decides
                            mail::undo_written(&restored, &kept_before);
                            sh.writes_ok(); sh.reload_folders(); sh.sync_list();
                        }
                        Err(e) => {
                            // the server's own state is read again: the list and folders show what is true
                            sh.status = undo_error(&e);
                            // the rows put back are not on the server: they go with the reload
                            mail::unkeep(&restored);
                            sh.mlist.rebuild(mail::list_rows());
                            sh.writes_stale.failed();
                            sh.folders_changed(cx);
                            if !crate::writeq::unreachable(&e) { sh.writes_ok(); }
                        }
                    }
                    cx.request_redraw_all();
                });
            });
        }
    }

    fn clear_phishing_mark(&mut self, cx: &mut Cx<'_, Msg>, ids: &[String]) {
        mail::patch_local(ids, |m| {
            if let Some(keywords) = m["keywords"].as_object_mut() { keywords.remove(crate::phish::KEYWORD); }
        });
        self.mlist.rebuild(mail::list_rows());
        if let Some(id) = self.reader.guard.current().filter(|id| ids.iter().any(|i| i == *id)).map(String::from) {
            self.open_message(cx, &id);
        } else {
            self.conv_refresh(cx);
        }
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

/// The status line for an undo the server refused: the server's reasons without the message ids
/// it names ("x1: It no longer exists." for each), one of each.
fn undo_error(e: &str) -> String {
    let mut why: Vec<&str> = Vec::new();
    for part in e.split("; ") {
        let r = part.split_once(": ").map_or(part, |(_, r)| r).trim();
        if !why.contains(&r) { why.push(r); }
    }
    format!("Could not undo: {}", why.join("; "))
}

/// Whether Ctrl+Z walks the mail undo stack: in Mail, with the keyboard in the list, its head,
/// the reader or the folder tree (or nowhere), and no rename field open. In a text field (the
/// composer's, search, Settings, Calendar, Contacts, a rename) it does not: there only a held
/// send is undone, as before. A multi-line box (the toolkit's `TextArea`: the composer's body,
/// a contact's notes, the Settings and event editors) takes Ctrl+Z, Ctrl+Y and Ctrl+Shift+Z
/// itself before any of this sees them (checked in the app, v29-pin); the one-line fields have
/// no undo of their own yet.
pub(super) fn mail_undo_here(view: RailItem, focused: Option<Fid>, renaming: bool) -> bool {
    view == RailItem::Mail && !renaming
        && matches!(focused, None | Some(Fid::List | Fid::ListHead(_) | Fid::Reader | Fid::Tree | Fid::GList | Fid::GReader | Fid::GSide))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_undo_names_no_ids() {
        assert_eq!(undo_error("guuaaabvf: It no longer exists."), "Could not undo: It no longer exists.");
        assert_eq!(undo_error("a1: It no longer exists.; b2: It no longer exists."), "Could not undo: It no longer exists.");
        assert_eq!(undo_error("The request timed out."), "Could not undo: The request timed out.");
    }

    #[test]
    fn ctrl_z_undoes_mail_only_where_mail_has_the_keyboard() {
        let mail = RailItem::Mail;
        for f in [None, Some(Fid::List), Some(Fid::Reader), Some(Fid::Tree), Some(Fid::ListHead(HeadPart::Refresh))] {
            assert!(mail_undo_here(mail, f, false), "{f:?}");
        }
        // text fields: the composer's, search, sign-in, and a rename open over the tree
        for f in [Some(Fid::Comp(crate::ui::composer::Part::Body)), Some(Fid::Search), Some(Fid::Settings), Some(Fid::Contacts), Some(Fid::Calendar), Some(Fid::Files)] {
            assert!(!mail_undo_here(mail, f, false), "{f:?}");
        }
        assert!(!mail_undo_here(mail, Some(Fid::Tree), true), "renaming a folder");
        for v in [RailItem::Calendar, RailItem::Contacts, RailItem::Files, RailItem::Settings] {
            assert!(!mail_undo_here(v, Some(Fid::List), false), "{v:?}");
            assert!(!mail_undo_here(v, None, false), "{v:?}");
        }
    }
}
