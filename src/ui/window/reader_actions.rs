//! Reader actions that operate on a message or one of its attachments.
use super::*;
use super::folder_menu::Ask;
use super::reading::Cmd;
use crate::{phish, phishflow, quick_rules, reader};
use mdshared_ui::menu::{self, Item};

/// Which login reads list row `id`: `None` the active one, else the other login it came from
/// (a unified-inbox row), and the shared account it came from, if any.
pub(super) fn row_source(id: &str, active: &str) -> (Option<String>, Option<String>) {
    (mail::owner(id).filter(|o| o != active), mail::shared_account(id))
}

/// Whether any of `ids` is a unified-inbox row of a login other than `active`.
pub(super) fn other_login_rows(ids: &[String], active: &str) -> bool {
    ids.iter().any(|id| row_source(id, active).0.is_some())
}

pub(super) const OTHER_LOGIN: &str = "Messages of another account can't be changed from here. Switch to that account to change them.";

#[cfg(test)]
mod row_source_tests {
    use super::*;

    /// A unified row names its login and shared account; the active login's own rows (plain or
    /// prefixed) need no other client, another login's rows do.
    #[test]
    fn a_row_names_the_login_and_account_it_came_from() {
        let mine = crate::unified::row_id("alice@barbican.test", None, "m1");
        let group = crate::unified::row_id("alice@barbican.test", Some("g7"), "m2");
        let other = crate::unified::row_id("bob@barbican.test", None, "m3");
        let active = "alice@barbican.test";
        assert_eq!(row_source("m1", active), (None, None));
        assert_eq!(row_source(&mine, active), (None, None));
        assert_eq!(row_source(&group, active), (None, Some("g7".into())));
        assert_eq!(row_source(&other, active), (Some("bob@barbican.test".into()), None));
        assert!(!other_login_rows(&["m1".into(), mine.clone(), group], active));
        assert!(other_login_rows(&[mine, other], active));
    }
}

impl Shell {
    /// The client that reaches list row `id`'s message: its own login (a unified-inbox row of
    /// another login: that login's), addressed to the shared account the row came from. None: no
    /// live session, or that login is not connected here (what needs it is not offered).
    pub(super) fn row_client(&self, id: &str) -> Option<Arc<jmap::Client>> {
        let Session::Live { client, user } = &self.session else { return None };
        let (other, shared) = row_source(id, user);
        let login = match other {
            Some(o) => crate::unified::cached(&o).filter(|c| !c.is_rejected())?,
            None => client.clone(),
        };
        Some(match shared { Some(a) if a != login.account => Arc::new(login.scoped(&a)), _ => login })
    }

    /// The open message's own client ([`Self::row_client`] of the row it was opened from).
    pub(super) fn reader_client(&self) -> Option<Arc<jmap::Client>> {
        self.row_client(self.reader.guard.current()?)
    }

    pub(super) fn row_action(&mut self, cx: &mut Cx<'_, Msg>, index: usize, action: mlist::RowAction) {
        use mlist::RowAction::*;
        let Some(row) = self.mlist.rows.get(index) else { return };
        let id = row.id.clone();
        let row = row.clone();
        let f = self.frame(cx);
        let rect = self.mlist.row_rect(self.list_body(&f), index).unwrap_or_default();
        let anchor = mlist::RowControls::load().more_rect(rect, &self.m).unwrap_or(rect);
        let at = ((anchor.right() - 240.0).max(rect.x), anchor.bottom());
        if action == More {
            // The button is specific to its row even if that row is part of a check selection.
            let Some(items) = self.message_menu_items(std::slice::from_ref(&id), true) else { return };
            // the message menu as a cascade (Tag and Copy to account open beside their rows)
            self.mlist.set_ctx(Some(id.clone()));
            self.rx.menu_for = vec![id];
            self.menu = Some(super::winmenu::WinMenu::tree(items, at, 240.0, cx.high_contrast()));
        } else if action == Tag {
            self.tag_menu_ids(cx, vec![id], true, at);
        } else if action == CopyCode {
            self.copy_code(cx, &row.code);
        } else if let Some(name) = self.row_mail_action(index, action) {
            self.act(cx, vec![id], name);
        }
        cx.request_redraw_all();
    }

    pub(super) fn row_mail_action(&self, index: usize, action: mlist::RowAction) -> Option<&'static str> {
        use mlist::RowAction::*;
        let row = self.mlist.rows.get(index)?;
        Some(match action {
            Delete => "delete", Star if row.flagged => "unstar", Star => "star",
            Read if row.unread => "read!", Read => "unread!", Archive => "archive", Tag => "tag",
            Spam if mail::acting_role(self.open.as_deref().unwrap_or_default(), std::slice::from_ref(&row.id)) == "junk" => "notspam",
            Spam => "spam", More | CopyCode => return None,
        })
    }

    pub(super) fn copy_code(&mut self, cx: &mut Cx<'_, Msg>, text: &str) {
        self.status = if crate::platform::copy_text(text) { "Code copied.".into() } else { "Could not copy the code.".into() };
        cx.request_redraw_all();
    }

    /// A message's Copy code button: the text that showed in the block goes to the clipboard,
    /// and the toast shows the start of it.
    pub(super) fn copy_code_block(&mut self, cx: &mut Cx<'_, Msg>, text: &str) {
        self.status = if crate::platform::copy_text(text) { reader::copied_code_text(text) } else { "Could not copy the code.".into() };
        self.rx.last = format!("copy code {}", text.len());
        cx.request_redraw_all();
    }

    fn phish_rows(&self, ids: &[String]) -> Vec<(String, Option<Value>, Vec<String>)> {
        ids.iter().map(|id| {
            let mut message = self.card_message(id);
            if !self.draft_is_ours(id) { message = None; }
            let roles = message.as_ref().and_then(|m| m["mailboxIds"].as_object())
                .map(|boxes| boxes.iter().filter(|(_, on)| **on == true).map(|(key, _)| mail::mailbox_role(key)).collect())
                .unwrap_or_default();
            // Fake blob reference for eligibility only; the demo never sends a report.
            if let Some(m) = message.as_mut().filter(|m| self.demo && m["blobId"].is_null()) {
                m["blobId"] = json!("demo-message");
            }
            (id.clone(), message, roles)
        }).collect()
    }

    pub(super) fn ask_phishing(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>) {
        let address = if self.demo { "security@example.test".into() } else {
            let Some(setup) = phish::setup_from_settings() else { self.status = phishflow::NO_ADDRESS.into(); return; };
            setup.address
        };
        let plan = phishflow::plan(&self.phish_rows(&ids), &self.compose_login().0);
        if plan.ok.is_empty() {
            self.status = phishflow::nothing_text(&plan);
        } else {
            let omitted = phishflow::left_out_text(&plan);
            self.ask_open(Ask::Phish { ids: plan.ok, address, omitted });
        }
        cx.request_redraw_all();
    }

    pub(super) fn report_phishing(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, address: &str) {
        let rows = self.phish_rows(&ids);
        let active = self.compose_login().0;
        let plan = phishflow::plan(&rows, &active);
        // only the active login's own mail is reported here: a row's bare id is looked up in
        // that account alone, so it can never stand for another account's message
        if plan.ok != ids || ids.iter().any(|id| row_source(id, &active) != (None, None)) {
            self.status = "The messages changed. Review the selection and report again.".into();
            return;
        }
        let generation = mail::list_generation();
        let mut before = mail::listed_rows(&ids);
        for (id, m, _) in &rows {
            if !before.iter().any(|(_, listed)| listed["id"] == *id) {
                if let Some(m) = m { let mut m = m.clone(); m["id"] = json!(id); before.push((usize::MAX, m)); }
            }
        }
        if self.demo {
            self.phishing_landed(cx, &ids, &[], before, generation);
            return;
        }
        let Session::Live { client, .. } = &self.session else { return };
        let Some(setup) = phish::setup_from_settings().filter(|s| s.address == address) else {
            self.status = "The report address changed. Review it and report again.".into();
            return;
        };
        let c = client.clone();
        let writer = c.clone();
        // the message each row was confirmed for: the fresh copy must be that very message
        let confirmed: Vec<(String, Value)> = rows.iter().map(|(id, m, _)| (id.clone(), m.as_ref().map(|m| m["blobId"].clone()).unwrap_or_default())).collect();
        self.status = phishflow::reporting_text(ids.len());
        crate::writeq::other(crate::writeq::global(), client, move |c| {
            // Re-read inside the write queue. A second queued report or a message moved to Sent
            // since the confirmation must never send another copy.
            let real: Vec<_> = ids.iter().map(|id| json!(crate::unified::real_id(id))).collect();
            let fresh = c.get_all("Email/get", &c.account, &real, Some(&json!([
                "id", "blobId", "size", "subject", "receivedAt", "from", "to", "headers", "keywords", "mailboxIds"
            ])))?;
            let roles = c.role_ids()?;
            let mut jobs = Vec::new();
            let mut skipped = Vec::new();
            for id in ids {
                let real_id = crate::unified::real_id(&id);
                let blob = confirmed.iter().find(|(row, _)| *row == id).map(|(_, b)| b).filter(|b| b.is_string());
                let message = fresh.iter().find(|m| m["id"] == real_id && blob.is_some_and(|b| m["blobId"] == *b))
                    .filter(|m| phish::is_reportable(m, &[]) && !phish::in_own_mail(m, &roles));
                if let Some(m) = message {
                    if let Some((_, previous)) = before.iter_mut().find(|(_, previous)| previous["id"] == id) {
                        previous["mailboxIds"] = m["mailboxIds"].clone();
                        previous["keywords"] = m["keywords"].clone();
                    }
                    jobs.push(phishflow::Job::for_row(id, writer.clone(), m.clone()));
                } else {
                    skipped.push("A message no longer qualifies for reporting.".into());
                }
            }
            let result = phishflow::outcome(&setup, phishflow::report_jobs(&setup, jobs), skipped);
            Ok((result, before))
        }, move |result| { post::hop(move |sh, cx| {
            if !sh.is_live(&c) { return; }
            match result {
                Ok((out, before)) => {
                    let filed: Vec<_> = out.filed.into_iter().map(|(_, id)| id).collect();
                    crate::bodycache::with(|b| for id in filed.iter().chain(&out.not_moved) { b.remove(&c.state_key(), id); });
                    sh.phishing_landed(cx, &filed, &out.not_moved, before, generation);
                    sh.status = out.text;
                    sh.reload_folders();
                    sh.sync_list();
                }
                Err(e) => sh.status = format!("Could not report phishing: {e}"),
            }
            cx.request_redraw_all();
        }); });
    }

    fn phishing_landed(&mut self, cx: &mut Cx<'_, Msg>, filed: &[String], marked_only: &[String], mut before: Vec<(usize, Value)>, generation: u64) {
        let folder = self.open.clone().unwrap_or_default();
        let junk = mail::role_folder("junk");
        let mut deltas = Vec::new();
        before.retain(|(_, m)| m["id"].as_str().is_some_and(|id| filed.iter().any(|key| key == id)));
        for id in filed.iter().chain(marked_only) {
            mail::mark_phishing_local(id);
            self.card_links_off(id);
            if reader::phishing_reported(id) {
                crate::links_off_now();
                if self.reader.html { self.show_page(); }
            }
        }
        for id in filed {
            if let Some((_, m)) = before.iter().find(|(_, m)| m["id"] == *id) {
                let mut d = mail::count_deltas(std::slice::from_ref(m), "spam", junk.as_deref(), false, true);
                // Filing in the only mailbox it was already in still marks it read.
                if d.is_empty() { d = mail::count_deltas(std::slice::from_ref(m), "read", None, false, false); }
                mail::adjust_counts(&d);
                deltas.extend(d);
            }
            if mail::mailbox_role(&folder) != "junk" {
                mail::remove_local(std::slice::from_ref(id));
                if self.demo { self.demo_out.gone.insert(id.clone()); }
                if self.reader.guard.is_open(id) { self.close_reader(cx); } else { self.conv_drop(cx, id); }
            }
        }
        self.mlist.rebuild(mail::list_rows());
        self.folders_changed(cx);
        self.refresh_banners();
        self.record_undo(crate::undo::capture("phish", before, generation, deltas, None, false, false));
        cx.request_redraw_all();
    }

    pub(super) fn reader_source(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let Some(m) = self.rx.msg.clone().filter(|_| self.reader.is_ready() && self.reader.guard.is_open(id)) else { return };
        let guard = self.reader.guard.clone();
        // the message's own login and account (a unified-inbox row of another login or a shared
        // account), never the active login's account
        let row = self.row_client(id);
        let id = id.to_string();
        let done = move |sh: &mut Shell, cx: &mut Cx<'_, Msg>, res: Result<(String, Arc<Vec<u8>>), String>| {
            if sh.reader.guard != guard || sh.view != RailItem::Mail || !sh.reader.is_ready() { return; }
            match res {
                Ok((text, raw)) => {
                    let (shown, cut) = reader::source_shown(&text);
                    sh.reader.replace_body_text(shown, true);
                    sh.reader.html = false;
                    reader::source_opened(&id, raw, text, cut, None);
                    sh.status.clear();
                    sh.refresh_banners();
                }
                Err(e) => sh.status = format!("Could not read message source: {e}"),
            }
            cx.request_redraw_all();
        };
        match &self.session {
            Session::Live { client, .. } => {
                let Some(blob) = m["blobId"].as_str().map(String::from) else { return };
                let Some(c) = row else { return };
                let session = client.clone();
                self.status = "Loading message source…".into();
                std::thread::spawn(move || {
                    let res = c.download(&blob, "message.eml", "message/rfc822")
                        .map(|raw| (String::from_utf8_lossy(&raw).into_owned(), Arc::new(raw)));
                    post::hop(move |sh, cx| if sh.is_live(&session) { done(sh, cx, res); });
                });
            }
            Session::Demo { .. } => {
                let text = super::reading::demo_eml(&m);
                let raw = Arc::new(text.as_bytes().to_vec());
                done(self, cx, Ok((text, raw)));
            }
            _ => {}
        }
    }

    pub(super) fn close_reader_source(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        if reader::close_source(false).is_none() { return false; }
        if let Some(m) = self.rx.msg.as_ref() {
            let (text, _) = rp::body_of(m);
            self.reader.replace_body_text(&text, false);
        }
        self.reader.html = crate::current_state().is_some_and(|state| state.0) && self.web.is_some();
        if self.reader.html { self.show_page(); }
        self.refresh_banners();
        cx.request_redraw_all();
        true
    }

    pub(super) fn forward_attachment(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let Some(m) = self.rx.msg.clone().filter(|_| self.reader.is_ready() && self.reader.guard.is_open(id)) else { return };
        let Some(blob) = m["blobId"].as_str().or(self.demo.then_some("demo-message")) else { return };
        let subject = crate::compose::forward_subject(m["subject"].as_str().unwrap_or_default());
        let attachment = jmap::Attachment {
            blob_id: blob.into(), name: crate::dlnames::forward_name(&m), mime: "message/rfc822".into(),
            size: m["size"].as_u64().unwrap_or(0) as usize,
        };
        // from the message's own login and account; the demo attaches it as it is
        let source = match &self.session { Session::Live { .. } => match self.row_client(id) { Some(c) => Some(c), None => return }, _ => None };
        self.compose_forward_attachment(cx, &subject, attachment, source);
    }

    pub(super) fn reader_files(&mut self, cx: &mut Cx<'_, Msg>, id: &str, index: Option<usize>) {
        let Some(m) = self.rx.msg.as_ref().filter(|_| self.reader.is_ready() && self.reader.guard.is_open(id)) else { return };
        let file = match index {
            Some(i) => self.att_value(i),
            None => Some(json!({"name": reader::eml_export_name(m), "type": "message/rfc822", "blobId": m["blobId"]})),
        };
        let Some(file) = file else { return };
        let at = self.pointer;
        let id = id.to_string();
        let guard = self.reader.guard.clone();
        let done = move |sh: &mut Shell, cx: &mut Cx<'_, Msg>, folders: Result<(String, bool, Vec<(String, String, i32)>), String>| {
            if sh.view != RailItem::Mail || sh.reader.guard != guard || sh.menu.is_some() || sh.modal_open() { return; }
            match folders {
                Ok((account, draft, folders)) => {
                    let mut items = vec![Item::new(Pick::Do(Cmd::SaveFile(file.clone(), account.clone(), draft, None)), "My files").icon(icons::FOLDER)];
                    items.extend(folders.into_iter().take(250).map(|(folder, name, depth)| Item::new(
                        Pick::Do(Cmd::SaveFile(file.clone(), account.clone(), draft, Some(folder))),
                        format!("{}{}", "  ".repeat(depth.max(0) as usize), menu::escape_access(&name))).icon(icons::FOLDER)));
                    sh.status.clear();
                    sh.mail_menu_w(cx, at, vec![id], items, 230.0);
                }
                Err(e) => sh.status = format!("Could not read Files folders: {e}"),
            }
            cx.request_redraw_all();
        };
        if self.demo {
            done(self, cx, Ok(("demo".into(), false, vec![("projects".into(), "Projects".into(), 0)])));
        } else if let Session::Live { client, .. } = &self.session {
            let c = client.clone();
            self.status = "Loading Files folders…".into();
            std::thread::spawn(move || {
                let result = reader::load_files(&c);
                post::hop(move |sh, cx| if sh.is_live(&c) { done(sh, cx, result); });
            });
        }
    }

    pub(super) fn reader_save_file(&mut self, id: &str, file: Value, account: String, draft: bool, parent: Option<String>) {
        if !self.reader.guard.is_open(id) { return; }
        if self.demo { self.status = "Saved to Files (demo).".into(); return; }
        let Session::Live { client, .. } = &self.session else { return };
        // read through the message's own login and account, filed in the active login's Files
        let Some(from) = self.row_client(id) else { self.status = "Could not save to Files: that account is not connected.".into(); return };
        let c = client.clone();
        self.status = "Saving to Files…".into();
        std::thread::spawn(move || {
            let res = reader::save_to_files(&c, &from, &file, (&account, draft), parent.as_deref());
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                if res.is_ok() { sh.files_load(true); }
                sh.status = match res { Ok(()) => "Saved to Files.".into(), Err(e) => format!("Could not save to Files: {e}") };
                cx.request_redraw_all();
            });
        });
    }

    pub(super) fn can_reader_files(&self) -> bool {
        self.demo || matches!(&self.session, Session::Live { client, .. } if client.has("urn:ietf:params:jmap:filenode"))
    }

    fn rules_subject(&self, id: &str) -> Option<quick_rules::Subject> {
        if !self.reader.is_ready() || !self.reader.guard.is_open(id) || !self.draft_is_ours(id) { return None; }
        let subject = if self.demo {
            quick_rules::subject_of(self.rx.msg.as_ref()?, &self.me())
        } else {
            reader::rule_subject()?
        };
        (!subject.senders.is_empty()).then_some(subject)
    }

    pub(super) fn reader_rules(&mut self, cx: &mut Cx<'_, Msg>, id: &str, folders_for: Option<&str>) {
        use quick_rules::Preset;
        let Some(subject) = self.rules_subject(id) else { self.status = "No rules are available for this sender.".into(); return; };
        let apply = |p| Pick::Do(Cmd::SaveRule(quick_rules::preset_rule(&p, &subject, &quick_rules::new_id())));
        let items = if let Some(kind) = folders_for {
            let folders = reader::folder_rows();
            folders.iter().filter(|(key, _, _, role)| !key.is_empty() && !matches!(role.as_str(), "trash" | "junk" | "drafts" | "sent"))
                .map(|(key, name, _, _)| {
                    let path = quick_rules::sieve_path(&folders, key);
                    let folder = quick_rules::Folder { id: key.clone(), path: path.clone(), name: name.clone() };
                    let preset = match kind { "domain" => Preset::MoveDomain(folder), "list" => Preset::MoveList(folder), _ => Preset::MoveSender(folder) };
                    Item::new(apply(preset), menu::escape_access(&path)).icon(icons::FOLDER)
                }).collect()
        } else {
            let mut items = vec![
                Item::new(Pick::Do(Cmd::RuleFolders("sender")), "Always move from sender…").icon(icons::MOVE_TO),
                Item::new(apply(Preset::MarkRead), "Always mark as read").icon(icons::UNREAD),
            ];
            if subject.domain.is_some() { items.push(Item::new(Pick::Do(Cmd::RuleFolders("domain")), "Always move from sender’s domain…").icon(icons::MOVE_TO)); }
            if subject.list_id.is_some() { items.push(Item::new(Pick::Do(Cmd::RuleFolders("list")), "Always move this mailing list…").icon(icons::MOVE_TO)); }
            items.extend(crate::tags::defs().into_iter().map(|t| {
                let label = menu::escape_access(&format!("Always tag with {}", t.label));
                Item::new(apply(Preset::Tag { id: t.id, name: t.label }), label).icon(icons::TAG)
            }));
            items
        };
        self.mail_menu_w(cx, self.pointer, vec![id.into()], items, 265.0);
    }

    pub(super) fn ask_block_sender(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let Some(subject) = self.rules_subject(id) else { self.status = "No rules are available for this sender.".into(); return; };
        let Some(junk) = reader::junk_folder() else { self.status = "No Junk folder is available.".into(); return; };
        let rule = quick_rules::preset_rule(&quick_rules::Preset::Block(junk), &subject, &quick_rules::new_id());
        self.ask_open(Ask::BlockSender { id: id.into(), sender: quick_rules::sender_name(&subject), rule });
        cx.request_redraw_all();
    }

    pub(super) fn save_reader_rule(&mut self, cx: &mut Cx<'_, Msg>, id: &str, rule: Value) {
        if self.rules_subject(id).is_none() { return; }
        if self.demo { self.status = format!("Rule saved (demo): {}", rule["name"].as_str().unwrap_or_default()); return; }
        let Session::Live { client, .. } = &self.session else { return };
        let c = client.clone();
        self.status = "Saving rule…".into();
        super::settings_view::server_queue(Box::new(move || {
            let res = quick_rules::save(&c, &rule);
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                sh.status = res.unwrap_or_else(|e| format!("Could not save the rule: {e}"));
                sh.settings_server_load();
                cx.request_redraw_all();
            });
        }));
        cx.request_redraw_all();
    }

    pub(super) fn add_message_sender(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let Some(m) = self.rx.msg.as_ref().filter(|_| self.reader.is_ready() && self.reader.guard.is_open(id)) else { return };
        let sender = &m["from"][0];
        let Some(address) = sender["email"].as_str().filter(|e| reader::valid_email(e)) else { return };
        let name = sender["name"].as_str().unwrap_or_default().to_string();
        self.add_sender_contact(cx, name, address.into());
    }

    pub(super) fn add_sender_contact(&mut self, cx: &mut Cx<'_, Msg>, name: String, address: String) {
        if self.contacts.page.as_ref().is_some_and(|p| p.editing()) {
            self.ask_open(Ask::ReplaceContact { name, address });
        } else {
            self.open_sender_contact(&name, &address);
        }
        cx.request_redraw_all();
    }

    pub(super) fn open_sender_contact(&mut self, name: &str, address: &str) {
        self.open_contacts();
        if let Some(page) = self.contacts.page.as_mut() { page.start_new_for(name, address); }
    }
}
