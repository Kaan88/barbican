//! Copy a frozen menu selection to a folder in another connected account.
use super::*;
use super::winmenu::WinMenu;
use super::mail_transfer::{progress_for, JobKind};
use super::reading::Cmd;
use mdshared_ui::submenu::MarkedNode;
use crate::{copymsg, unified};
use std::sync::atomic::Ordering;

type Clients = std::collections::HashMap<String, Arc<jmap::Client>>;

impl Shell {
    fn copy_selection(&self, ids: &[String]) -> (Vec<(String, copymsg::Place)>, Clients) {
        let active = unified::active_user();
        let clients: Clients = unified::connected().into_iter().collect();
        let items = ids.iter().filter_map(|id| {
            let login = mail::owner(id).unwrap_or_else(|| active.clone());
            let account = mail::shared_account(id).or_else(|| clients.get(&login).map(|c| c.account.clone()))?;
            Some((unified::real_id(id).into(), copymsg::Place { login, account }))
        }).collect();
        (items, clients)
    }

    fn copy_targets(&self, ids: &[String]) -> Vec<(copymsg::Place, String)> {
        if self.demo {
            return demo::accounts().into_iter().enumerate().filter(|(i, _)| self.demo_login(*i) != mail::view_login()).map(|(i, account)|
                (copymsg::Place { login: self.demo_login(i), account: account.id }, account.name)).collect();
        }
        let (items, clients) = self.copy_selection(ids);
        let mut targets = Vec::new();
        for (login, c) in &clients {
            let mut accounts = vec![c.account.clone()];
            accounts.extend(unified::shared_accounts(&c.session, &c.account));
            for account in accounts {
                let place = copymsg::Place { login: login.clone(), account };
                let info = &c.session["accounts"][&place.account];
                if info["isReadOnly"] == true || !items.iter().any(|(_, source)| {
                    source.account != place.account || clients.get(&source.login).is_none_or(|src| src.base != c.base)
                }) {
                    continue;
                }
                let label = if place.account == c.account {
                    login.clone()
                } else {
                    format!("{} ({login})", info["name"].as_str().unwrap_or(&place.account))
                };
                targets.push((place, label));
            }
        }
        targets.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.account.cmp(&b.0.account)));
        targets
    }

    /// Each writable account opens a folder level whose load belongs to this cascade.
    pub(super) fn copy_rows(&self, ids: &[String]) -> Vec<MarkedNode<Pick>> {
        self.copy_targets(ids).into_iter().map(|(place, name)| {
            let row = Item::new(Pick::Do(Cmd::CopyFolders(place)), menu::escape_access(&name)).icon(icons::FOLDER);
            MarkedNode::lazy(row, "Loading…").when_empty("No writable folders")
        }).collect()
    }

    pub(super) fn load_copy_children(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some((generation, wanted)) = self.menu.as_mut().and_then(WinMenu::take_wanted) else { return };
        for request in wanted {
            let Pick::Do(Cmd::CopyFolders(place)) = request.id else { continue };
            let path = request.path;
            if self.demo {
                let result = demo::accounts().iter().position(|a| a.id == place.account)
                    .map(|i| copymsg::folder_choices(&demo::mailboxes(i))).ok_or("Account unavailable".into());
                self.copy_folder_choices(cx, &generation, &path, place, result);
            } else if let Some(client) = unified::cached(&place.login) {
                let generation = generation.clone();
                std::thread::spawn(move || {
                    let result = unified::mailboxes_of(&client, &place.account).map(|boxes| copymsg::folder_choices(&boxes));
                    post::hop(move |sh, cx| sh.copy_folder_choices(cx, &generation, &path, place, result));
                });
            } else {
                self.copy_folder_choices(cx, &generation, &path, place, Err("Account unavailable".into()));
            }
        }
    }

    fn copy_folder_choices(&mut self, cx: &mut Cx<'_, Msg>, generation: &Arc<()>, path: &[usize], place: copymsg::Place, result: Result<copymsg::Choices, String>) {
        let Some(WinMenu::Tree(cascade, current)) = self.menu.as_mut() else { return };
        if !Arc::ptr_eq(current, generation) { return; }
        let changed = match result {
            Ok(choices) => cascade.set_children(path, choices.into_iter().map(|(mailbox, name, depth)| {
                let dest = copymsg::Dest { place: place.clone(), mailbox };
                let label = format!("{}{name}", "\u{2002}".repeat(depth));
                MarkedNode::new(Item::new(Pick::Do(Cmd::CopyTo(dest)), menu::escape_access(&label)).icon(icons::FOLDER))
            })),
            Err(_) => cascade.set_failed(path, "Could not load folders"),
        };
        if changed { cx.request_redraw_all(); }
    }

    pub(super) fn ask_copy_messages(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, dest: copymsg::Dest, expand: bool) {
        if expand {
            let (again, target) = (ids.clone(), dest.clone());
            if self.with_complete_rows(cx, &ids, move |sh, cx| sh.ask_copy_messages(cx, again, target, true)) { return; }
        }
        let conversations = (expand && mail::all_conversation_rows(&ids)).then_some(ids.len());
        let ids = if expand { mail::action_ids(&ids) } else { ids };
        if let Some(conversations) = conversations.filter(|n| ids.len() > 1 || *n > 1) {
            self.ask_open(super::folder_menu::Ask::CopyConversation { ids, dest, generation: mail::list_generation(), conversations });
            cx.request_redraw_all();
        } else {
            self.copy_messages(cx, ids, dest);
        }
    }

    pub(super) fn copy_messages(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, dest: copymsg::Dest) {
        let Some(ids) = super::reading::still_here(&ids, |id| mail::has_email(id) || self.card_is_here(id)
            || self.rx.msg.as_ref().is_some_and(|m| m["id"] == id)) else { return };
        if self.demo {
            self.status = "Demo: the selected messages would be copied; the originals stay here.".into();
            return cx.request_redraw_all();
        }
        let Session::Live { client: active, .. } = &self.session else { return };
        let active = active.clone();
        if !self.copy_targets(&ids).iter().any(|(place, _)| *place == dest.place) {
            self.status = "That destination is no longer available.".into();
            return;
        }
        let (mut items, clients) = self.copy_selection(&ids);
        let Some(dst) = clients.get(&dest.place.login).cloned() else { return };
        let missing = ids.len() - items.len();
        // Some servers share the same account with multiple logins. Do not copy into itself.
        for (_, place) in &mut items {
            if place.account == dest.place.account && clients.get(&place.login).is_some_and(|src| src.base == dst.base) {
                place.login.clone_from(&dest.place.login);
            }
        }
        let plan = copymsg::plan(&items, &dest.place);
        let login = dest.place.login.clone();
        let Some(cancel) = self.start_transfer(JobKind::Copy) else { return cx.request_redraw_all() };
        cx.request_redraw_all();
        std::thread::spawn(move || {
            let res = (|| {
                let connected = |login: &str, candidate: &Arc<jmap::Client>| {
                    unified::cached(login).is_some_and(|current| Arc::ptr_eq(&current, candidate) && !current.is_rejected())
                };
                if !connected(&dest.place.login, &dst) { return Err("The destination account is no longer connected."); }
                let side = |login: &str| clients.get(login).filter(|client| connected(login, client))
                    .map(|c| c.as_ref() as &dyn copymsg::Side);
                let mut progress = progress_for(&cancel);
                let mut cancelled = false;
                let mut report = copymsg::run_with_progress(&plan, &dest, dst.as_ref(), &side, true, |done, total| {
                    progress(done + missing, total + missing);
                    cancelled = done < total && cancel.load(Ordering::Relaxed);
                    !cancelled
                });
                report.failed.extend((0..missing).map(|_| (String::new(), "The source account is not connected.".into())));
                let summary = copymsg::summary(&report, true);
                Ok(if cancelled { format!("Copy cancelled. {summary}") } else { summary })
            })();
            post::hop(move |sh, cx| {
                crate::ctxmenu::folders_changed(&login);
                if !sh.finish_transfer(&cancel) { return; }
                cx.request_redraw_all();
                if !sh.is_live(&active) { return; }
                sh.status = res.unwrap_or_else(|e| format!("Could not copy: {e}"));
                sh.reload_folders_from(true);
                sh.sync_list();
            });
        });
    }
}
