//! The account session and the work that used to sit in the window's callbacks, without a window:
//! signing in (form and single sign-on), restoring a remembered session, signing out, the push
//! stream, new-mail notifications, and the settings page rows.
//!
//! Each operation returns what a view needs to show (a status line, rows, a client); the new UI
//! (docs/UI-TOOLKIT-EVAL.md, U2-U4) calls these and draws the result. The session generation
//! (`SESSION_GEN`) makes work started for one session drop its result once another sign-in or a
//! sign-out has happened.
use crate::{admin, ai, bodycache, folders, gsearch, jmap, livesync, mail, notices, notify, oauth, reminders, restore, secrets, security, server_settings, settings, settings_sync, signout, trustbook, unified, Shared};
use jmap::auth_rejected;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static SESSION_GEN: AtomicU64 = AtomicU64::new(0);

/// The generation the session work about to start belongs to.
pub fn session_gen() -> u64 { SESSION_GEN.load(Ordering::SeqCst) }

/// No sign-in or sign-out happened since `gen` was taken.
pub fn is_current(gen: u64) -> bool { session_gen() == gen }

/// Set while the account security page ends a session: the sign-out then keeps the saved sign-in
/// (an app password still works), and the form is shown.
pub static KEEP_SAVED_SIGN_IN: AtomicBool = AtomicBool::new(false);

/// Set while the account security page ends a session: the `state_key` of that account. The
/// sign-out applies only while it is the session in use (checked and taken under the session's
/// lock), and clears this when it does.
pub static SIGN_OUT_ONLY: Mutex<Option<String>> = Mutex::new(None);

/// The stored session a start-up restore could not use for lack of a network: "Try again" runs it again.
static RESTORE_PENDING: Mutex<Option<Value>> = Mutex::new(None);

/// The user name as typed on the login form (the key of the account switcher's list).
static LOGIN_USER: Mutex<String> = Mutex::new(String::new());

/// An avatar uses the initials of the first two words, or two letters of a single name.
pub fn initials(s: &str) -> String {
    let mut words = s.split_whitespace().filter_map(|word| word.chars().find(|c| c.is_alphanumeric()));
    if let (Some(first), Some(second)) = (words.next(), words.next()) {
        return [first, second].into_iter().flat_map(char::to_uppercase).collect();
    }
    let letters: String = s.chars().filter(|c| c.is_alphanumeric()).take(2).collect();
    if letters.is_empty() { "?".into() } else { letters.to_uppercase() }
}

// ---------------- sign-in ----------------

/// A sign-in from the form (blocking: run it off the UI thread). Returns the connection and what
/// to remember of it; a 2FA code is single-use, so only the password itself can be remembered, and
/// a saved sign-in whose password was cleared gets back one that worked on its own.
pub fn sign_in_form(server: &str, user: &str, pass: &str, totp: &str, remember: bool) -> Result<(jmap::Client, security::FormEntry), String> {
    restore::check_login(server, user)?;
    let client = jmap::Client::connect(server, user, pass, totp)?;
    let entry = security::form_sign_in_entry(&oauth::accounts(), server, user, pass, totp, remember);
    Ok((client, entry))
}

/// Single sign-on in the browser (blocking). `client_id` empty: mdmail's own.
pub fn sign_in_sso(server: &str, user: &str, client_id: &str, remember: bool, gen: u64) -> Result<(jmap::Client, security::FormEntry), String> {
    if user.is_empty() { restore::check_server(server)?; } else { restore::check_login(server, user)?; }
    let client = if client_id.trim().is_empty() { "mdmail" } else { client_id.trim() };
    let base = jmap::normalize_base(server);
    let client = oauth::sign_in(&base, user, client, gen).and_then(|t| jmap::Client::connect_oauth(&base, t))?;
    let resolved_user = if user.is_empty() { &client.username } else { user };
    restore::check_login(server, resolved_user)?;
    let entry = if remember { security::FormEntry::Remember(json!({"kind": "oauth"})) } else { security::FormEntry::Nothing };
    Ok((client, entry))
}

/// `origin`: a new sign-in, or a session restored from the store (see `oauth::Origin`).
fn remember_session(c: &jmap::Client, mut v: Value, server: &str, user: &str, origin: oauth::Origin) {
    if restore::check_login(server, user).is_err() { return; }
    v["server"] = json!(server);
    v["user"] = json!(user);
    if v["kind"] == "oauth" {
        c.set_token_user(user);
        let Some(t) = c.tokens() else { return };
        if t.refresh.is_none() { return; }
        v["refresh"] = json!(t.refresh);
        v["endpoint"] = json!(t.token_endpoint);
        v["client"] = json!(t.client_id);
    }
    if restore::can_restore(&v) { oauth::remember(&v, origin); }
}

/// A session that came up. `name` is the server's name for the login, `host` the server's host
/// (the admin nav subtitle).
pub struct Session {
    pub client: Arc<jmap::Client>,
    pub name: String,
    pub user: String,
    pub host: String,
}

/// Make a connected client the session in use (blocking). `gen`: the [`session_gen`] the sign-in
/// started in; a sign-out since drops the result (nothing is remembered again, nobody is signed
/// in) and `None` comes back. Starts what runs without a view: settings sync, the trusted
/// senders' session, live-sync state; the views' loads, reminders, notices and push are the UI's
/// to start ([`watch_push`], [`check_new_mail`], `reminders`, `notices`).
pub fn begin_session(st: &Shared, c: jmap::Client, server: &str, user: &str, remember: Option<Value>, origin: oauth::Origin, gen: u64) -> Option<Session> {
    if !is_current(gen) { return None; }
    // an SSO sign-in may leave the user blank: the server's own name for the login then
    // ties the remembered session (and its rotated tokens) to one account entry
    let user = if user.trim().is_empty() { c.username.clone() } else { user.to_string() };
    let c = Arc::new(c);
    {
        // checked again under the session's lock, which the sign-out takes the session with
        let mut g = st.lock().unwrap();
        if !is_current(gen) { return None; }
        *RESTORE_PENDING.lock().unwrap() = None;
        *g = Some(c.clone());
        admin::bind_session(Some(&c));
        // live updates are this session's from now on; the cached data is the login that left's
        livesync::start_session(c.clone());
    }
    // the previous login's birthdays must not stay on the calendar: dropped before the first
    // calendar load of this session reads them
    crate::cal_extra::forget_people();
    // the new session starts now: a "Trust sender" click from here on is this account's
    trustbook::begin(&c);
    // this account's synced settings (pulled in the background; nothing is pushed to it before)
    settings_sync::begin(c.clone());
    unified::set_active(&user, c.clone());
    let p = crate::config_path();
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    let _ = std::fs::write(&p, format!("{server}\n{user}\n"));
    if let Some(v) = remember.filter(|_| is_current(gen)) { remember_session(&c, v, server, &user, origin); }
    *LOGIN_USER.lock().unwrap() = user.clone();
    is_current(gen).then(|| Session { name: c.username.clone(), client: c, user, host: restore::server_host(server) })
}

/// What start-up finds in the secret store.
pub enum Startup {
    /// A remembered session: restore it with [`restore_connect`] (show "Signing in…").
    Restore(Value, secrets::Source),
    /// Kept as it is (only a new sign-in replaces it); the form shows this line.
    Unreadable(String),
    /// The startup entry is listed for repair or removal without opening a connection.
    NeedsAttention,
    /// Nothing remembered: the form.
    Form,
}

pub fn startup() -> Startup {
    match oauth::remembered_status_with_source() {
        (oauth::Remembered::Some(v), source) if restore::can_restore(&v) => Startup::Restore(v, source),
        (oauth::Remembered::Some(_), source) => {
            restore::log(&restore::line(source.label(), "unknown", false, "unreadable"));
            Startup::NeedsAttention
        }
        (oauth::Remembered::Unreadable, source) => {
            restore::log(&restore::line(source.label(), "unknown", false, "unreadable"));
            Startup::Unreadable("Your saved sign-in could not be read; sign in again.".into())
        }
        (oauth::Remembered::Missing, source) => {
            restore::log(&restore::line(source.label(), "none", false, "none"));
            Startup::Form
        }
    }
}

/// Connect with a remembered session (blocking; startup and account switching).
/// `switching`: an account switch from a running session, which a failure must not end.
/// `source`: at start-up, where the stored entry came from (for the one diagnostic line).
/// A start-up failure that is not the server turning the sign-in down is retried with backoff
/// (`restore::restore_outcome`), then reported with "Try again" available ([`retry_value`]); the
/// stored entry stays until the user signs in again or out. `None`: another sign-in or sign-out
/// happened meanwhile. `Err((message, rejected))`.
pub fn restore_connect(v: Value, switching: bool, source: Option<secrets::Source>, gen: u64) -> Option<(Result<jmap::Client, (String, bool)>, Value)> {
    let server = v["server"].as_str().unwrap_or("").to_string();
    let user = v["user"].as_str().unwrap_or("").to_string();
    let kind = v["kind"].as_str().unwrap_or("").to_string();
    // the stored value the current attempt uses: a retry starts from the store as it is then,
    // because an attempt that refreshed and failed afterwards has rotated the token
    let mut v = v;
    let mut attempt = 0;
    let res = loop {
        if !restore::can_restore(&v) {
            break Err(("This saved account needs attention. Sign in again from Manage accounts.".into(), true));
        }
        let e = match restore::connect(&v) {
            Ok(c) => break Ok(c),
            Err(e) => e,
        };
        if switching {
            let rejected = auth_rejected(&e);
            let who = restore::who(&user, &server);
            // a turned-down message already names the account
            let msg = if rejected { format!("Could not switch. {}", restore::turned_down(&who, &e)) } else { format!("Could not switch to {who}: {e}") };
            break Err((msg, rejected));
        }
        match restore::restore_outcome(&e, attempt, &user, &server) {
            restore::RestoreOutcome::Retry(d) => {
                std::thread::sleep(d);
                if !is_current(gen) { return None; }
                v = restore::retry_value(&v, &oauth::remembered_status());
                attempt += 1;
            }
            restore::RestoreOutcome::ShowForm(msg) => break Err((msg, auth_rejected(&e))),
        }
    };
    if let Some(source) = source {
        let outcome = match &res { Ok(_) => "ok", Err((_, true)) => "rejected", Err(_) => "transient" };
        restore::log(&restore::line(source.label(), &kind, user.is_empty(), outcome));
    }
    // start-up: "Try again" when the server was not asked
    if let Err((_, false)) = &res { if !switching { *RESTORE_PENDING.lock().unwrap() = Some(v.clone()); } }
    Some((res, v))
}

/// What to remember after a successful restore, and its origin, for [`begin_session`].
pub fn restored_remember(v: &Value) -> (Option<Value>, oauth::Origin) {
    (Some(json!({"kind": v["kind"], "pass": v["pass"]})), oauth::Origin::Restore { read: v["refresh"].as_str().map(String::from) })
}

/// "Try again" on the login form: the stored value as it is now (another window may have rotated
/// it), else the one held; a stored entry that is gone was signed out (perhaps by another window)
/// and is not brought back from the copy held here.
pub fn retry_value() -> Option<Value> {
    match oauth::remembered_status() {
        oauth::Remembered::Some(v) => Some(v),
        oauth::Remembered::Unreadable => RESTORE_PENDING.lock().unwrap().clone(),
        oauth::Remembered::Missing => { *RESTORE_PENDING.lock().unwrap() = None; None }
    }
}

/// "Add account": the current session is put aside (its account stays signed in) for the form.
pub fn add_account(st: &Shared, srv: &server_settings::Shared) {
    server_settings::reset(srv);
    SESSION_GEN.fetch_add(1, Ordering::SeqCst);
    *st.lock().unwrap() = None;
    // what is still waiting goes to the account being left; the next one's pull waits for it
    settings_sync::leave(false);
    server_settings::set_account(srv, "");
}

/// Before an account switch: settings changed in the last seconds go to the account being left.
/// The current session stays until the new one is up ([`restore_connect`] with `switching`).
pub fn before_switch(srv: &server_settings::Shared) {
    server_settings::reset(srv);
    settings_sync::flush();
}

/// Sign-in or switch work in flight (the browser wait of single sign-on among it) is let go: its
/// result is dropped (`is_current`) and the single sign-on's wait ends.
pub fn cancel_pending() { SESSION_GEN.fetch_add(1, Ordering::SeqCst); }

/// The session ended without a sign-out: the server turned its sign-in down. What it left on
/// this computer stays (the user signs in again and keeps it); everything that runs for the
/// session stops. The caller drops the client it holds (`Shared`).
pub fn end_session_keep_data() {
    SESSION_GEN.fetch_add(1, Ordering::SeqCst);
    stop_session_services();
}

/// What runs for a session stops, without a new generation: a session nobody got to use (a
/// cancelled sign-in's) must not end the one that is signing in next.
pub fn stop_session_services() {
    admin::bind_session(None);
    livesync::forget_all();
    settings_sync::stop();
    unified::clear();
}

/// The UI took the sign-in of `gen` as its own: only now is it remembered (blocking: the secret
/// store; a worker). A sign-in the user cancelled meanwhile is never saved.
pub fn confirm_sign_in(st: &Shared, c: &Arc<jmap::Client>, user: &str, server: &str, entry: security::FormEntry, gen: u64) {
    let held = st.lock().unwrap_or_else(|e| e.into_inner());
    if !held.as_ref().is_some_and(|active| Arc::ptr_eq(active, c)) || !is_current(gen) { return; }
    match entry {
        security::FormEntry::Remember(v) => remember_session(c, v, server, user, oauth::Origin::SignIn),
        security::FormEntry::Repair(v) => { oauth::repair_account(&v); }
        security::FormEntry::Nothing => {}
    }
}

/// Forget a secondary or disconnected login using local data alone.
pub fn remove_saved_login(id: &oauth::LoginId, active: Option<&oauth::LoginId>) -> Result<(), String> {
    let result = oauth::forget_login(id);
    if result == oauth::LoginRemoval::Retry {
        return Err(removal_issue(&result).unwrap().into());
    }
    let client = unified::forget_login(id);
    let state = client.as_ref().map(|c| {
        crate::writeq::global().forget(&crate::writeq::key(c));
        c.state_key()
    });
    let remaining = remaining_logins(&result, active);
    signout::wipe_login(id, state.as_deref(), remaining.as_deref());
    if remaining.as_ref().is_some_and(Vec::is_empty) { signout::wipe_last(); }
    removal_issue(&result).map_or(Ok(()), |e| Err(e.into()))
}

fn removal_issue(result: &oauth::LoginRemoval) -> Option<&'static str> {
    match result {
        oauth::LoginRemoval::Complete(_) => None,
        oauth::LoginRemoval::InventoryUnavailable => Some("Could not verify all saved sign-ins. Shared data was kept. Try Remove again in Manage accounts."),
        oauth::LoginRemoval::Retry => Some("Could not remove the saved sign-in. Try Remove again in Manage accounts."),
    }
}

fn remaining_logins(result: &oauth::LoginRemoval, active: Option<&oauth::LoginId>) -> Option<Vec<oauth::LoginId>> {
    let oauth::LoginRemoval::Complete(remaining) = result else { return None; };
    let mut all = remaining.clone();
    all.extend(active.cloned());
    all.extend(unified::connected().into_iter().map(|(user, c)| oauth::LoginId { user, server: c.base.clone() }));
    Some(all)
}

/// Sign out of the session in use (`account`: the name shown for it). Wipes what the account left
/// on this computer, forgets its saved sign-in (unless the account security page keeps it) and
/// revokes its tokens. `None`: the sign-out does not apply (the security page ended another
/// account's session meanwhile).
pub fn sign_out(st: &Shared, srv: &server_settings::Shared, account: &str) -> Option<String> {
    // the check and the take under one lock: a switch that finishes on its worker thread
    // cannot put another account in between
    let client = {
        let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
        let mut only = SIGN_OUT_ONLY.lock().unwrap_or_else(|e| e.into_inner());
        if !security::sign_out_applies(g.as_ref().map(|c| c.state_key()).as_deref(), only.as_deref()) { return None; }
        let client = g.take()?;
        *only = None;
        // under the session's lock: a sign-in finishing now sees the new generation and drops
        SESSION_GEN.fetch_add(1, Ordering::SeqCst);
        admin::bind_session(None);
        client
    };
    server_settings::reset(srv);
    // nothing of this account's out-of-office page stays to be shown or written elsewhere
    server_settings::set_account(srv, "");
    *RESTORE_PENDING.lock().unwrap() = None;
    crate::writeq::global().forget(&crate::writeq::key(&client));
    // the account list is keyed by the name typed on the login form
    let login = std::mem::take(&mut *LOGIN_USER.lock().unwrap());
    let id = oauth::LoginId { user: if login.is_empty() { account.into() } else { login }, server: client.base.clone() };
    let keep = KEEP_SAVED_SIGN_IN.load(Ordering::SeqCst);
    let removal = (!keep).then(|| oauth::forget_login(&id));
    unified::forget_login(&id);
    let remaining = removal.as_ref().and_then(|out| remaining_logins(out, None));
    let last = remaining.as_ref().is_some_and(Vec::is_empty);
    unified::clear();
    // the reminder runners would write their state again after the wipe
    reminders::stop();
    // settings changed in the last seconds go to this account (not the next one); after the
    // last account, its synced settings go back to defaults (Bulwark flushSync, forgetSyncedSettings)
    settings_sync::leave(last);
    if let Some(t) = client.tokens().filter(|_| removal.as_ref().is_none_or(|out| matches!(out, oauth::LoginRemoval::Complete(_)))) {
        let base = client.base.clone();
        std::thread::spawn(move || {
            settings_sync::wait_flushes(std::time::Duration::from_secs(8));
            oauth::revoke(&base, &t);
        });
    }
    crate::avatars::signed_out();
    // a chat answer still coming must not write the account's file again
    bodycache::with(|b| b.clear());
    crate::listcache::with(|l| l.clear());
    crate::smart_compose::forget_session();
    // what was read from the account's address book; the book itself stays on the server
    trustbook::clear();
    livesync::forget_all();
    if removal.as_ref().is_some_and(|out| *out != oauth::LoginRemoval::Retry) {
        signout::wipe_login(&id, Some(&client.state_key()), remaining.as_deref());
    }
    if last { signout::wipe_last(); }
    // the list's own state goes too: a page still loading must not append rows of this account
    mail::forget_list();
    // a credential that stayed in the keychain is not "signed out"
    Some(removal.as_ref().and_then(removal_issue).unwrap_or("Signed out.").into())
}

/// The account security page ended the session of account `key` (its `state_key`; a password
/// change): sign out through [`sign_out`], keeping the saved sign-in unless the change cleared it
/// (security.rs decided), and only while that account is the one in use. Returns the form's status
/// line with `msg` after the sign-out's own (so a keychain warning stays visible); `None` when
/// the sign-out did not apply (another account is in use now). The UI registers this with
/// `security::set_sign_out_hook`, hopping to its own thread.
pub fn session_ended(st: &Shared, srv: &server_settings::Shared, account: &str, key: String, msg: &str) -> Option<String> {
    *SIGN_OUT_ONLY.lock().unwrap_or_else(|e| e.into_inner()) = Some(key);
    KEEP_SAVED_SIGN_IN.store(true, Ordering::SeqCst);
    let out = sign_out(st, srv, account);
    KEEP_SAVED_SIGN_IN.store(false, Ordering::SeqCst);
    // still set: the sign-out did not apply
    SIGN_OUT_ONLY.lock().unwrap_or_else(|e| e.into_inner()).take();
    out.map(|status| security::append_status(&status, msg))
}

// ---------------- push and notifications ----------------

/// A stream opening checks all supported sources. Each view can use its own saved
/// state to catch up without transferring the collection again.
fn reconnect_types(c: &jmap::Client) -> std::collections::HashSet<String> {
    livesync::push_types(c, true).into_iter().chain(["SharedMailbox", "SharedEmail", "Reconnect"])
        .map(String::from).collect()
}

#[test]
fn every_reconnect_checks_mail_and_supported_pim_types() {
    let c = jmap::Client::fake("https://reconnect.example.test", "a",
        &[crate::calendar::CAL, "urn:ietf:params:jmap:contacts", "urn:ietf:params:jmap:submission",
          "urn:ietf:params:jmap:principals", crate::files::CAP], |_| unreachable!());
    let types = reconnect_types(&c);
    for ty in ["Reconnect", "Mailbox", "SharedMailbox", "Identity", "ShareNotification",
        "CalendarEventNotification", "AddressBook", "CalendarEvent", "FileNode"] {
        assert!(types.contains(ty), "{ty}");
    }
}

/// Live updates: listen to the JMAP event stream and hand `on_change` the data types a
/// StateChange names. The stream is re-opened with exponential backoff (2 s .. 5 min, with
/// jitter) after it drops or goes silent. A rejected sign-in is final: `on_rejected` runs once
/// (tell the user to sign in again) and the watcher ends. A new session ends it too.
pub fn watch_push(c: Arc<jmap::Client>, on_change: impl Fn(std::collections::HashSet<String>, Option<livesync::ActivityPush>) + Send + 'static, on_rejected: impl FnOnce() + Send + 'static) {
    let gen = SESSION_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let live = move || is_current(gen);
    std::thread::spawn(move || {
        let mut backoff = 2u64;
        let mut more = true;
        loop {
            if !live() { return; }
            let started = std::time::Instant::now();
            let types_wanted = livesync::push_types(&c, more);
            let mut opened = false;
            let res = c.watch(&types_wanted, &mut |ev| {
                if !live() { return false; }
                if ev == jmap::PushEvent::Open { opened = true; }
                let (types, activity) = match ev {
                    jmap::PushEvent::Open => (reconnect_types(&c), None),
                    jmap::PushEvent::State(v) => (livesync::pushed_types(&v, &c.account), Some(livesync::activity_push_accounts(&v))),
                    _ => return true,
                };
                if !types.is_empty() {
                    if activity.is_none() || types.contains("ShareNotification") { let _ = c.refresh_session(); }
                    on_change(types, activity);
                }
                true
            });
            if !live() { return; }
            if res.as_ref().err().is_some_and(|e| auth_rejected(e)) { on_rejected(); return; }
            // a server that does not know the newer types may refuse or drop the stream: again without them
            if livesync::retry_without_more(more, opened, res.as_ref().err().map(|e| e.as_str())) {
                // the files view can no longer be kept fresh by push: the next visit loads it
                livesync::unfollow(livesync::View::Files);
                more = false;
                continue;
            }
            if started.elapsed() > std::time::Duration::from_secs(120) { backoff = 2; }
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() as u64).unwrap_or(0);
            let wait = backoff * 1000 + nanos % (backoff * 500);
            std::thread::sleep(std::time::Duration::from_millis(wait));
            backoff = (backoff * 2).min(300);
        }
    });
}

/// The unread mail already seen, per account (`state_key`): only what is new after the first
/// look at an account is told about.
static NOTIFIED: Mutex<Option<std::collections::HashMap<String, std::collections::HashSet<String>>>> = Mutex::new(None);

/// The settings a new-mail notification goes by.
pub struct NewMailPrefs {
    /// emailNotificationsEnabled (default on).
    pub enabled: bool,
    /// Bulwark: Do not disturb keeps every notification quiet.
    pub dnd: bool,
    /// emailNotificationSound (default on).
    pub sound: bool,
    /// notificationSoundChoice (lib/notification-sound.ts).
    pub tone: notify::Tone,
    /// desktop.notificationPreview (default on): the sender, subject and preview in the toast.
    pub preview: bool,
}

impl NewMailPrefs {
    pub fn of(p: &settings::Settings) -> NewMailPrefs {
        NewMailPrefs {
            enabled: p.bool("emailNotificationsEnabled", true),
            dnd: p.bool("doNotDisturb", false),
            sound: p.bool("emailNotificationSound", true),
            tone: notify::chosen_tone(p),
            preview: p.bool(notify::PREVIEW_KEY, true),
        }
    }
}

/// The notification for mail that arrived together; None when notifications are off, under Do
/// not disturb, or with nothing new. `archive`: the account has an Archive folder.
pub fn new_mail_note(p: &NewMailPrefs, batch: &[notify::NewMail], login: &str, archive: bool) -> Option<notify::Note> {
    if !p.enabled || p.dnd { return None; }
    let mut n = notify::mail_note(batch, login, p.sound, archive)?;
    n.tone = p.tone;
    Some(if p.preview { n } else { notify::without_content(n, batch.len()) })
}

/// New mail into the notification centre (the bell): one entry per message, whatever Do not
/// disturb says (it keeps the toast and the sound quiet, not the list).
pub fn record_new_mail(batch: &[notify::NewMail], account: &str) {
    for m in batch.iter().take(10) {
        let who = if m.sender.is_empty() { "New message" } else { m.sender.as_str() };
        notices::record_kind(notices::Kind::Mail, notices::Level::Info, who, &m.subject, &notify::mail_context(&m.id, &m.mailbox, account));
    }
}

/// Desktop notification for newly arrived unread inbox mail (Bulwark: emailNotificationsEnabled,
/// lib/desktop/mail-notifications.ts): mail that arrives together is told about once, one
/// message with Archive / Mark as read / Delete, several as a count that opens the Inbox.
/// The first call of a run only records what is there. Runs on its own thread.
pub fn check_new_mail(c: Arc<jmap::Client>) {
    let prefs = settings::Settings::load();
    let how = NewMailPrefs::of(&prefs);
    if !how.enabled { return; }
    let gen = session_gen();
    // Bulwark pushNotifyInboxOnly (default off: every folder except Junk, Trash, Sent and Drafts)
    let inbox_only = prefs.bool("pushNotifyInboxOnly", false);
    let prefs_mutes = prefs.prefs.get(folders::KEY_MUTES).cloned();
    std::thread::spawn(move || {
        let Ok(roles) = c.role_ids() else { return };
        let Some(inbox) = roles.get("inbox") else { return };
        let skip: Vec<String> = ["junk", "trash", "sent", "drafts", "archive"].iter().filter_map(|r| roles.get(*r).cloned()).collect();
        let place = if inbox_only { json!({"inMailbox": inbox}) } else { json!({"inMailboxOtherThan": skip}) };
        let Ok((list, _, _)) = c.list(json!({"operator": "AND", "conditions": [place, {"notKeyword": "$seen"}]}), 0, 10) else { return };
        let mut guard = NOTIFIED.lock().unwrap();
        let known = guard.get_or_insert_with(Default::default);
        let first_run = !known.contains_key(&c.state_key());
        let seen = known.entry(c.state_key()).or_default();
        let mut batch = vec![];
        // per-folder notification mutes (Bulwark notificationMutes, lib/desktop/new-mail.ts:42-47)
        let mutes = folders::Mutes::decode(prefs_mutes.as_ref());
        for m in list.iter().rev() {
            let id = m["id"].as_str().unwrap_or("").to_string();
            // a muted message is still marked as told about: unmuting later must not replay it
            let counted = folders::counted_mailboxes(&folders::mailbox_ids(m), inbox_only, inbox, &skip);
            if seen.insert(id.clone()) && !first_run && !folders::silenced(&mutes, &c.account, &counted) {
                batch.push(notify::NewMail {
                    id,
                    mailbox: gsearch::hit_folder(m, std::slice::from_ref(inbox)),
                    sender: mail::sender(m),
                    subject: m["subject"].as_str().unwrap_or("").to_string(),
                    preview: mail::clean_preview(m["preview"].as_str().unwrap_or("")),
                });
            }
        }
        drop(guard);
        batch.reverse();
        // signed out or switched meanwhile: nothing to tell
        if !is_current(gen) { return; }
        record_new_mail(&batch, &unified::login_of(&c));
        if let Some(n) = new_mail_note(&how, &batch, &unified::login_of(&c), roles.contains_key("archive")) { notify::show(n); }
    });
}

/// Legacy chat file name, retained for the sign-out cleanup.
pub fn chat_file(user: &str) -> String {
    let safe: String = user.chars().map(|c| if c.is_alphanumeric() || c == '.' || c == '@' || c == '-' { c } else { '_' }).collect();
    if safe.is_empty() { "chat.json".to_string() } else { format!("chat-{safe}.json") }
}

// ---------------- settings ----------------

/// The account the settings pages describe.
pub fn account_info(st: &Shared) -> settings::Account {
    let c = st.lock().unwrap().clone();
    settings::Account::from_client(c.as_deref())
}

/// A settings page as shown: its tabs, title and rows. `query` non-empty: search results across
/// the pages. The server-backed pages (`server_settings`) are bound to the signed-in account
/// first, so another account's out-of-office data, identities and masked addresses never show.
pub fn settings_page(p: &settings::Settings, conf: &ai::Config, st: &Shared, srv: &server_settings::Shared, tab: &str, query: &str, advanced: bool) -> (Vec<crate::ui_types::SettingTab>, String, Vec<crate::ui_types::SettingRow>) {
    let client = st.lock().unwrap().clone();
    server_settings::set_account(srv, &client.as_ref().map(|c| c.state_key()).unwrap_or_default());
    if let Some(c) = &client { server_settings::claim(srv, &c.state_key(), &c.username, &c.base); }
    let acc = account_info(st);
    let tabs = p.tab_models(advanced);
    if !query.trim().is_empty() {
        return (tabs, format!("Search: {query}"), p.search(query.trim(), conf, &acc, advanced));
    }
    let rows = p.rows_with(tab, conf, &acc, &mut |part, rows| with_server_rows(p, srv, part, rows));
    (tabs, p.title(tab), rows)
}

/// A page's rows with what the server-backed pages add (`server_settings::rows`): the account's
/// quota, identities, out of office, filters, recovery, account security.
pub fn with_server_rows(p: &settings::Settings, srv: &server_settings::Shared, tab: &str, mut rows: Vec<crate::ui_types::SettingRow>) -> Vec<crate::ui_types::SettingRow> {
    if let Some(extra) = server_settings::rows(tab, srv, p) {
        if tab == "account" {
            // the storage meter sits in the account's card above the server, as the mockup has it
            // (settings-accounts: Storage usage, then JMAP server)
            let (meters, rest): (Vec<_>, Vec<_>) = extra.into_iter().partition(|r| r.kind == "meter");
            let at = rows.iter().position(|r| r.label == "JMAP server").unwrap_or(rows.len());
            rows.splice(at..at, meters);
            rows.extend(rest);
        } else if tab == "composing" { rows.extend(extra); }
        else if tab == "security" {
            // the server's account security (and masked addresses) replaces the schema's empty headings it covers
            rows.retain(|r| !(r.kind == "section" && matches!(r.label.as_str(), "Account security" | "Encryption")));
            rows.splice(0..0, extra);
        } else { rows = extra; }
    }
    if tab == "security" { rows = settings::security_or_note(rows, server_settings::security_answered_empty(srv)); }
    rows
}

/// Load a server-backed settings page for the signed-in account (blocking); then rebuild it with
/// [`settings_page`].
pub fn load_settings_page(st: &Shared, srv: &server_settings::Shared, tab: &str) {
    let Some(c) = st.lock().unwrap().clone() else { return };
    // the pages are for this account now: another one's data is dropped, and is not written back
    server_settings::set_account(srv, &c.state_key());
    server_settings::load(tab, &c, srv);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_login_only_yields_credentials_after_authentication_and_jmap_discovery() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let complete = r#"{"apiUrl":"/api","primaryAccounts":{"urn:ietf:params:jmap:mail":"a1"},"username":"mail"}"#;
        for (status, body, expected_error) in [
            ("401 Unauthorized", "{}", Some("Wrong username, password or 2FA code")),
            ("200 OK", r#"{"apiUrl":"/api","username":"mail"}"#, Some("Account has no mail capability")),
            ("200 OK", r#"{"apiUrl":"","primaryAccounts":{"urn:ietf:params:jmap:mail":"a1"}}"#, Some("The server's API address is not valid.")),
            ("200 OK", complete, None),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
                let mut request = BufReader::new(&stream).lines().map(|l| l.unwrap());
                assert!(request.next().unwrap().starts_with("GET /.well-known/jmap "));
                assert!(request.take_while(|l| !l.is_empty()).any(|l| l.eq_ignore_ascii_case("authorization: Basic bWFpbDpmaXh0dXJl")));
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            });
            let result = sign_in_form(&base, "mail", "fixture", "", true);
            server.join().unwrap();
            match (result, expected_error) {
                (Err(actual), Some(expected)) => assert_eq!(actual, expected),
                (Ok((client, security::FormEntry::Remember(v))), None) => {
                    assert_eq!(client.username, "mail");
                    assert!(restore::can_restore(&v));
                }
                _ => panic!("unexpected JMAP sign-in result"),
            }
        }
    }

    #[test]
    fn do_not_disturb_and_the_setting_keep_new_mail_quiet() {
        let batch = [notify::NewMail { id: "e1".into(), mailbox: "mb".into(), sender: "Ada".into(), subject: "Plans".into(), preview: String::new() }];
        let of = |pairs: &[(&str, bool)]| NewMailPrefs::of(&settings::Settings::with_prefs(pairs.iter().map(|(k, v)| (k.to_string(), json!(v))).collect()));
        let n = new_mail_note(&of(&[]), &batch, "me@example.org", true).unwrap();
        assert_eq!(n.context, "mail:e1@mb@me@example.org");
        assert!(n.sound);
        assert!(new_mail_note(&of(&[("doNotDisturb", true)]), &batch, "me", true).is_none());
        assert!(new_mail_note(&of(&[("emailNotificationsEnabled", false)]), &batch, "me", true).is_none());
        assert!(!new_mail_note(&of(&[("emailNotificationSound", false)]), &batch, "me", true).unwrap().sound);
        assert!(new_mail_note(&of(&[]), &[], "me", true).is_none());
    }

    #[test]
    fn hidden_preview_keeps_the_message_out_of_the_toast() {
        let m = |id: &str| notify::NewMail { id: id.into(), mailbox: "mb".into(), sender: "Ada".into(), subject: "Plans".into(), preview: "secret".into() };
        let of = |on: bool| NewMailPrefs::of(&settings::Settings::with_prefs([(notify::PREVIEW_KEY.to_string(), json!(on))].into_iter().collect()));
        let shown = new_mail_note(&of(true), &[m("e1")], "me", true).unwrap();
        assert!(shown.body.contains("Plans") && shown.title == "Ada");
        let one = new_mail_note(&of(false), &[m("e1")], "me", true).unwrap();
        assert_eq!((one.title.as_str(), one.body.as_str()), ("New mail", ""));
        // the click and the buttons still work
        assert_eq!(one.context, shown.context);
        assert_eq!(one.actions, shown.actions);
        let two = new_mail_note(&of(false), &[m("e2"), m("e1")], "me", true).unwrap();
        assert_eq!((two.title.as_str(), two.body.as_str()), ("2 new messages", ""));
        assert!(NewMailPrefs::of(&settings::Settings::with_prefs(Default::default())).preview);
    }

    #[test]
    fn chat_file_names_are_safe() {
        assert_eq!(chat_file(""), "chat.json");
        assert_eq!(chat_file("a b/c@x.org"), "chat-a_b_c@x.org.json");
    }

    #[test]
    fn initials_take_two_letters() {
        assert_eq!(initials("jane.doe@x"), "JA");
        assert_eq!(initials("--"), "?");
    }


    #[test]
    fn an_ended_session_of_another_account_does_not_sign_out() {
        let st: Shared = Arc::new(Mutex::new(None));
        assert_eq!(session_ended(&st, &Default::default(), "a@x", "other-key".into(), "Password changed."), None);
        assert!(SIGN_OUT_ONLY.lock().unwrap().is_none(), "the marker does not outlive the attempt");
        assert!(!KEEP_SAVED_SIGN_IN.load(Ordering::SeqCst));
    }

}
