//! The current shell's assistant dialog. The full side panel and writing UI are separate.
use super::*;
use crate::assistant::{
    self as ai, config, context, conversation::{AnswerEvent, Approval, Conversation},
    tools::{self, mail::{Login, Mail, MessageId}}, Cancel,
};
use mdshared_ui::controls::button;
use std::sync::mpsc;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit { Prompt, Send, Stop, Close, Reset, Settings, Skip, Approve, Draft(usize) }

enum Row { User(String), Answer(String), Step(String), Error(String), Draft { text: String, reply: Option<(String, Arc<Value>)> } }

struct Run {
    id: Arc<()>,
    cancel: Cancel,
}

pub(super) struct Panel {
    pub open: bool,
    field: FramedField,
    input: FieldInput,
    focus: Hit,
    pressed: Option<Hit>,
    hits: Vec<(Hit, Rect)>,
    rows: Vec<Row>,
    detail: Option<Approval>,
    run: Option<Run>,
    conversation: Option<Conversation>,
    reply: Option<(String, Arc<Value>)>,
    append: bool,
    settings_link: bool,
    scroll: f32,
    max_scroll: f32,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            open: false, field: FramedField::new().with_undo().with_placeholder("Ask the assistant"),
            input: crate::ui::textin::input("mdmail.field.assistant"),
            focus: Hit::Prompt, pressed: None, hits: vec![], rows: vec![], detail: None, run: None,
            conversation: None, reply: None, append: false, settings_link: false, scroll: 0.0, max_scroll: 0.0,
        }
    }
}

impl Panel {
    fn stop(&mut self) {
        if let Some(run) = &self.run { run.cancel.cancel(); }
        if let Some(card) = self.detail.take() {
            if let Some(reply) = card.reply { let _ = reply.send(false); }
            self.focus = Hit::Prompt;
        }
        self.pressed = None;
    }

    pub(super) fn reset(&mut self) {
        let open = self.open;
        *self = Self::default();
        self.open = open;
    }

    fn event(&mut self, event: AnswerEvent) {
        match event {
            AnswerEvent::Text(text) => {
                if self.append {
                    if let Some(Row::Answer(old)) = self.rows.last_mut() { old.push_str(&text); }
                } else {
                    self.rows.push(Row::Answer(text));
                    self.append = true;
                }
            }
            AnswerEvent::Step { call, result } => {
                // Full steps stay available in the core callback for the full assistant panel.
                let line = format!("{}\n{}", call.name.replace('_', " "), tools::cap(&result.content, 400));
                self.rows.push(if result.is_error { Row::Error(line) } else { Row::Step(line) });
                self.append = false;
            }
            AnswerEvent::TurnStart => self.append = false,
            AnswerEvent::Approval(card) => {
                if card.reply.is_some() {
                    self.open = true;
                    self.input.close_menu();
                    self.detail = Some(card);
                    self.scroll = 0.0;
                    self.pressed = None;
                    self.focus = Hit::Skip;
                } else {
                    self.rows.push(Row::Step(format!("Approved automatically: {}", card.description)));
                    self.append = false;
                }
            }
            AnswerEvent::Error(error) => { self.rows.push(Row::Error(error)); self.append = false; }
            AnswerEvent::Done => {
                self.append = false;
                let start = self.rows.iter().rposition(|r| matches!(r, Row::User(_))).unwrap_or(0);
                let mut i = start;
                while i < self.rows.len() {
                    if let Row::Answer(text) = &self.rows[i] {
                        if text.contains("```email") {
                            let blocks = ai::markdown::parse(&context::restore_tags(text));
                            let rows: Vec<_> = blocks.into_iter().filter_map(|block| {
                                if let ai::markdown::Block::Email(text) = block {
                                    return (!text.trim().is_empty()).then(|| Row::Draft { text, reply: self.reply.clone() });
                                }
                                let text = plain_block(&block);
                                (!text.trim().is_empty()).then_some(Row::Answer(text))
                            }).collect();
                            let count = rows.len();
                            self.rows.splice(i..=i, rows);
                            i += count;
                            continue;
                        }
                    }
                    i += 1;
                }
            }
        }
        if self.detail.is_none() && self.max_scroll - self.scroll < 120.0 { self.scroll = f32::INFINITY; }
    }
}

impl Drop for Panel {
    fn drop(&mut self) { self.stop(); }
}

type Sources = Vec<(String, Arc<jmap::Client>)>;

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
            if json!(s.flag(key)) != *old {
                result = Err("The setting changed after the approval card was prepared.".into());
                return;
            }
            s.set(key, new.clone(), &mut crate::ai::Config::default());
            result = Ok(());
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
    login: String,
    sources: Vec<(String, String, String)>, // opaque id, app login, primary JMAP account
}

impl UiHost {
    fn emit(&self, event: AnswerEvent) -> bool {
        let id = self.id.clone();
        let generation = self.generation;
        post::hop(move |shell, cx| {
            if !app::is_current(generation) || !shell.ai_matches(&id) { return; }
            if matches!(event, AnswerEvent::Approval(_)) && shell.ai.run.as_ref().is_some_and(|r| r.cancel.is_cancelled()) { return; }
            shell.ai.event(event);
            cx.request_redraw_all();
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

impl tools::Host for UiHost {
    fn approve(&self, description: &str, opts: tools::Approve<'_>, signal: &Cancel) -> bool {
        let (tx, rx) = mpsc::channel();
        if !self.emit(AnswerEvent::Approval(Approval {
            description: description.into(), details: opts.details, danger: opts.danger,
            confirm_label: opts.confirm_label.unwrap_or_else(|| "Do it".into()),
            reply: opts.always.then_some(tx),
        })) { return false; }
        !opts.always || self.wait(rx, signal).unwrap_or(false)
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
            sh.ai.open = false;
            sh.open_message_with_policy(cx, &id, false, false);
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
            sh.ai.open = false;
            sh.open_folder(cx, &folder);
            Ok(())
        })
    }

    fn open_contacts(&self) -> Result<(), String> {
        self.on_window(|sh, cx| {
            sh.go_view(cx, RailItem::Contacts);
            if sh.view != RailItem::Contacts { return Err("Could not switch to Contacts.".into()); }
            sh.ai.open = false;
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
            sh.ai.open = false;
            Ok(())
        })
    }
}

impl Shell {
    pub(super) fn ai_matches(&self, id: &Arc<()>) -> bool {
        self.ai.run.as_ref().is_some_and(|r| Arc::ptr_eq(&r.id, id))
    }

    pub(super) fn ai_toggle(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.ai.open {
            self.ai.reset();
            self.ai.open = false;
            cx.set_ime_focus(None);
        } else {
            if !matches!(self.session, Session::Live { .. } | Session::Demo { .. })
                || self.switching || self.signing_out || self.modal_open() || self.cal_modal() { return; }
            if !self.demo && crate::ai::Config::load_local().hidden { return; }
            self.menu = None;
            self.ai.open = true;
            self.ai.focus = Hit::Prompt;
            self.ai.pressed = None;
        }
        cx.request_redraw_all();
    }

    fn ai_sources(&self) -> Sources {
        let Session::Live { client, user } = &self.session else { return vec![]; };
        let mut sources = crate::unified::connected_clients();
        sources.retain(|(_, c)| !Arc::ptr_eq(c, client));
        sources.insert(0, (user.clone(), client.clone()));
        sources
    }

    fn ai_send(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.ai.run.is_some() || self.switching || self.signing_out { return; }
        let text = self.ai.field.text().trim().to_owned();
        if text.is_empty() { return; }
        let sources = self.ai_sources();
        if !self.demo && sources.is_empty() { return; }
        let visible = self.reader.guard.current().map(str::to_owned);
        let subject = self.rx.msg.as_ref().and_then(|m| m["subject"].as_str()).unwrap_or_default().to_owned();
        self.ai.reply = visible.as_deref().and_then(|row| {
            let own = !self.demo && mail::shared_account(row).is_none()
                && mail::owner(row).is_none_or(|owner| sources.first().is_some_and(|(user, _)| owner == *user));
            self.rx.msg.as_ref()
                .filter(|m| own && m["id"] == crate::unified::real_id(row))
                .map(|m| (row.to_owned(), m.clone()))
        });
        let conversation = self.ai.conversation.take();
        let id = Arc::new(());
        let cancel = Cancel::new();
        let generation = app::session_gen();
        self.ai.run = Some(Run { id: id.clone(), cancel: cancel.clone() });
        self.ai.field.field_mut().set_text("");
        self.ai.input.close_menu();
        self.ai.settings_link = false;
        self.ai.rows.push(Row::User(text.clone()));
        self.ai.append = false;
        self.ai.scroll = f32::INFINITY;
        let demo = self.demo;
        std::thread::spawn(move || {
            if demo {
                let host = Arc::new(UiHost { id: id.clone(), cancel: cancel.clone(), generation, login: String::new(), sources: vec![] });
                demo_answer(host, &text, &cancel);
                ai_finished(id, generation, None, false);
                return;
            }
            if cancel.is_cancelled() || !app::is_current(generation) {
                ai_finished(id, generation, conversation, false);
                return;
            }
            let opened = visible.as_deref().and_then(|row| {
                let (origin, shared, real) = crate::unified::parse_row(row).unwrap_or((&sources[0].0, None, row));
                let (_, client) = sources.iter().find(|(user, _)| user == origin)?;
                Some(MessageId { login: Login::id_for(client), account: shared.unwrap_or(&client.account).into(), id: real.into() })
            });
            let identity = sources[0].1.username.clone();
            let mut convo = conversation.unwrap_or_else(|| Conversation::new(config::Settings::load(), &identity));
            let Some(provider) = config::pick_provider(&convo.settings, None) else {
                let _ = post::hop({
                    let id = id.clone();
                    move |sh, cx| if sh.ai_matches(&id) {
                        sh.ai.event(AnswerEvent::Error("Set up an AI service in Settings to start chatting.".into()));
                        cx.request_redraw_all();
                    }
                });
                ai_finished(id, generation, None, true);
                return;
            };
            let mail = Arc::new(AppMail::new(generation, sources));
            let routes: Vec<_> = mail.list.iter().map(|(user, c, l)| (l.id.clone(), user.clone(), c.account.clone())).collect();
            let host = Arc::new(UiHost { id: id.clone(), cancel: cancel.clone(), generation,
                login: routes[0].0.clone(), sources: routes });
            let ctx = tools::Ctx::new(&convo.settings, host.clone(), mail, cancel);
            let open = opened.as_ref().map(|message| context::OpenMessage { message: message.message(), subject: &subject });
            let expanded = text.strip_prefix('/').and_then(|name| {
                config::saved_prompts(&convo.settings).into_iter().find(|(label, _)| label.eq_ignore_ascii_case(name.trim())).map(|(_, prompt)| prompt)
            }).unwrap_or(text);
            let _ = convo.send(&provider, &ctx, &expanded, open, "", |event| { host.emit(event); });
            ctx.invalidate();
            ai_finished(id, generation, Some(convo), false);
        });
        cx.request_redraw_all();
    }
}

fn ai_finished(id: Arc<()>, generation: u64, conversation: Option<Conversation>, settings_link: bool) {
    post::hop(move |sh, cx| {
        if !app::is_current(generation) || !sh.ai_matches(&id) { return; }
        sh.ai.stop();
        sh.ai.run = None;
        sh.ai.conversation = conversation;
        sh.ai.settings_link = settings_link;
        sh.ai.focus = Hit::Prompt;
        sh.folders_changed(cx); // a tool may have added a local tag
        cx.request_redraw_all();
    });
}

/// Mockshot samples use the same card callback and approval gate as a provider's tool call.
/// All state lives in the demo profile and no provider is contacted.
fn demo_answer(host: Arc<UiHost>, text: &str, cancel: &Cancel) {
    let ask = text.to_ascii_lowercase().contains("tag");
    if ask {
        let settings = config::Settings { actions: config::Actions::Ask, ..Default::default() };
        let ctx = tools::Ctx::new(&settings, host.clone(), Arc::new(tools::mail::MailStore::new(vec![], vec![])), cancel.clone());
        let call = ai::ToolCall { id: "demo".into(), name: "create_tag".into(),
            args: json!({"name": "Project review", "color": "blue"}), invalid: false };
        let result = tools::run_tool(&call, &ctx).unwrap_or_else(tools::Outcome::error);
        host.emit(AnswerEvent::Step { call, result });
    } else if text.to_ascii_lowercase().contains("draft") {
        host.emit(AnswerEvent::Text("Here is a draft you can review.\n\n```email\nThanks for the update. I’ll review the notes before Thursday.\n```".into()));
    } else {
        host.emit(AnswerEvent::Text("The project review is on Thursday. Please send any notes before the meeting.".into()));
    }
    if cancel.is_cancelled() { host.emit(AnswerEvent::Error("Stopped.".into())); }
    host.emit(AnswerEvent::Done);
}

impl Panel {
    fn area(w: f32, h: f32, preferred_height: f32) -> Rect {
        let width = (w - 48.0).min(600.0);
        let height = (h - 64.0).min(preferred_height);
        Rect::new(((w - width) * 0.5).round(), ((h - height) * 0.5).round(), width, height)
    }

    fn rect(&self, hit: Hit) -> Option<Rect> {
        self.hits.iter().find(|(h, _)| *h == hit).map(|(_, r)| *r)
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h)
    }

    pub(super) fn caret(&self) -> Option<Rect> {
        if self.focus == Hit::Prompt && self.detail.is_none() { self.rect(Hit::Prompt).map(|r| self.field.text_rect(r)) } else { None }
    }

    fn button(&mut self, p: &mut Painter, pal: &mdshared_ui::theme::Palette, pointer: (f32, f32),
        hit: Hit, r: Rect, label: &str, kind: button::Kind) {
        self.hits.push((hit, r));
        button::draw(p, pal, r, label, kind, button::Look {
            hovered: r.contains(pointer.0, pointer.1), pressed: self.pressed == Some(hit), ..Default::default()
        });
        if self.focus == hit { focus::draw_ring(p, pal, r, 6.0); }
    }
}

impl Shell {
    pub(super) fn draw_ai(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter) {
        if !self.ai.open { return; }
        let ai = &mut self.ai;
        ai.hits.clear();
        let (w, h) = cx.size();
        let pal = self.col.pal;
        let m = self.m;
        let pointer = self.pointer;
        let approval = ai.detail.as_ref().map(|card| {
            card.details.as_deref().map_or_else(|| card.description.clone(), |details| format!("{}\n\n{details}", card.description))
        });
        let height = approval.as_ref().map_or(500.0, |text| {
            (144.0 + p.paragraph_height(Face::Ui, m.text, (w - 48.0).min(600.0) - 48.0, text)).clamp(190.0, 500.0)
        });
        let panel = Panel::area(w, h, height);
        p.fill_a(Rect::new(0.0, 0.0, w, h), [0, 0, 0], 0.35);
        let footer = crate::ui::elevation::dialog_card(p, &pal, panel);
        let x = panel.x + 20.0;
        let width = panel.w - 40.0;
        let title = if ai.detail.is_some() { "Approve action" } else { "AI assistant" };
        p.text(Face::Semibold, m.text_title, x, panel.y + 31.0, title, pal.text, width - 100.0);
        let y = footer.cy() - 16.0;
        let right = footer.right() - 20.0;
        let body = Rect::new(x, panel.y + 54.0, width, footer.y - panel.y - 66.0);

        if let Some((card, text)) = ai.detail.as_ref().zip(approval) {
            ai.max_scroll = (p.paragraph_height(Face::Ui, m.text, width - 8.0, &text) - body.h).max(0.0);
            ai.scroll = ai.scroll.clamp(0.0, ai.max_scroll);
            let clip = p.clip(body);
            p.paragraph(Face::Ui, m.text, x, body.y - ai.scroll, width - 8.0, &text, pal.text);
            p.restore(clip);
            let label = card.confirm_label.clone();
            let kind = if card.danger { button::Kind::Destructive } else { button::Kind::Primary };
            ai.button(p, &pal, pointer, Hit::Stop, Rect::new(x, y, 80.0, 32.0), "Stop", button::Kind::Secondary);
            ai.button(p, &pal, pointer, Hit::Skip, Rect::new(right - 214.0, y, 86.0, 32.0), "Skip", button::Kind::Secondary);
            ai.button(p, &pal, pointer, Hit::Approve, Rect::new(right - 120.0, y, 120.0, 32.0), &label, kind);
            return;
        }

        ai.button(p, &pal, pointer, Hit::Reset, Rect::new(right - 180.0, panel.y + 12.0, 98.0, 30.0), "New chat", button::Kind::Secondary);
        ai.button(p, &pal, pointer, Hit::Close, Rect::new(right - 74.0, panel.y + 12.0, 74.0, 30.0), "Close", button::Kind::Secondary);
        let col_w = body.w - 16.0;
        let mut heights = Vec::new();
        let mut total = 0.0;
        for row in &ai.rows {
            let (text, _) = row_view(row, &pal);
            let text = visible_text(text);
            let height = p.paragraph_height(Face::Ui, m.text, col_w - 12.0, &text).max(18.0)
                + if matches!(row, Row::Draft { .. }) { 65.0 } else { 32.0 };
            heights.push(height);
            total += height + 8.0;
        }
        ai.max_scroll = (total - body.h).max(0.0);
        ai.scroll = ai.scroll.clamp(0.0, ai.max_scroll);
        let clip = p.clip(body);
        let mut row_y = body.y - ai.scroll;
        if ai.rows.is_empty() {
            p.paragraph(Face::Ui, m.text, x, body.y + 2.0, width, "Ask about the open message or look something up.", pal.muted);
        }
        for (i, height) in heights.into_iter().enumerate() {
            let r = Rect::new(x, row_y, col_w, height);
            row_y += height + 8.0;
            if r.bottom() < body.y || r.y > body.bottom() { continue; }
            let row = &ai.rows[i];
            let (text, ink) = row_view(row, &pal);
            let text = visible_text(text);
            let label = match row {
                Row::User(_) => "You", Row::Answer(_) => "Assistant", Row::Draft { .. } => "Draft",
                Row::Step(_) => "Tool", Row::Error(_) => "Status",
            };
            if matches!(row, Row::User(_) | Row::Draft { .. }) { p.frame(r, 6.0, pal.field, pal.line); }
            p.text(Face::Semibold, m.text_small, x + 6.0, r.y + 16.0, label, pal.muted, col_w - 12.0);
            p.paragraph(Face::Ui, m.text, x + 6.0, r.y + 21.0, col_w - 12.0, &text, ink);
            if let Row::Draft { reply, .. } = row {
                let btn = Rect::new(x + 6.0, r.bottom() - 38.0, 150.0, 30.0);
                if btn.y >= body.y && btn.bottom() <= body.bottom() {
                    let label = if reply.is_some() { "Open reply" } else { "Open in composer" };
                    ai.button(p, &pal, pointer, Hit::Draft(i), btn, label, button::Kind::Secondary);
                }
            }
        }
        p.restore(clip);

        if ai.settings_link {
            ai.button(p, &pal, pointer, Hit::Settings, Rect::new(x, y, 130.0, 32.0), "AI settings", button::Kind::Secondary);
        } else {
            let r = Rect::new(x, y, right - x - 90.0, 32.0);
            ai.hits.push((Hit::Prompt, r));
            let look = field::Look { focused: ai.focus == Hit::Prompt, high_contrast: cx.high_contrast(), ..Default::default() };
            crate::ui::fieldstyle::draw_blinking(p, &pal, r, &mut ai.field, look, ai.focus == Hit::Prompt);
        }
        let (hit, label) = if ai.run.is_some() { (Hit::Stop, "Stop") } else { (Hit::Send, "Send") };
        ai.button(p, &pal, pointer, hit, Rect::new(right - 80.0, y, 80.0, 32.0), label, button::Kind::Primary);
        ai.input.draw_menu(p, &pal, Rect::new(0.0, 0.0, w, h));
    }

    fn ai_action(&mut self, cx: &mut Cx<'_, Msg>, hit: Hit) {
        match hit {
            Hit::Prompt => self.ai.focus = Hit::Prompt,
            Hit::Send if self.ai.detail.is_none() => self.ai_send(cx),
            Hit::Stop => self.ai.stop(),
            Hit::Close => self.ai_toggle(cx),
            Hit::Reset => self.ai.reset(),
            Hit::Settings => {
                self.ai.reset();
                self.ai.open = false;
                self.go_view(cx, RailItem::Settings);
                if let Some(page) = self.settings_page.as_mut() { page.open_id("ai"); }
            }
            Hit::Skip | Hit::Approve => {
                if let Some(card) = self.ai.detail.take() {
                    if let Some(reply) = card.reply { let _ = reply.send(hit == Hit::Approve); }
                    self.ai.focus = Hit::Prompt;
                    self.ai.scroll = f32::INFINITY;
                }
            }
            Hit::Draft(i) if self.ai.run.is_none() => {
                if let Some(Row::Draft { text, reply }) = self.ai.rows.get(i) {
                    let body = text.clone();
                    let reply = reply.clone();
                    self.ai.open = false;
                    self.assistant_draft_card(cx, &body, reply.as_ref().map(|(row, message)| (row.as_str(), message.as_ref())));
                }
            }
            _ => {}
        }
        cx.request_redraw_all();
    }

    pub(super) fn ai_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if let Event::Key(k) = event {
            if matches!(k.name, Some(KeyName::Char('y' | 'Y'))) && k.mods.ctrl && k.mods.shift && !k.mods.alt {
                if !k.repeat { self.ai_toggle(cx); }
                return true;
            }
        }
        if !self.ai.open { return false; }
        if let Some(r) = self.ai.rect(Hit::Prompt).filter(|_| self.ai.detail.is_none()) {
            if matches!(event, Event::Press { x, y, .. } if r.contains(*x, *y)) { self.ai.focus = Hit::Prompt; }
            if matches!(event, Event::Key(k) if k.name == Some(KeyName::Enter) && !k.repeat)
                && self.ai.focus == Hit::Prompt && !self.ai.input.menu_open() {
                self.ai_send(cx);
                return true;
            }
            if self.ai.field.on_event(cx, &mut self.ai.input, r, self.ai.focus == Hit::Prompt, event).taken() {
                cx.request_redraw_all();
                return true;
            }
        }
        match event {
            Event::Key(k) if k.name == Some(KeyName::Escape) && !k.repeat => {
                let hit = if self.ai.detail.is_some() { Hit::Skip } else { Hit::Close };
                self.ai_action(cx, hit);
            }
            Event::Key(k) if k.name == Some(KeyName::Tab) && !k.repeat => {
                let len = self.ai.hits.len();
                if len > 0 {
                    let at = self.ai.hits.iter().position(|(h, _)| *h == self.ai.focus).unwrap_or(0);
                    self.ai.focus = self.ai.hits[if k.mods.shift { (at + len - 1) % len } else { (at + 1) % len }].0;
                }
            }
            Event::Key(k) if !k.repeat && k.name.as_ref().is_some_and(|name| button::key(name, k.mods)) => {
                self.ai_action(cx, self.ai.focus);
            }
            Event::Press { x, y, button: Button::Left, clicks, .. } => {
                self.ai.pressed = if *clicks == 1 { self.ai.hit(*x, *y) } else { None };
                if let Some(hit) = self.ai.pressed { self.ai.focus = hit; }
            }
            Event::Release { x, y, button: Button::Left, .. } => {
                if let Some(hit) = self.ai.pressed.take().filter(|pressed| Some(*pressed) == self.ai.hit(*x, *y)) {
                    self.ai_action(cx, hit);
                }
            }
            Event::Wheel { dy, .. } => {
                self.ai.scroll = (self.ai.scroll.min(self.ai.max_scroll) - dy).clamp(0.0, self.ai.max_scroll);
            }
            Event::PointerMove { .. } | Event::Text(_) | Event::Preedit(_) | Event::Key(_) | Event::Press { .. } | Event::Release { .. } => {}
            _ => return false,
        }
        cx.request_redraw_all();
        true
    }

    pub(super) fn ai_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> bool {
        self.ai.open && self.ai.rect(Hit::Prompt).is_some_and(|r| self.ai.field.on_timer(cx, &mut self.ai.input, r, name).taken())
    }

    pub(super) fn ai_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        if !self.demo || !crate::automation::enabled() { return "error demo only".into(); }
        let (verb, text) = rest.split_once(' ').unwrap_or((rest, ""));
        match verb {
            "open" => { if !self.ai.open { self.ai_toggle(cx); } }
            "send" => {
                if !self.ai.open { self.ai_toggle(cx); }
                self.ai.field.field_mut().set_text(text);
                self.ai_send(cx);
            }
            "state" => return json!({"open": self.ai.open, "busy": self.ai.run.is_some(),
                "approval": self.ai.detail.is_some(), "rows": self.ai.rows.len()}).to_string(),
            _ => return "usage: assistant open|send TEXT|state".into(),
        }
        "ok".into()
    }
}

fn row_view<'a>(row: &'a Row, pal: &mdshared_ui::theme::Palette) -> (&'a str, Rgb) {
    match row {
        Row::User(s) | Row::Answer(s) | Row::Draft { text: s, .. } => (s, pal.text),
        Row::Step(s) => (s, pal.muted),
        Row::Error(s) => (s, pal.danger),
    }
}

fn plain_block(block: &ai::markdown::Block) -> String {
    use ai::markdown::{inline_text, Block};
    match block {
        Block::Paragraph(t) | Block::Text(t) | Block::Heading { content: t, .. } => inline_text(t),
        Block::Plain(t) | Block::Code { text: t, .. } | Block::Email(t) => t.clone(),
        Block::Quote(blocks) => blocks.iter().map(plain_block).collect::<Vec<_>>().join("\n"),
        Block::List { items, .. } => items.iter().map(|i| {
            format!("• {}", i.content.iter().map(plain_block).collect::<Vec<_>>().join("\n"))
        }).collect::<Vec<_>>().join("\n"),
        Block::Table { head, rows, .. } => std::iter::once(head).chain(rows)
            .map(|r| r.iter().map(|cell| inline_text(cell)).collect::<Vec<_>>().join(" | "))
            .collect::<Vec<_>>().join("\n"),
        Block::Rule => String::new(),
    }
}

fn visible_text(text: &str) -> String {
    // The draft card preserves the complete body. Keep drawing costs bounded for very long
    // answers using the interim dialog's plain-text preview.
    context::restore_tags(&tools::cap(text, 10_000))
}
