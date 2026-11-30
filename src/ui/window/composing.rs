//! The window's side of the composer (U6): opening one (Compose, reply, reply all, forward, a
//! mailto link), its events, the From menu, the draft autosave, Send with undo, Attach,
//! Discard and Close. The composer itself is `ui::composer`; the rules are `compose` and
//! `autosave`, as in the old app.

use super::*;
use crate::compose::{self, ComposeKind, SendCheck};
use crate::ui::composer::{self, Composer, Fld, Part as CPart};
use mdshared_ui::textarea::Outcome as AreaOutcome;
use crate::ui::actions;
use std::time::Instant;

/// A message just sent and held by the server: Undo takes it back until `until`.
pub struct Sent {
    pub submission: String,
    pub until: Instant,
    /// What the composer held, to open it again after an undo.
    pub title: String,
    pub of: String,
    pub fields: [String; 4],
    pub body: String,
    pub from_index: usize,
    pub from_override: Option<(String, String)>,
    /// `compose`'s state (threading, attachments, identities) as it was sent.
    pub state: compose::Snapshot,
}

/// The demo's record of what would have gone out (the automation channel reads it).
#[derive(Default)]
pub struct DemoOut {
    pub sent: Vec<String>,
    pub drafts: u32,
}

impl Shell {
    /// Neither the demo nor a live session (signing in again, restoring): nothing may be sent or
    /// saved, and the composer says so.
    fn compose_offline(&mut self) -> bool {
        let off = !matches!(self.session, Session::Live { .. } | Session::Demo { .. });
        if off {
            if let Some(k) = self.composer.as_mut() { k.busy = None; k.note = "Not connected: sign in again to send or save.".into(); k.note_error = true; }
        }
        off
    }

    /// The login and server the composer's identities are ordered for.
    fn compose_login(&self) -> (String, String) {
        match &self.session {
            Session::Live { client, user } => (user.clone(), client.base.clone()),
            _ => (self.accounts.get(self.active).map(|a| a.email.clone()).unwrap_or_default(), String::new()),
        }
    }

    /// A new message (the Compose button, `N`); `to`/`cc`/`bcc`/`subject` from a mailto link.
    /// One composer at a time: a second one would reset the first's state and drop its text.
    fn composer_busy(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        if self.composer.is_none() { return false; }
        self.status = "Send or close the message you are writing first.".into();
        if self.view != RailItem::Mail { self.view = RailItem::Mail; }
        cx.request_redraw_all();
        true
    }

    pub(super) fn compose_new(&mut self, cx: &mut Cx<'_, Msg>, to: &str, cc: &str, bcc: &str, subject: &str, body: &str) {
        if self.composer_busy(cx) { return; }
        let (me, _) = self.compose_login();
        let mut o = compose::start(ComposeKind::New, None, &me, &self.me());
        o.to = to.into();
        o.cc = cc.into();
        o.bcc = bcc.into();
        o.subject = subject.into();
        if !body.is_empty() { crate::rte::set_doc(crate::rte::model::Doc::from_text(body)); }
        self.open_composer(cx, "New message", "", o, true);
    }

    /// Reply, reply all or forward of message `m`.
    pub(super) fn compose_answer(&mut self, cx: &mut Cx<'_, Msg>, kind: actions::Kind, m: &serde_json::Value) {
        if self.composer_busy(cx) { return; }
        let (me, _) = self.compose_login();
        let o = compose::start(kind.compose(), Some(m), &me, &self.me());
        let of = m["id"].as_str().unwrap_or("").to_string();
        self.rx.last = format!("compose {} to={} cc={} subject={}", kind.label(), o.to, o.cc, o.subject);
        self.open_composer(cx, kind.label(), &of, o, true);
    }

    fn open_composer(&mut self, cx: &mut Cx<'_, Msg>, title: &str, of: &str, o: compose::Opening, reload_ids: bool) {
        crate::autosave::reset();
        let reply = o.reply.clone();
        let mut c = Composer::new(title, of, &o);
        c.gen = crate::autosave::gen();
        let first = if c.text(Fld::To).trim().is_empty() { CPart::Field(Fld::To) } else { CPart::Body };
        self.composer = Some(c);
        self.menu = None;
        self.rx.draft = None;
        if reload_ids {
            // read again for this composer (the list may be another account's)
            compose::clear_identities();
            self.load_identities(reply);
        }
        self.compose_baseline();
        self.focus.focus(Fid::Comp(first));
        self.timers.arm(Timer::Autosave, cx.now());
        cx.request_redraw_all();
    }

    /// What the composer holds now counts as unedited (autosave's baseline).
    fn compose_baseline(&mut self) {
        let Some(c) = self.composer.as_mut() else { return };
        c.body_dirty = true;
        c.sync_body();
        let f = c.form();
        crate::autosave::start(compose::content_key(&f), compose::cheap_key(&f), false);
    }

    /// The identities of the account (the From list), then the From the message calls for and
    /// its signature.
    fn load_identities(&mut self, reply: compose::ReplyFrom) {
        let (login, base) = self.compose_login();
        match &self.session {
            Session::Live { client, .. } => {
                let c = client.clone();
                let gen = crate::autosave::gen();
                std::thread::spawn(move || {
                    let ids = c.identities();
                    post::hop(move |sh, cx| {
                        // for this session and this composer only
                        if !sh.is_live(&c) || sh.composer.as_ref().is_none_or(|k| k.gen != gen) || crate::autosave::gen() != gen { return; }
                        match ids {
                            Ok(ids) => sh.identities_loaded(cx, &login, &base, &ids, &reply),
                            Err(e) => if let Some(k) = sh.composer.as_mut() { k.note = format!("Could not read your sending identities: {e}"); k.note_error = true; },
                        }
                        cx.request_redraw_all();
                    });
                });
            }
            Session::Restoring | Session::SignIn(_) => {}
            Session::Demo { .. } => {
                // the demo: one identity per demo account, the open one first
                let ids: Vec<serde_json::Value> = demo::accounts().iter().map(|a| serde_json::json!({
                    "id": a.id, "name": a.name, "email": a.email, "textSignature": "", "htmlSignature": "",
                })).collect();
                // no hop needed: the composer is open now
                let mut sh_ids = ids;
                if let Some(pos) = sh_ids.iter().position(|i| i["email"] == login.as_str()) { let me = sh_ids.remove(pos); sh_ids.insert(0, me); }
                let (idx, _) = compose::set_identities(&login, &base, &sh_ids, &reply);
                if let Some(k) = self.composer.as_mut() { k.from_index = idx; }
            }
        }
    }

    fn identities_loaded(&mut self, _cx: &mut Cx<'_, Msg>, login: &str, base: &str, ids: &[serde_json::Value], reply: &compose::ReplyFrom) {
        if self.composer.is_none() { return; }
        let (idx, over) = compose::set_identities(login, base, ids, reply);
        let unedited = {
            let k = self.composer.as_mut().unwrap();
            k.sync_body();
            let f = k.form();
            crate::autosave::unedited(compose::content_key(&f))
        };
        let Some(k) = self.composer.as_mut() else { return };
        // what the user picked meanwhile stays
        if !k.from_chosen {
            k.from_index = idx;
            if let Some((name, email)) = &over { k.note = format!("Sending as {name} <{email}>"); k.note_error = false; }
            k.from_override = over;
        }
        // the signature goes in while nothing is typed (it does not count as an edit)
        if unedited && compose::apply_signature(idx as i32) {
            k.body.set_text(&crate::rte::to_text());
            k.body.set_caret(0);
            let f = k.form();
            crate::autosave::rebase(compose::content_key(&f));
        }
    }

    /// Closes the composer (nothing saved here: see `compose_close`).
    fn composer_gone(&mut self, cx: &mut Cx<'_, Msg>) {
        self.composer = None;
        self.timers.cancel(Timer::Autosave);
        crate::autosave::reset();
        self.focus.focus(if self.list_shown() { Fid::List } else { Fid::Reader });
        cx.request_redraw_all();
    }

    // ---------------- events ----------------

    /// Every event while a composer is open, before the list and the reader. True when it was
    /// the composer's.
    pub(super) fn composer_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if self.composer.is_none() { return false; }
        let content = self.frame(cx).content;
        let scale = cx.scale();
        let focused = match self.focus.focused() { Some(Fid::Comp(p)) => Some(p), _ => None };
        // the fields and the body first: their own presses, keys, menus and timers
        let busy = self.composer.as_ref().is_some_and(|c| c.busy.is_some());
        if !busy {
            let k = self.composer.as_mut().unwrap();
            for fld in k.shown_fields() {
                let Some(r) = k.rect(CPart::Field(fld)) else { continue };
                let (field, input) = &mut k.fields[fld as usize];
                let out = field.on_event(cx, input, r, focused == Some(CPart::Field(fld)), event);
                match out {
                    FieldOutcome::Focus => { self.focus.focus(Fid::Comp(CPart::Field(fld))); self.focus.pointer_used(); cx.request_redraw_all(); return true; }
                    o if o.taken() => return true,
                    _ => {}
                }
            }
            let area = k.body_area(&self.m, scale);
            match k.body.on_event(cx, area, focused == Some(CPart::Body), event) {
                AreaOutcome::Focus => { self.focus.focus(Fid::Comp(CPart::Body)); self.focus.pointer_used(); cx.request_redraw_all(); return true; }
                AreaOutcome::Edited => { k.body_dirty = true; k.note.clear(); return true; }
                // Ctrl+F: find comes with the find bar (later)
                o if o.taken() => return true,
                _ => {}
            }
        }
        match *event {
            Event::PointerMove { x, y } if content.contains(x, y) => {
                let part = self.composer.as_ref().and_then(|k| k.part_at(x, y));
                let hover = part.map(Target::Comp);
                if hover != self.hover { self.hover = hover; cx.request_redraw(content); }
                cx.set_cursor(match part { Some(CPart::Field(_) | CPart::Body) => Cursor::Text, _ => Cursor::Default });
                true
            }
            Event::Press { x, y, button: Button::Left, .. } if content.contains(x, y) => {
                let part = self.composer.as_ref().and_then(|k| k.part_at(x, y));
                self.pressed = part.map(Target::Comp);
                if let Some(p) = part { self.focus.focus(Fid::Comp(p)); self.focus.pointer_used(); }
                cx.request_redraw(content);
                true
            }
            Event::Release { x, y, button: Button::Left } => {
                let was = self.pressed.take();
                let part = self.composer.as_ref().and_then(|k| k.part_at(x, y));
                if let (Some(Target::Comp(p)), Some(q)) = (was, part) { if p == q { self.composer_act(cx, p); } }
                cx.request_redraw(content);
                was.is_some_and(|t| matches!(t, Target::Comp(_))) || content.contains(x, y)
            }
            // other buttons and the wheel over the composer go no further
            Event::Press { x, y, .. } if content.contains(x, y) => true,
            Event::Wheel { .. } if content.contains(self.pointer.0, self.pointer.1) => true,
            Event::Key(ref k) => self.composer_key(cx, k),
            _ => false,
        }
    }

    /// The composer's keys: Ctrl+Enter sends, Escape closes, Enter or Space presses a button.
    fn composer_key(&mut self, cx: &mut Cx<'_, Msg>, k: &KeyPress) -> bool {
        let Some(name) = k.name.clone() else { return false };
        let focused = match self.focus.focused() { Some(Fid::Comp(p)) => Some(p), _ => None };
        match name {
            // a held key repeats: only the press itself sends (a repeat would confirm a warning)
            KeyName::Enter if k.mods.ctrl => { if !k.repeat { self.composer_act(cx, CPart::Send); } true }
            KeyName::Escape if focused.is_some() && !k.repeat && self.composer.as_ref().is_some_and(|c| !c.any_menu_open()) => { self.composer_act(cx, CPart::Close); true }
            KeyName::Enter | KeyName::Space if !k.repeat && matches!(focused, Some(p) if !matches!(p, CPart::Field(_) | CPart::Body)) => {
                self.focus.key_used();
                self.composer_act(cx, focused.unwrap());
                true
            }
            _ => false,
        }
    }

    pub(super) fn composer_act(&mut self, cx: &mut Cx<'_, Msg>, part: CPart) {
        // while a send or a discard runs nothing else may; Close waits only for a save
        let busy = self.composer.as_ref().and_then(|c| c.busy);
        if busy.is_some() && !(part == CPart::Close && busy == Some("Saving\u{2026}")) { return; }
        match part {
            CPart::Send => self.compose_send(cx),
            CPart::Close => self.compose_close(cx),
            CPart::Discard => self.compose_discard(cx),
            CPart::Attach => self.compose_attach(cx),
            CPart::CcBcc => {
                if let Some(k) = self.composer.as_mut() { k.show_cc = true; }
                self.focus.focus(Fid::Comp(CPart::Field(Fld::Cc)));
            }
            CPart::From => {
                let list = compose::from_list();
                let cur = self.composer.as_ref().map(|k| k.from_index).unwrap_or(0);
                let items: Vec<MarkedItem<Pick>> = list.iter().enumerate()
                    .map(|(i, l)| Item::new(Pick::From(i), menu::escape_access(l)).radio(i == cur).into()).collect();
                if let Some(r) = self.composer.as_ref().and_then(|k| k.rect(CPart::From)) {
                    let mut m = Menu::new_marked(items, r.x, r.bottom(), false).around(r).min_width(r.w.min(420.0));
                    m.set_high_contrast(cx.high_contrast());
                    self.menu = Some(m);
                }
            }
            CPart::AttRemove(i) => {
                compose::remove_attachment(i as usize);
                if let Some(k) = self.composer.as_mut() { k.note.clear(); }
            }
            CPart::Field(_) | CPart::Body => {}
        }
        cx.request_redraw_all();
    }

    /// The From menu chose identity `i`.
    pub(super) fn compose_from(&mut self, cx: &mut Cx<'_, Msg>, i: usize) {
        if let Some(k) = self.composer.as_mut() { k.from_index = i; k.from_chosen = true; k.from_override = None; }
        cx.request_redraw_all();
    }

    // ---------------- send, save, discard ----------------

    fn compose_send(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.compose_offline() { return cx.request_redraw_all(); }
        let Some(k) = self.composer.as_mut() else { return };
        k.sync_body();
        let mut f = k.form();
        let check = compose::check_send(&mut f, &crate::settings::Settings::load(), None, &k.note);
        k.show_form(&f);
        match check {
            SendCheck::Queued => { k.busy = Some("Sending\u{2026}"); }
            SendCheck::Stop(why) => { k.busy = None; k.note = why; k.note_error = true; }
            SendCheck::Go(o, delay) => {
                k.busy = Some("Sending\u{2026}");
                k.note.clear();
                let snap = Sent {
                    submission: String::new(),
                    until: Instant::now(),
                    title: k.title.clone(),
                    of: k.of.clone(),
                    fields: Fld::ALL.map(|f| k.text(f).to_string()),
                    body: k.body.text().to_string(),
                    from_index: k.from_index,
                    from_override: k.from_override.clone(),
                    state: compose::snapshot(),
                };
                let gen = crate::autosave::begin();
                match &self.session {
                    Session::Live { client, .. } => {
                        let c = client.clone();
                        std::thread::spawn(move || {
                            let r = c.send_message(&o);
                            post::hop(move |sh, cx| {
                                if !sh.is_live(&c) { return; }
                                sh.sent(cx, gen, r, delay, snap);
                            });
                        });
                    }
                    // guarded by `compose_offline`: nothing goes out
                    Session::Restoring | Session::SignIn(_) => {}
                    Session::Demo { .. } => {
                        let line = format!("from={} to={} cc={} bcc={} subject={} hold={}", o.from, o.to, o.cc, o.bcc, o.subject, o.hold_seconds);
                        self.demo_out.sent.push(line);
                        let sub = (delay > 0).then(|| "demo-submission".to_string());
                        self.sent(cx, gen, Ok(sub), delay, snap);
                    }
                }
            }
        }
        cx.request_redraw_all();
    }

    fn sent(&mut self, cx: &mut Cx<'_, Msg>, gen: u64, r: Result<Option<String>, String>, delay: u64, mut snap: Sent) {
        let ours = crate::autosave::gen() == gen && self.composer.is_some();
        crate::autosave::finish(gen, None);
        match r {
            Ok(sub) => {
                if ours { self.composer_gone(cx); }
                match sub {
                    Some(s) if delay > 0 => {
                        snap.submission = s;
                        snap.until = Instant::now() + Duration::from_secs(delay);
                        self.undo = Some(snap);
                        self.status = "Message sent. Undo (Ctrl+Z)".into();
                        self.timers.arm(Timer::Undo, cx.now());
                    }
                    _ => self.status = "Message sent.".into(),
                }
                if self.demo { self.status = format!("Demo: {}", self.status); }
            }
            Err(e) => {
                match self.composer.as_mut().filter(|_| ours) {
                    Some(k) => { k.busy = None; k.note = format!("Not sent: {e}"); k.note_error = true; }
                    None => self.status = format!("Not sent: {e}"),
                }
            }
        }
        cx.request_redraw_all();
    }

    /// The undo window: the status goes when it ends.
    pub(super) fn undo_tick(&mut self, cx: &mut Cx<'_, Msg>) {
        match &self.undo {
            Some(u) if Instant::now() < u.until => { self.timers.arm(Timer::Undo, cx.now()); }
            Some(_) => {
                self.undo = None;
                if self.status.contains("Undo") { self.status.clear(); }
                cx.request_redraw_all();
            }
            None => {}
        }
    }

    /// Undo send: the held submission is cancelled and the composer comes back as it was.
    pub(super) fn undo_send(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        if !matches!(self.session, Session::Live { .. } | Session::Demo { .. }) { self.undo = None; return false; }
        if self.undo.is_none() { return false; }
        // the message comes back into the composer: not over one being written
        if self.composer.is_some() {
            self.status = "Close the message you are writing to undo the send.".into();
            cx.request_redraw_all();
            return true;
        }
        let Some(u) = self.undo.take() else { return false };
        if Instant::now() >= u.until { return false; }
        self.status = "Undoing\u{2026}".into();
        match &self.session {
            Session::Live { client, .. } => {
                let c = client.clone();
                let sub = u.submission.clone();
                std::thread::spawn(move || {
                    let r = c.cancel_submission(&sub);
                    post::hop(move |sh, cx| {
                        if !sh.is_live(&c) { return; }
                        sh.undone(cx, r, u);
                    });
                });
            }
            // guarded by `compose_offline`: nothing goes out
            Session::Restoring | Session::SignIn(_) => {}
            Session::Demo { .. } => {
                self.demo_out.sent.pop();
                self.undone(cx, Ok(None), u);
            }
        }
        cx.request_redraw_all();
        true
    }

    /// The send was taken back: the server put the message back in Drafts as `draft` (its id).
    fn undone(&mut self, cx: &mut Cx<'_, Msg>, r: Result<Option<String>, String>, u: Sent) {
        match r {
            Ok(draft) => {
                self.status = "Sending undone.".into();
                let mut o = compose::Opening::default();
                [o.to, o.cc, o.bcc, o.subject] = u.fields.clone();
                if self.composer.is_some() {
                    // opened meanwhile (the hop came late): the message stays in Drafts
                    self.status = if draft.is_some() { "Sending undone: the message is in Drafts.".into() } else { "Sending undone, but the server kept no draft of it.".into() };
                    return cx.request_redraw_all();
                }
                // the composer again with what it was sent with: threading, attachments,
                // identities and From; the draft is the one the server restored
                compose::restore(u.state);
                let _ = compose::take_draft_id();
                crate::rte::set_doc(crate::rte::model::Doc::from_text(&u.body));
                self.open_composer(cx, &u.title, &u.of, o, false);
                if let Some(k) = self.composer.as_mut() {
                    k.from_index = u.from_index;
                    k.from_override = u.from_override;
                    k.from_chosen = true;
                    let gen = k.gen;
                    if let Some(id) = &draft {
                        compose::set_draft_id(id, gen);
                        let f = k.form();
                        crate::autosave::start(compose::content_key(&f), compose::cheap_key(&f), true);
                    }
                }
                // no draft came back: save one now, or a Close would keep nothing
                if draft.is_none() { self.compose_save(cx, false); }
            }
            Err(e) => self.status = format!("Could not undo: {e}"),
        }
        cx.request_redraw_all();
    }

    /// The autosave tick: a draft is saved two seconds after the last change.
    pub(super) fn autosave_tick(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(k) = self.composer.as_mut() else { return };
        k.sync_body();
        let f = k.form();
        let key = crate::autosave::current_key(compose::cheap_key(&f), || compose::content_key(&f));
        if crate::autosave::tick_due(key, k.busy == Some("Sending\u{2026}")) && compose::worth_autosaving(&f) {
            self.compose_save(cx, false);
        }
    }

    /// Saves the draft (`close`: then closes the composer).
    fn compose_save(&mut self, cx: &mut Cx<'_, Msg>, close: bool) {
        if self.compose_offline() { return cx.request_redraw_all(); }
        let Some(k) = self.composer.as_mut() else { return };
        k.sync_body();
        let f = k.form();
        let key = compose::content_key(&f);
        match compose::save_step(close, key) {
            compose::SaveStep::Queued => {}
            compose::SaveStep::Nothing => self.composer_gone(cx),
            compose::SaveStep::AlreadySaved => if close { self.composer_gone(cx); self.status = "Draft saved.".into(); },
            compose::SaveStep::Save => {
                let o = compose::outgoing(&f);
                let gen = crate::autosave::begin_save(key);
                if close { k.busy = Some("Saving\u{2026}"); }
                match &self.session {
                    Session::Live { client, .. } => {
                        let c = client.clone();
                        let replace = o.replaces_draft.clone();
                        std::thread::spawn(move || {
                            let r = c.save_draft(&o, replace.as_deref());
                            post::hop(move |sh, cx| {
                                if !sh.is_live(&c) { return; }
                                sh.saved(cx, gen, key, r, close);
                            });
                        });
                    }
                    // guarded by `compose_offline`: nothing goes out
                    Session::Restoring | Session::SignIn(_) => {}
                    Session::Demo { .. } => {
                        self.demo_out.drafts += 1;
                        let id = format!("demo-draft-{}", self.demo_out.drafts);
                        self.saved(cx, gen, key, Ok(id), close);
                    }
                }
            }
        }
        cx.request_redraw_all();
    }

    fn saved(&mut self, cx: &mut Cx<'_, Msg>, gen: u64, key: u64, r: Result<String, String>, close: bool) {
        let ok = match &r { Ok(id) => compose::set_draft_id(id, gen), Err(_) => false };
        if r.is_err() { compose::note_save_failed(); }
        let queued = crate::autosave::finish(gen, ok.then_some(key));
        if let Some(k) = self.composer.as_mut() {
            if close && k.busy == Some("Saving\u{2026}") { k.busy = None; }
            match &r {
                Ok(_) => { k.note = "Draft saved".into(); k.note_error = false; }
                Err(e) => { k.note = format!("Draft not saved: {e}"); k.note_error = true; }
            }
        }
        if close && ok {
            self.composer_gone(cx);
            self.status = "Draft saved.".into();
        }
        match queued {
            Some(crate::autosave::Queued::Send) => self.compose_send(cx),
            Some(crate::autosave::Queued::Save(c)) => self.compose_save(cx, c),
            Some(crate::autosave::Queued::Discard) => self.compose_discard(cx),
            _ => {}
        }
        cx.request_redraw_all();
    }

    /// Close: an untouched composer goes; one with content is saved as a draft first.
    fn compose_close(&mut self, cx: &mut Cx<'_, Msg>) {
        let blank = self.composer.as_ref().is_none_or(|k| k.is_blank());
        if blank && crate::autosave::in_flight() { crate::autosave::queue(crate::autosave::Queued::Discard); }
        if blank { return self.compose_discard(cx); }
        self.compose_save(cx, true);
    }

    /// Discard: the composer goes, and its saved draft with it.
    fn compose_discard(&mut self, cx: &mut Cx<'_, Msg>) {
        if crate::autosave::in_flight() {
            crate::autosave::queue(crate::autosave::Queued::Discard);
            if let Some(k) = self.composer.as_mut() { k.busy = Some("Discarding\u{2026}"); }
            return;
        }
        if let Some(id) = compose::take_draft_id() {
            if let Session::Live { client, .. } = &self.session {
                let c = client.clone();
                std::thread::spawn(move || {
                    let r = c.destroy(&[id]);
                    if let Err(e) = r { post::hop(move |sh, cx| { sh.status = format!("Could not remove the draft: {e}"); cx.request_redraw_all(); }); }
                });
            }
        }
        self.composer_gone(cx);
    }

    /// Attach: files from the picker, uploaded (the demo keeps their names and sizes only).
    fn compose_attach(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.compose_offline() { return cx.request_redraw_all(); }
        let Some(files) = crate::automation::pick_files().filter(|f| !f.is_empty()) else { return };
        match &self.session {
            Session::Live { client, .. } => {
                let c = client.clone();
                let gen = crate::autosave::gen();
                if let Some(k) = self.composer.as_mut() { k.note = "Uploading\u{2026}".into(); k.note_error = false; }
                std::thread::spawn(move || {
                    let (atts, err) = compose::upload_files(&c, files);
                    post::hop(move |sh, cx| {
                        // only into the composer it was picked for
                        if !sh.is_live(&c) || sh.composer.as_ref().is_none_or(|k| k.gen != gen) || crate::autosave::gen() != gen { return; }
                        compose::add_attachments(atts);
                        if let Some(k) = sh.composer.as_mut() {
                            match err { Some(e) => { k.note = format!("Not attached: {e}"); k.note_error = true; } None => k.note.clear() }
                        }
                        cx.request_redraw_all();
                    });
                });
            }
            // guarded by `compose_offline`: nothing goes out
            Session::Restoring | Session::SignIn(_) => {}
            Session::Demo { .. } => {
                let atts = files.iter().map(|p| crate::jmap::Attachment {
                    blob_id: "demo".into(),
                    name: p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    mime: compose::mime_for(&p.to_string_lossy()).into(),
                    size: std::fs::metadata(p).map(|m| m.len() as usize).unwrap_or(0),
                }).collect();
                compose::add_attachments(atts);
            }
        }
        cx.request_redraw_all();
    }

    // ---------------- drawing and automation ----------------

    pub(super) fn draw_composer(&mut self, p: &mut Painter, area: Rect, focused: bool, hc: bool) -> Option<Rect> {
        let pal = self.col.pal;
        let m = self.m;
        let look = composer::Look {
            focus: match self.focus.focused() { Some(Fid::Comp(p)) => Some(p), _ => None },
            ring: self.focus.focused().is_some_and(|id| self.focus.ring_visible(id)),
            hover: match self.hover { Some(Target::Comp(p)) => Some(p), _ => None },
            pressed: match self.pressed { Some(Target::Comp(p)) => Some(p), _ => None },
            caret_on: focused,
            high_contrast: hc,
        };
        let k = self.composer.as_mut()?;
        composer::draw(p, &pal, &m, area, k, &look)
    }

    /// The automation channel's `composer ...` commands.
    pub(super) fn compose_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        let (verb, arg) = rest.split_once(' ').unwrap_or((rest, ""));
        match verb {
            "new" => { self.compose_new(cx, arg, "", "", "", ""); "ok".into() }
            "state" => {
                let Some(k) = self.composer.as_ref() else { return serde_json::json!({"open": false, "status": self.status, "undo": self.undo.is_some()}).to_string() };
                serde_json::json!({
                    "open": true, "title": k.title, "of": k.of,
                    "from": compose::from_list().get(k.from_index), "to": k.text(Fld::To), "cc": k.text(Fld::Cc), "bcc": k.text(Fld::Bcc),
                    "subject": k.text(Fld::Subject), "body": k.body.text(), "note": k.note, "busy": k.busy,
                    "attachments": compose::attachment_rows().iter().map(|a| a.0.clone()).collect::<Vec<_>>(),
                    "draft_saved": crate::autosave::is_saved(compose::content_key(&k.form())),
                    "focus": format!("{:?}", self.focus.focused()),
                }).to_string()
            }
            "set" => {
                let (fld, text) = arg.split_once(' ').unwrap_or((arg, ""));
                let Some(k) = self.composer.as_mut() else { return "no composer".into() };
                let f = match fld { "to" => Fld::To, "cc" => Fld::Cc, "bcc" => Fld::Bcc, "subject" => Fld::Subject, "body" => {
                    k.body.set_text(&text.replace("\\n", "\n"));
                    k.body_dirty = true;
                    cx.request_redraw_all();
                    return "ok".into();
                } _ => return format!("no field {fld}") };
                if matches!(f, Fld::Cc | Fld::Bcc) { k.show_cc = true; }
                k.set_text(f, text);
                cx.request_redraw_all();
                "ok".into()
            }
            "send" => { self.composer_act(cx, CPart::Send); "ok".into() }
            "close" => { self.composer_act(cx, CPart::Close); "ok".into() }
            "discard" => { self.composer_act(cx, CPart::Discard); "ok".into() }
            "attach" => { self.composer_act(cx, CPart::Attach); "ok".into() }
            "save" => { self.compose_save(cx, false); "ok".into() }
            "undo" => if self.undo_send(cx) { "ok".into() } else { "nothing to undo".into() },
            "outbox" => serde_json::json!({"sent": self.demo_out.sent, "drafts": self.demo_out.drafts}).to_string(),
            _ => "usage: composer new [TO] | state | set to|cc|bcc|subject|body TEXT | send | save | close | discard | attach | undo | outbox".into(),
        }
    }
}

