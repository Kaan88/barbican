//! Folder import/export and the follow-up on the exact messages written to disk.
use super::*;
use super::folder_menu::{Ask, FCmd};
use crate::mailexport::{self, MsgRef};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) enum Job {
    Export(Arc<AtomicBool>),
    Import,
}

impl Shell {
    pub(super) fn folder_transfer_menu(&mut self, cx: &mut Cx<'_, Msg>, id: &str, exporting: bool, at: (f32, f32)) {
        let cmd = if exporting { FCmd::ExportAs } else { FCmd::ImportFiles };
        let (heading, first, second, glyph) = if exporting {
            ("Export messages", "EML files (.zip)…", "Mailbox (.mbox)…", mdshared_ui::glyph::DOWNLOAD)
        } else {
            ("Import messages", "Choose .eml or .mbox files…", "Keep MBOX folders…", icons::FOLDER)
        };
        let mut m = Menu::new_marked(vec![
            Item::new(Pick::Folder(cmd(id.into(), false)), heading).heading(),
            Item::new(Pick::Folder(cmd(id.into(), false)), first).icon(glyph).into(),
            Item::new(Pick::Folder(cmd(id.into(), true)), second).icon(glyph).into(),
        ], at.0, at.1, false).min_width(220.0);
        m.set_high_contrast(cx.high_contrast());
        self.menu = Some(m);
    }

    pub(super) fn cancel_folder_export(&mut self) {
        if let Some(Job::Export(cancel)) = &self.fm.transfer {
            cancel.store(true, Ordering::Relaxed);
            self.status = "Cancelling export…".into();
        }
    }

    pub(super) fn export_folder(&mut self, _cx: &mut Cx<'_, Msg>, id: String, mbox: bool) {
        if self.fm.transfer.is_some() { return; }
        let name = self.tree.label(&Key::Folder(id.clone()));
        let ext = if mbox { "mbox" } else { "zip" };
        let suggested = format!("{}.{ext}", mailexport::safe_name(&name, "Mail", 80));
        let Some(path) = crate::automation::save_file(&suggested, "Mail export", &[ext]) else { return };
        let from = match &self.session {
            Session::Live { client, .. } => Some(client.clone()),
            Session::Demo { .. } => None,
            _ => return,
        };
        let demo_account = self.active;
        let demo_now = self.demo_now;
        let after = crate::dlnames::post_export();
        let cancel = Arc::new(AtomicBool::new(false));
        self.fm.transfer = Some(Job::Export(cancel.clone()));
        self.status = format!("Exporting {name}…");
        std::thread::spawn(move || {
            let result = if let Some(c) = &from {
                mailexport::list_entries(c, &id).and_then(|entries| mailexport::save_archive(entries, &path, mbox,
                    &mut |m| c.download_capped(&c.account, &m.blob_id, "message/rfc822", mailexport::MAX_MESSAGE),
                    &cancel, &mut |_, _| {}))
            } else {
                let page = demo::page(demo_account, &id, 0, demo::total(demo_account, &id), demo_now);
                let entries = page.emails.iter().filter_map(|m| {
                    let id = m["id"].as_str()?.to_string();
                    let keywords = m["keywords"].as_object().into_iter().flatten()
                        .filter(|(_, v)| **v == true).map(|(k, _)| k.clone()).collect();
                    Some((id.clone(), MsgRef { blob_id: id, keywords, received_at: m["receivedAt"].as_str().map(String::from),
                        subject: m["subject"].as_str().unwrap_or_default().into() }))
                }).collect();
                mailexport::save_archive(entries, &path, mbox, &mut |m| Ok(format!(
                    "Message-ID: <{}@example.test>\r\nSubject: {}\r\n\r\nDemo export.\r\n", m.blob_id, m.subject
                ).into_bytes()), &cancel, &mut |_, _| {})
            };
            post::hop(move |sh, cx| {
                sh.fm.transfer = None;
                let same = match &from {
                    Some(c) => sh.is_live(c),
                    None => matches!(sh.session, Session::Demo { account } if account == demo_account),
                };
                if !same { return; }
                match result {
                    Ok((out, ids)) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        let summary = mailexport::summary(&out, &name);
                        sh.status = summary.clone();
                        if let Some(action) = after.filter(|_| !ids.is_empty()) {
                            if sh.fm.ask.is_none() {
                                sh.ask_open(Ask::AfterFolderExport { folder: id, ids, action, summary });
                            } else {
                                sh.status.push_str(". After export was skipped because another confirmation is open.");
                            }
                        }
                    }
                    Err(e) => sh.status = format!("Could not export: {e}"),
                }
                cx.request_redraw_all();
            });
        });
    }

    pub(super) fn import_folder(&mut self, id: String, keep: bool) {
        if self.fm.transfer.is_some() { return; }
        let Some(files) = crate::automation::pick_filtered_files("Email and mailbox files", &["eml", "mbox", "mbx", "mbs"]) else { return };
        if files.is_empty() { return; }
        if files.iter().any(|p| !p.extension().and_then(|x| x.to_str()).is_some_and(|x|
            matches!(x.to_ascii_lowercase().as_str(), "eml" | "mbox" | "mbx" | "mbs"))) {
            self.status = "Choose .eml or .mbox files to import.".into();
            return;
        }
        let Session::Live { client, .. } = &self.session else {
            self.status = "Sign in to import messages into a folder.".into();
            return;
        };
        let c = client.clone();
        self.fm.transfer = Some(Job::Import);
        self.status = "Importing messages…".into();
        crate::writeq::other(crate::writeq::global(), client,
            move |c| crate::mailimport::import_files(c, &id, &files, keep, |_, _| {}),
            move |res| {
                post::hop(move |sh, cx| {
                    sh.fm.transfer = None;
                    if !sh.is_live(&c) { return; }
                    sh.status = res.unwrap_or_else(|e| format!("Could not import: {e}"));
                    sh.reload_folders_from(true);
                    sh.sync_list();
                    cx.request_redraw_all();
                });
            });
    }

    pub(super) fn after_folder_export(&mut self, cx: &mut Cx<'_, Msg>, folder: String, ids: Vec<String>, action: &'static str, summary: String) {
        let role = if action == "archive" { "archive" } else { "trash" };
        if self.demo {
            if let Some(target) = mail::role_id(role).filter(|id| id != &folder) {
                self.act(cx, ids, &format!("move:{target}"));
            }
            return;
        }
        let Session::Live { client, .. } = &self.session else { return };
        let c = client.clone();
        self.status = "Moving saved messages…".into();
        crate::writeq::other(crate::writeq::global(), client,
            move |c| mailexport::move_saved(c, &folder, &ids, role),
            move |res| {
                post::hop(move |sh, cx| {
                    if !sh.is_live(&c) { return; }
                    sh.status = match res {
                        Ok(n) => format!("{summary}. {n} moved to {}.", if role == "trash" { "Trash" } else { "Archive" }),
                        Err(e) => format!("{summary}. Could not finish moving messages: {e}"),
                    };
                    sh.reload_folders_from(true);
                    sh.sync_list();
                    cx.request_redraw_all();
                });
            });
    }
}
