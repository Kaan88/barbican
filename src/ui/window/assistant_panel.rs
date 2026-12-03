//! Docked assistant panel and the bridge between its transcript and the assistant core.
mod log;
mod render;
mod view;
#[cfg(test)]
mod tests;
use log::{Log, ReplyTarget, Row};
use super::*;
use crate::assistant::{
    self as ai, config, context, conversation::{AnswerEvent, Approval, Conversation},
    tools::{self, Host, mail::{Login, Mail, MessageId}}, Cancel,
};
use mdshared_ui::{controls::button, textarea::{Area, TabKey, TextArea}, theme::Palette};
use ai::prompts::{self, MenuItem};
use std::sync::mpsc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DraftAction { Reply, ReplyAll, Forward, New, Copy }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Prompt, Transcript, Send, Stop, Close, Reset, Settings, Actions, Provider, Effort, ClearSelection, Chip(usize),
    Skip(usize), Approve(usize), Step(usize), Found(usize, usize), Draft(usize, usize, DraftAction),
    Copy(usize), Link(usize),
}

struct Run {
    id: Arc<()>,
    cancel: Cancel,
    approval_scope: Cancel,
}

pub(super) struct Panel {
    pub open: bool,
    prompt: TextArea,
    settings: config::Settings,
    providers: Vec<config::Provider>,
    preferred: Option<String>,
    log: Log,
    run: Option<Run>,
    conversation: Option<Conversation>,
    reply: Option<ReplyTarget>,
    selection: Option<Passage>,
    view: view::View,
}

struct Passage {
    reader_row: String,
    source_row: String,
    subject: String,
    text: String,
    message: Option<Arc<Value>>,
    identity: Option<MessageId>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            open: false,
            prompt: crate::ui::caret::style(TextArea::new()).tab_key(TabKey::MoveFocus)
                .menu_look(crate::ui::elevation::menu_look()).timer_name("mdmail.area.assistant"),
            settings: config::Settings::default(), providers: vec![], preferred: None,
            log: Log::default(), run: None, conversation: None, reply: None, selection: None,
            view: view::View::default(),
        }
    }
}

impl Panel {
    fn configure(&mut self, settings: config::Settings) {
        if self.settings.default_provider != settings.default_provider || self.settings.claude_model != settings.claude_model {
            self.preferred = None;
        }
        self.providers = config::available_providers(&settings);
        self.settings = settings;
    }

    pub(super) fn preferred_width(&self, saved: Option<f32>) -> f32 {
        self.view.drag_width().or(saved).unwrap_or(layout::ASSISTANT_DEFAULT)
    }

    fn provider(&self) -> Option<config::Provider> {
        config::pick_provider(&self.settings, self.preferred.as_deref())
    }

    fn stop(&mut self) {
        if let Some(run) = &self.run { run.cancel.cancel(); }
        self.deny_approvals();
    }

    fn deny_approvals(&mut self) {
        if let Some(run) = &self.run { run.approval_scope.cancel(); }
        while let Some(i) = self.log.pending { self.log.answer(i, false); }
        self.view.pressed = None;
    }

    fn accepts_approval(&self) -> bool {
        self.open && self.run.as_ref().is_none_or(|r| !r.cancel.is_cancelled() && !r.approval_scope.is_cancelled())
    }

    fn hide(&mut self) {
        self.stop();
        self.open = false;
        self.view.hide();
    }

    fn message_changed(&mut self) {
        self.deny_approvals();
        self.selection = None;
        self.view.invalidate_geometry();
    }

    pub(super) fn reset(&mut self) {
        self.stop();
        *self = Self::default();
    }

    fn new_chat(&mut self) {
        self.stop();
        self.run = None;
        self.conversation = None;
        self.reply = None;
        self.log = Log::default();
        self.prompt.set_text("");
        self.view.clear_log();
        self.view.focus = Some(Hit::Prompt);
    }

    fn event(&mut self, event: AnswerEvent) {
        let event = match event {
            AnswerEvent::Approval(mut card) if !self.accepts_approval() => {
                if let Some(reply) = card.reply.take() { let _ = reply.send(false); }
                return;
            }
            event => event,
        };
        if let AnswerEvent::Step { result, .. } = &event {
            if let Some(target) = &result.draft_target {
                self.reply = Some(target.clone());
            }
        }
        self.log.event(event, self.reply.as_ref());
    }
}

impl Drop for Panel {
    fn drop(&mut self) { self.stop(); }
}

fn step_label(name: &str) -> &str {
    match name {
        "search_mail" => "Searched your mail",
        "read_message" => "Read a message",
        "list_folders" => "Looked at your folders",
        "search_contacts" => "Searched your contacts",
        "list_events" => "Checked your calendar",
        "list_tasks" => "Checked your tasks",
        "list_calendars" => "Looked at your calendars",
        "list_messages" => "Listed a folder",
        "read_attachment" => "Read an attachment",
        "list_accounts" => "Looked at your accounts",
        "list_tags" => "Looked at your tags",
        "list_address_books" => "Looked at your address books",
        "get_contact" => "Read a contact",
        "list_mailing_lists" => "Looked at your mailing lists",
        "open_message" => "Opened a message",
        "show_folder" => "Showed a folder",
        "open_address_book" => "Opened the address book",
        "jmap_accounts" => "Looked at your JMAP accounts",
        "jmap_request" => "Asked the JMAP server",
        "jmap_download" => "Downloaded from the JMAP server",
        name => name,
    }
}

fn visible_text(text: &str) -> String {
    static TOOL_TAGS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let escaped = TOOL_TAGS.get_or_init(|| regex::Regex::new(r"(?i)(<\s*)\\(/\s*(?:attachment|all-headers))").unwrap());
    escaped.replace_all(&context::restore_tags(text), "$1$2").into_owned()
}

type Sources = Vec<(String, Arc<jmap::Client>)>;

fn row_identity<'a>(row: &str, sources: &'a Sources) -> Option<(MessageId, &'a jmap::Client)> {
    let (user, shared, email) = crate::unified::parse_row(row).or_else(|| Some((sources.first()?.0.as_str(), None, row)))?;
    let (_, client) = sources.iter().find(|(name, _)| name == user)?;
    let id = MessageId { login: Login::id_for(client), account: shared.unwrap_or(&client.account).into(), id: email.into() };
    Some((id, client))
}

fn reader_draft_target(wanted: &MessageId, loaded: &MessageId, original: &Value, client: &jmap::Client) -> Option<ReplyTarget> {
    if loaded != wanted { return None; }
    ReplyTarget::verified(wanted.clone(), original, &client.scoped(&wanted.account), false)
}

struct AppMail {
    generation: u64,
    list: Vec<(String, Arc<jmap::Client>, Arc<Login>)>,
}

impl AppMail {
    fn new(generation: u64, sources: Sources) -> Self {
        let list = sources.into_iter().map(|(user, c)| {
            let login = Arc::new(Login::new(c.scoped(&c.account)));
            (user, c, login)
        }).collect();
        Self { generation, list }
    }

    fn active(&self) -> bool { app::is_current(self.generation) }

    fn memory_client(&self) -> Result<&jmap::Client, String> {
        let (user, client, _) = self.list.first().ok_or(tools::LOGGED_OUT)?;
        if !self.active() || client.is_rejected() || !crate::unified::cached_client(user).is_some_and(|c| Arc::ptr_eq(client, &c)) {
            return Err(tools::LOGGED_OUT.into());
        }
        Ok(client)
    }
}

impl Mail for AppMail {
    fn logins(&self) -> Vec<Arc<Login>> {
        if !self.active() { return vec![]; }
        self.list.iter().filter_map(|(user, client, login)| {
            (!client.is_rejected() && crate::unified::cached_client(user).is_some_and(|current| Arc::ptr_eq(client, &current)))
                .then(|| login.clone())
        }).collect()
    }

    fn memories(&self) -> Result<Vec<String>, String> {
        let c = self.memory_client()?;
        let key = ai::memory::account_key(&c.base, &c.username);
        ai::memory::Store::profile().notes(&key).map_err(|e| e.to_string())
    }

    fn remember(&self, note: &str) -> Result<(), String> {
        let c = self.memory_client()?;
        let key = ai::memory::account_key(&c.base, &c.username);
        ai::memory::Store::profile().add(&key, note).map_err(|e| e.to_string())
    }

    fn setting(&self, key: &str) -> Result<Value, String> {
        if !self.active() { return Err(tools::LOGGED_OUT.into()); }
        Ok(json!(settings::flag_pref(key)))
    }

    fn change_setting(&self, key: &str, old: &Value, new: &Value) -> Result<(), String> {
        let mut result = Err(tools::LOGGED_OUT.into());
        settings::with_live(|s| {
            if !self.active() { return; }
            result = s.set_assistant_flag(key, old, new);
        });
        if result.is_ok() {
            let (key, generation) = (key.to_owned(), self.generation);
            post::hop(move |sh, cx| {
                if app::is_current(generation) {
                    sh.settings_applied(cx, &key);
                    cx.request_redraw_all();
                }
            });
        }
        result
    }

    fn tags(&self) -> Vec<crate::tags::TagDef> { crate::tags::defs() }

    fn create_tag(&self, name: &str, color: &str) -> Result<String, String> {
        if !self.active() { return Err(tools::LOGGED_OUT.into()); }
        let mut result = Err(tools::LOGGED_OUT.into());
        settings::with_live(|s| {
            if !self.active() { return; }
            let mut defs = crate::tags::parse(s.prefs.get("emailKeywords"));
            result = tools::mail::new_tag(&mut defs, name, color);
            if result.is_ok() {
                s.prefs.insert("emailKeywords".into(), crate::tags::to_value(&defs));
                s.save();
            }
        });
        result
    }
}

struct UiHost {
    id: Arc<()>,
    cancel: Cancel,
    generation: u64,
    approval_scope: Cancel,
    login: String,
    sources: Vec<(String, String, String)>, // opaque id, app login, primary JMAP account
    events: Arc<std::sync::Mutex<Vec<AnswerEvent>>>,
}

impl UiHost {
    fn emit(&self, event: AnswerEvent) -> bool {
        let events = self.events.clone();
        let mut pending = events.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(AnswerEvent::Text(previous)), AnswerEvent::Text(chunk)) = (pending.last_mut(), &event) {
            previous.push_str(chunk);
            return true;
        }
        pending.push(event);
        if pending.len() > 1 { return true; }
        drop(pending);
        let id = self.id.clone();
        let generation = self.generation;
        post::hop(move |shell, cx| {
            let batch = std::mem::take(&mut *events.lock().unwrap_or_else(|e| e.into_inner()));
            if !app::is_current(generation) || !shell.ai_matches(&id) { return; }
            for event in batch { shell.ai.event(event); }
            shell.ai_redraw(cx);
        })
    }

    fn on_window(&self, f: impl FnOnce(&mut Shell, &mut Cx<'_, Msg>) -> Result<(), String> + Send + 'static) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        let id = self.id.clone();
        let cancel = self.cancel.clone();
        let generation = self.generation;
        if !post::hop(move |sh, cx| {
            let result = if cancel.is_cancelled() { Err(tools::STOPPED.into()) }
                else if !app::is_current(generation) || !sh.ai_matches(&id) { Err(tools::LOGGED_OUT.into()) }
                else { f(sh, cx) };
            let _ = tx.send(result);
        }) {
            return Err("The mdmail window was closed.".into());
        }
        self.wait(rx, &self.cancel)?
    }

    fn wait<T>(&self, rx: mpsc::Receiver<T>, signal: &Cancel) -> Result<T, String> {
        loop {
            if self.cancel.is_cancelled() || signal.is_cancelled() { return Err(tools::STOPPED.into()); }
            if !app::is_current(self.generation) { return Err(tools::LOGGED_OUT.into()); }
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(result) => return Ok(result),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("The mdmail window dismissed the request.".into()),
            }
        }
    }
}

fn approval_event(description: &str, opts: tools::Approve<'_>) -> (AnswerEvent, Option<mpsc::Receiver<bool>>) {
    let (tx, rx) = mpsc::channel();
    let event = AnswerEvent::Approval(Approval {
        description: description.into(), details: opts.details, danger: opts.danger,
        confirm_label: opts.confirm_label.unwrap_or_else(|| "Do it".into()),
        reply: opts.always.then_some(tx),
    });
    (event, opts.always.then_some(rx))
}

impl tools::Host for UiHost {
    fn approve(&self, description: &str, opts: tools::Approve<'_>, signal: &Cancel) -> bool {
        if self.cancel.is_cancelled() || self.approval_scope.is_cancelled() || signal.is_cancelled() || !app::is_current(self.generation) {
            return false;
        }
        let (event, reply) = approval_event(description, opts);
        if let Some(rx) = reply {
            return self.emit(event) && self.wait(rx, signal).unwrap_or(false);
        }
        // Automatic actions also cross the window queue before authorization. A reader switch
        // already in that queue must be able to invalidate the action before it begins.
        let signal = signal.clone();
        self.on_window(move |sh, cx| {
            if !sh.ai.accepts_approval() || signal.is_cancelled() { return Err(tools::STOPPED.into()); }
            sh.ai.event(event);
            sh.ai_redraw(cx);
            Ok(())
        }).is_ok()
    }

    fn open_message(&self, m: context::MessageRef<'_>) -> Result<(), String> {
        let (_, user, primary) = self.sources.iter().find(|(login, _, _)| login == m.login).ok_or(tools::LOGGED_OUT)?;
        let shared = (primary != m.account).then_some(m.account);
        let id = if self.login == m.login && shared.is_none() { m.id.into() }
            else { crate::unified::row_id(user, shared, m.id) };
        self.on_window(move |sh, cx| {
            sh.go_view(cx, RailItem::Mail);
            if sh.view != RailItem::Mail || sh.composer.is_some() {
                return Err("Close or park the composer to show that message.".into());
            }
            sh.open_message_with_policy(cx, &id, false, crate::reader::ASSISTANT_AUTO_RECEIPT);
            Ok(())
        })
    }

    fn show_folder(&self, login: &str, account: &str, folder: &str) -> Result<(), String> {
        if self.login != login || !self.sources.iter().any(|(l, _, a)| l == login && a == account) {
            return Err("Switch to the folder's account to show it.".into());
        }
        let folder = folder.to_owned();
        self.on_window(move |sh, cx| {
            if !mail::mailboxes().iter().any(|m| m["id"] == folder) {
                return Err("Refresh the folder list before showing that folder.".into());
            }
            sh.go_view(cx, RailItem::Mail);
            if sh.view != RailItem::Mail || sh.composer.is_some() {
                return Err("Close or park the composer to show that folder.".into());
            }
            sh.open_folder(cx, &folder);
            Ok(())
        })
    }

    fn open_contacts(&self) -> Result<(), String> {
        self.on_window(|sh, cx| {
            sh.go_view(cx, RailItem::Contacts);
            if sh.view != RailItem::Contacts { return Err("Could not switch to Contacts.".into()); }
            sh.ai_hide(cx);
            Ok(())
        })
    }

    fn compose(&self, args: &Value) -> Result<(), String> {
        if args["_prepared"]["login"] != self.login {
            return Err("Switch to the sending account to open its composer.".into());
        }
        let args = args.clone();
        self.on_window(move |sh, cx| {
            sh.assistant_compose(cx, &args)?;
            sh.ai_hide(cx);
            Ok(())
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Shortcut { Open, Focus, Close }

fn panel_shortcut(open: bool, focused: bool) -> Shortcut {
    match (open, focused) {
        (false, _) => Shortcut::Open,
        (true, false) => Shortcut::Focus,
        (true, true) => Shortcut::Close,
    }
}

impl Shell {
    pub(super) fn ai_matches(&self, id: &Arc<()>) -> bool {
        self.ai.run.as_ref().is_some_and(|r| Arc::ptr_eq(&r.id, id))
    }

    pub(super) fn ai_toggle(&mut self, cx: &mut Cx<'_, Msg>) {
        match panel_shortcut(self.ai_visible(), self.ai_has_keyboard()) {
            Shortcut::Open => self.ai_open(cx),
            Shortcut::Focus => self.ai_focus_pane(cx),
            Shortcut::Close => self.ai_hide(cx),
        }
        cx.request_redraw_all();
    }

    pub(super) fn ai_hide(&mut self, cx: &mut Cx<'_, Msg>) {
        self.ai.hide();
        self.ai_release_focus();
        crate::ui::textin::cancel_area(cx, &mut self.ai.prompt);
        cx.set_ime_focus(None);
    }

    pub(super) fn ai_release_focus(&mut self) {
        if self.focus.is_focused(Fid::Assistant) {
            if self.reader_shown() { self.focus.focus(Fid::Reader); }
            else if self.list_shown() { self.focus.focus(Fid::List); }
            else { self.focus.blur(); }
        }
    }

    pub(super) fn ai_focus_pane(&mut self, cx: &mut Cx<'_, Msg>) {
        self.declare_focus(self.frame(cx).search.is_some());
        self.focus.focus(Fid::Assistant);
        self.ai.view.focus = Some(Hit::Prompt);
        self.ai.view.reveal_pending = true;
        if !self.background {
            if let Some(id) = self.body.key_card.clone() {
                if let Some(w) = self.card_page_web(&id) { w.focus(false); }
            }
            if let Some(w) = &self.web { w.focus(false); }
        }
        self.rx.web_focus = false;
        cx.request_redraw_all();
    }

    pub(super) fn ai_leave_keyboard(&mut self, cx: &mut Cx<'_, Msg>) {
        self.ai.view.blur();
        crate::ui::textin::cancel_area(cx, &mut self.ai.prompt);
        cx.set_ime_focus(None);
    }

    pub(super) fn ai_message_changed(&mut self, cx: &mut Cx<'_, Msg>) {
        self.ai.message_changed();
        self.ai_redraw(cx);
    }

    fn ai_open(&mut self, cx: &mut Cx<'_, Msg>) {
        if !matches!(self.session, Session::Live { .. } | Session::Demo { .. })
            || self.switching || self.signing_out || self.modal_open() || self.cal_modal() { return; }
        let settings = if self.demo {
            config::Settings {
                openai_base_url: "http://127.0.0.1:1/v1".into(), openai_model: "Demo".into(),
                claude_local: true, ..Default::default()
            }
        } else { config::Settings::load() };
        if settings.hidden { return; }
        if self.view != RailItem::Mail { self.go_view(cx, RailItem::Mail); }
        if self.view != RailItem::Mail || self.composer.is_some() { return; }
        self.menu = None;
        self.ai.configure(settings);
        self.ai.open = true;
        self.ai.view.invalidate_geometry();
        if self.ai.run.is_some() { self.ai_wake(cx); }
        self.ai_focus_pane(cx);
    }

    pub(super) fn ai_enabled(&self) -> bool {
        self.demo || !crate::ai::Config::load_local().hidden
    }

    pub(super) fn ai_passage(&mut self, cx: &mut Cx<'_, Msg>, source: String, message: Option<Value>,
        text: &str, action: prompts::PassageAsk) {
        let Some(reader) = self.reader.guard.current().map(str::to_owned) else { return; };
        if !self.ai_visible() { self.ai_open(cx); }
        if !self.ai_visible() { return; }
        let subject = message.as_ref().and_then(|m| m["subject"].as_str()).unwrap_or("").to_owned();
        let identity = if source == reader { self.shown_assistant_identity() }
            else { row_identity(&source, &self.ai_sources()).map(|(id, _)| id) };
        self.ai.selection = Some(Passage {
            reader_row: reader, source_row: source, subject, message: message.map(Arc::new),
            text: text.chars().take(context::MAX_PASSAGE).collect(),
            identity,
        });
        self.ai_focus_pane(cx);
        if let Some(prompt) = prompts::passage_prompt(action, &self.ai.settings) {
            let label = if action == prompts::PassageAsk::Explain { "Explain this" } else { "Translate this" };
            self.ai_send_text(cx, label.into(), prompt);
        }
        cx.request_redraw_all();
    }

    pub(super) fn ai_visible(&self) -> bool {
        self.ai.open && self.view == RailItem::Mail && self.composer.is_none() && !self.signed_out()
    }

    pub(super) fn ai_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        if !self.demo || !crate::automation::enabled() { return "error demo only".into(); }
        let (verb, text) = rest.split_once(' ').unwrap_or((rest, ""));
        match verb {
            "open" => { if !self.ai_visible() { self.ai_open(cx); } else { self.ai_focus_pane(cx); } }
            "send" => {
                if !self.ai_visible() { self.ai_open(cx); }
                self.ai.prompt.set_text(text);
                self.ai_send(cx);
            }
            "state" => return json!({
                "open": self.ai_visible(), "focused": self.ai_has_keyboard(), "busy": self.ai.run.is_some(),
                "approval": self.ai.log.pending.is_some(), "rows": self.ai.log.rows.len(),
                "width": self.frame(cx).assistant.w,
                "input_lines": self.ai.prompt.text().split('\n').count(),
                "menu": self.ai.view.menu.is_some(),
            }).to_string(),
            _ => return "usage: assistant open|send TEXT|state".into(),
        }
        "ok".into()
    }

    fn shown_assistant_identity(&self) -> Option<MessageId> {
        let (row, client) = crate::reader::open_client();
        let client = client?;
        if self.rx.shown_row.as_deref() != Some(row.as_str()) { return None; }
        Some(MessageId {
            login: Login::id_for(&client), account: client.account.clone(), id: crate::unified::real_id(&row).into(),
        })
    }

    fn ai_sources(&self) -> Sources {
        let Session::Live { client, user } = &self.session else { return vec![]; };
        let mut sources = crate::unified::connected_clients();
        sources.retain(|(_, c)| !Arc::ptr_eq(c, client));
        sources.insert(0, (user.clone(), client.clone()));
        sources
    }

    fn ai_send(&mut self, cx: &mut Cx<'_, Msg>) {
        let text = self.ai.prompt.text().trim().to_owned();
        if text.is_empty() { return; }
        let expanded = text.strip_prefix('/').and_then(|name| {
            config::saved_prompts(&self.ai.settings).into_iter().find(|(label, _)| label.eq_ignore_ascii_case(name.trim())).map(|(_, prompt)| prompt)
        }).unwrap_or_else(|| text.clone());
        self.ai_send_text(cx, text, expanded);
    }

    fn ai_send_text(&mut self, cx: &mut Cx<'_, Msg>, label: String, text: String) {
        if self.ai.run.is_some() || self.switching || self.signing_out { return; }
        let Some(provider) = self.ai.provider() else { return; };
        let settings = self.ai.settings.clone();
        let sources = self.ai_sources();
        if !self.demo && sources.is_empty() { return; }
        let shown = self.reader.guard.current().map(str::to_owned);
        let passage = self.ai.selection.as_ref().filter(|p| shown.as_deref() == Some(&p.reader_row));
        let visible = passage.map(|p| p.source_row.clone()).or(shown);
        let subject = passage.map(|p| p.subject.clone())
            .or_else(|| self.reader.head.as_ref().map(|h| h.subject.clone())).unwrap_or_default();
        let selection = passage.map(|p| p.text.clone()).unwrap_or_default();
        let (loaded_id, original) = if let Some(passage) = passage {
            (passage.identity.clone(), passage.message.as_deref())
        } else {
            (self.shown_assistant_identity(), self.rx.msg.as_deref())
        };
        let opened = visible.as_deref().and_then(|row| row_identity(row, &sources));
        if visible.is_some() {
            self.ai.reply = opened.as_ref().and_then(|(id, client)| {
                reader_draft_target(id, loaded_id.as_ref()?, original?, client)
            });
        }
        let opened = opened.map(|(id, _)| id);
        let conversation = self.ai.conversation.take();
        let id = Arc::new(());
        let cancel = Cancel::new();
        let generation = app::session_gen();
        let approval_scope = Cancel::new();
        self.ai.run = Some(Run { id: id.clone(), cancel: cancel.clone(), approval_scope: approval_scope.clone() });
        self.ai.prompt.set_text("");
        self.ai.prompt.close_menu();
        self.ai.selection = None;
        self.ai.log.push(Row::User { text: label, passage: selection.clone() });
        self.ai.view.focus = Some(Hit::Prompt);
        self.ai_wake(cx);
        let demo = self.demo;
        std::thread::spawn(move || {
            if demo {
                let host = Arc::new(UiHost { id: id.clone(), cancel: cancel.clone(), generation, approval_scope, login: String::new(), sources: vec![], events: Default::default() });
                demo_answer(host, &text, &cancel);
                ai_finished(id, generation, None);
                return;
            }
            if cancel.is_cancelled() || !app::is_current(generation) {
                ai_finished(id, generation, conversation);
                return;
            }
            let identity = sources[0].1.username.clone();
            let mut convo = conversation.unwrap_or_else(|| Conversation::new(settings.clone(), &identity));
            convo.settings.effort = settings.effort;
            convo.settings.openai_key = settings.openai_key;
            convo.settings.anthropic_key = settings.anthropic_key;
            convo.settings.claude_path = settings.claude_path;
            let mail = Arc::new(AppMail::new(generation, sources));
            let routes: Vec<_> = mail.list.iter().map(|(user, c, l)| (l.id.clone(), user.clone(), c.account.clone())).collect();
            let host = Arc::new(UiHost { id: id.clone(), cancel: cancel.clone(), generation, approval_scope,
                login: routes[0].0.clone(), sources: routes, events: Default::default() });
            let ctx = tools::Ctx::new(&convo.settings, host.clone(), mail, cancel);
            let open = opened.as_ref().map(|message| context::OpenMessage { message: message.message(), subject: &subject });
            let _ = convo.send(&provider, &ctx, &text, open, &selection, |event| { host.emit(event); });
            ctx.invalidate();
            ai_finished(id, generation, Some(convo));
        });
        cx.request_redraw_all();
    }
}

fn ai_finished(id: Arc<()>, generation: u64, conversation: Option<Conversation>) {
    post::hop(move |sh, cx| {
        if !app::is_current(generation) || !sh.ai_matches(&id) { return; }
        sh.ai.stop();
        sh.ai.run = None;
        sh.ai.conversation = conversation;
        if matches!(sh.ai.view.focus, Some(Hit::Stop | Hit::Approve(_) | Hit::Skip(_))) {
            sh.ai.view.focus = Some(Hit::Prompt);
        }
        sh.folders_changed(cx); // a tool may have added a local tag
        cx.request_redraw_all();
    });
}

/// Mockshot samples use the same card callback and approval gate as a provider's tool call.
/// All state lives in the demo profile and no provider is contacted.
fn demo_answer(host: Arc<UiHost>, text: &str, cancel: &Cancel) {
    let prompt = text.to_ascii_lowercase();
    if prompt.contains("send an email") {
        host.emit(AnswerEvent::Text("I prepared the review update. Please check the recipients and text below.".into()));
        if host.approve("Send the review update", tools::Approve {
            name: "send_message",
            details: Some("To: review@example.test
Subject: Project review

The project review is on Thursday.".into()),
            confirm_label: Some("Send email".into()), always: true, danger: true,
        }, cancel) {
            host.emit(AnswerEvent::Text("The demo recorded your approval.".into()));
        }
    } else if prompt.contains("tag") {
        let settings = config::Settings { actions: config::Actions::Ask, ..Default::default() };
        let ctx = tools::Ctx::new(&settings, host.clone(), Arc::new(tools::mail::MailStore::new(vec![], vec![])), cancel.clone());
        let call = ai::ToolCall { id: "demo".into(), name: "create_tag".into(),
            args: json!({"name": "Project review", "color": "blue"}), invalid: false };
        let result = tools::run_tool(&call, &ctx).unwrap_or_else(tools::Outcome::error);
        host.emit(AnswerEvent::Step { call, result });
    } else if prompt.contains("draft") {
        host.emit(AnswerEvent::Text("Here is a draft you can review.\n\n```email\nThanks for the update. I’ll review the notes before Thursday.\n```".into()));
    } else {
        host.emit(AnswerEvent::TurnStart);
        host.emit(AnswerEvent::Text("The project review is on **Thursday**. ".into()));
        host.emit(AnswerEvent::Text("Please send any notes before the meeting.

| Next step | When |
| --- | --- |
| Share notes | Before Thursday |".into()));
    }
    if cancel.is_cancelled() { host.emit(AnswerEvent::Error("Stopped.".into())); }
    host.emit(AnswerEvent::Done);
}
