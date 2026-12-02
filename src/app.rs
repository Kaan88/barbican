//! The account session and the work that used to sit in the window's callbacks, without a window:
//! signing in (form and single sign-on), restoring a remembered session, signing out, the push
//! stream, new-mail notifications, the assistant's chat turns and the settings page rows.
//!
//! Each operation returns what a view needs to show (a status line, rows, a client); the new UI
//! (docs/UI-TOOLKIT-EVAL.md, U2-U4) calls these and draws the result. The session generation
//! (`SESSION_GEN`) makes work started for one session drop its result once another sign-in or a
//! sign-out has happened.
use crate::{admin, agent, ai, bodycache, config_dir, folders, gsearch, jmap, livesync, mail, notices, notify, oauth, platform, reminders, restore, secrets, security, server_settings, settings, settings_sync, signout, trustbook, unified, Shared};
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

/// The account name the assistant's chat file is kept under (empty while signed out).
static CHAT_USER: Mutex<String> = Mutex::new(String::new());
/// The user name as typed on the login form (the key of the account switcher's list).
static LOGIN_USER: Mutex<String> = Mutex::new(String::new());

/// The remembered accounts, by the name typed on the login form (the account switcher).
pub fn account_names() -> Vec<String> {
    oauth::accounts().iter().filter_map(|a| a["user"].as_str().map(String::from)).collect()
}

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
pub fn sign_in_form(server: &str, user: &str, pass: &str, totp: &str, remember: bool) -> (Result<jmap::Client, String>, Option<Value>) {
    let res = jmap::Client::connect(server, user, pass, totp);
    let rem = match security::form_sign_in_entry(&oauth::accounts(), server, user, pass, totp, remember) {
        security::FormEntry::Remember(v) => Some(v),
        security::FormEntry::Repair(v) => { if res.is_ok() { oauth::repair_account(&v); } None }
        security::FormEntry::Nothing => None,
    };
    (res, rem)
}

/// Single sign-on in the browser (blocking). `client_id` empty: mdmail's own.
pub fn sign_in_sso(server: &str, user: &str, client_id: &str, remember: bool, gen: u64) -> (Result<jmap::Client, String>, Option<Value>) {
    let client = if client_id.trim().is_empty() { "mdmail" } else { client_id.trim() };
    let base = jmap::normalize_base(server);
    let res = oauth::sign_in(&base, user, client, gen).and_then(|t| jmap::Client::connect_oauth(&base, t));
    (res, remember.then(|| json!({"kind": "oauth"})))
}

/// `origin`: a new sign-in, or a session restored from the store (see `oauth::Origin`).
fn remember_session(c: &jmap::Client, mut v: Value, server: &str, user: &str, origin: oauth::Origin) {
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
    oauth::remember(&v, origin);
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
    *CHAT_USER.lock().unwrap() = c.username.clone();
    *LOGIN_USER.lock().unwrap() = user.clone();
    is_current(gen).then(|| Session { name: c.username.clone(), client: c, user, host: restore::server_host(server) })
}

/// What start-up finds in the secret store.
pub enum Startup {
    /// A remembered session: restore it with [`restore_connect`] (show "Signing in…").
    Restore(Value, secrets::Source),
    /// Kept as it is (only a new sign-in replaces it); the form shows this line.
    Unreadable(String),
    /// Nothing remembered: the form.
    Form,
}

pub fn startup() -> Startup {
    match oauth::remembered_status_with_source() {
        (oauth::Remembered::Some(v), source) => Startup::Restore(v, source),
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
pub fn confirm_sign_in(c: &jmap::Client, user: &str, server: &str, remember: Option<Value>, gen: u64) {
    if let Some(v) = remember.filter(|_| is_current(gen)) { remember_session(c, v, server, user, oauth::Origin::SignIn); }
}

/// A sign-out that applied: the line the form shows, and whether it was the last account.
pub struct SignedOut {
    pub status: String,
    pub last: bool,
}

/// Sign out of the session in use (`account`: the name shown for it). Wipes what the account left
/// on this computer, forgets its saved sign-in (unless the account security page keeps it) and
/// revokes its tokens. `None`: the sign-out does not apply (the security page ended another
/// account's session meanwhile).
pub fn sign_out(st: &Shared, srv: &server_settings::Shared, account: &str) -> Option<SignedOut> {
    // the check and the take under one lock: a switch that finishes on its worker thread
    // cannot put another account in between
    let taken = {
        let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
        let mut only = SIGN_OUT_ONLY.lock().unwrap_or_else(|e| e.into_inner());
        if !security::sign_out_applies(g.as_ref().map(|c| c.state_key()).as_deref(), only.as_deref()) { return None; }
        *only = None;
        // under the session's lock: a sign-in finishing now sees the new generation and drops
        SESSION_GEN.fetch_add(1, Ordering::SeqCst);
        admin::bind_session(None);
        g.take()
    };
    server_settings::reset(srv);
    // nothing of this account's out-of-office page stays to be shown or written elsewhere
    server_settings::set_account(srv, "");
    *RESTORE_PENDING.lock().unwrap() = None;
    let (mut owner, mut server, mut revoke) = (None, String::new(), None);
    let avatar_scope = taken.as_ref().map(|c| crate::avatars::account_scope(&c.state_key()));
    if let Some(c) = taken {
        // its mail writes still waiting are not sent (the account's data goes below)
        crate::writeq::global().forget(&crate::writeq::key(&c));
        server = c.base.clone();
        owner = Some(reminders::owner_key(&c.base, &c.username));
        revoke = c.tokens().map(|t| (c.base.clone(), t));
    }
    // the account list is keyed by the name typed on the login form
    let login = std::mem::take(&mut *LOGIN_USER.lock().unwrap());
    let keep = KEEP_SAVED_SIGN_IN.load(Ordering::SeqCst);
    let forgot = if keep { signout::Forgot { last: false, cleared: true } } else { signout::forget_keyring(&[login.as_str(), account], &server) };
    let last = forgot.last;
    // the reminder runners would write their state again after the wipe
    reminders::stop();
    // settings changed in the last seconds go to this account (not the next one); after the
    // last account, its synced settings go back to defaults (Bulwark flushSync, forgetSyncedSettings)
    settings_sync::leave(last);
    if let Some((base, t)) = revoke {
        std::thread::spawn(move || {
            settings_sync::wait_flushes(std::time::Duration::from_secs(8));
            oauth::revoke(&base, &t);
        });
    }
    crate::avatars::signed_out();
    // a chat answer still coming must not write the account's file again
    CHAT_USER.lock().unwrap().clear();
    bodycache::with(|b| b.clear());
    crate::listcache::with(|l| l.clear());
    crate::smart_compose::forget_session();
    unified::clear();
    if last { settings::forget_trusted_senders(); }
    // what was read from the account's address book; the book itself stays on the server
    trustbook::clear();
    livesync::forget_all();
    // the notification centre goes with the last account (Bulwark onFullSignOut), before the wipe
    // removes its file
    if last { crate::notices::forget(); } else { crate::notices::forget_account(&[login.as_str(), account]); }
    // the account's files on disk; synchronously: the wipe's thread retries locked files and may
    // not finish before the program quits
    signout::wipe(signout::Who { user: account.to_string(), owner, avatar_scope, last, webview_live: platform::other_of_profile_running() });
    // the list's own state goes too: a page still loading must not append rows of this account
    mail::forget_list();
    // a credential that stayed in the keychain is not "signed out"
    let status = if forgot.cleared { "Signed out.".to_string() } else {
        format!("Signed out here, but your saved sign-in could not be removed from {}. Remove the mdmail entries there yourself.", platform::keystore_name())
    };
    Some(SignedOut { status, last })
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
    out.map(|o| security::append_status(&o.status, msg))
}

// ---------------- push and notifications ----------------

/// EventSource does not replay missed changes. Allow a catch-up at most every 15 minutes
/// across stream opens, independently of normal StateChange delivery.
#[derive(Default)]
struct ReconnectRefresh(Option<std::time::Instant>);

impl ReconnectRefresh {
    const MIN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15 * 60);

    fn should_refresh(&mut self, now: std::time::Instant) -> bool {
        if self.0.is_some_and(|last| now.saturating_duration_since(last) < Self::MIN_INTERVAL) { return false; }
        self.0 = Some(now);
        true
    }
}

#[cfg(test)]
#[test]
fn churned_streams_get_only_periodic_catch_up() {
    use std::time::{Duration, Instant};
    let now = Instant::now();
    let mut refresh = ReconnectRefresh::default();
    assert!(refresh.should_refresh(now));
    for seconds in [2, 120, 240, 360, 480, 600, 720, 840, 899] {
        assert!(!refresh.should_refresh(now + Duration::from_secs(seconds)));
    }
    assert!(refresh.should_refresh(now + Duration::from_secs(900)));
    assert!(!refresh.should_refresh(now + Duration::from_secs(902)));
}

/// Live updates: listen to the JMAP event stream and hand `on_change` the data types a
/// StateChange names. The stream is re-opened with exponential backoff (2 s .. 5 min, with
/// jitter) after it drops or goes silent. A rejected sign-in is final: `on_rejected` runs once
/// (tell the user to sign in again) and the watcher ends. A new session ends it too.
pub fn watch_push(c: Arc<jmap::Client>, on_change: impl Fn(std::collections::HashSet<String>) + Send + 'static, on_rejected: impl FnOnce() + Send + 'static) {
    let gen = SESSION_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let live = move || is_current(gen);
    std::thread::spawn(move || {
        let mut backoff = 2u64;
        let mut more = true;
        let mut reconnect_refresh = ReconnectRefresh::default();
        loop {
            if !live() { return; }
            let started = std::time::Instant::now();
            let types_wanted = livesync::push_types(&c, more);
            let mut opened = false;
            let res = c.watch(&types_wanted, &mut |ev| {
                if !live() { return false; }
                if ev == jmap::PushEvent::Open { opened = true; }
                let types: std::collections::HashSet<String> = match ev {
                    jmap::PushEvent::Open if reconnect_refresh.should_refresh(std::time::Instant::now()) => types_wanted.iter().copied().chain(["SharedMailbox", "SharedEmail"]).map(String::from).collect(),
                    jmap::PushEvent::State(v) => livesync::pushed_types(&v, &c.account),
                    _ => Default::default(),
                };
                if !types.is_empty() { on_change(types); }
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

// ---------------- the assistant's chat ----------------

/// The quick prompts offered under the chat box.
pub const QUICK: [&str; 6] = ["Catch me up", "Summarize this email", "Summarize this conversation", "To-dos and dates", "Reply ideas", "Triage my inbox"];

/// The chips under the chat box: the quick prompts, then the user's saved prompts.
pub fn prompt_chips(c: &ai::Config) -> Vec<String> {
    let mut v: Vec<String> = QUICK.iter().map(|s| s.to_string()).collect();
    v.extend(c.saved_prompts().into_iter().map(|(n, _)| n));
    v
}

/// What is sent for a chat line: a saved prompt's text, a quick prompt's full wording (also as a
/// `/command` prefix), else the line itself.
pub fn expand_prompt(text: &str, c: &ai::Config, calendar: bool) -> String {
    let key = text.trim_start_matches('/').trim();
    let norm = |s: &str| s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    if let Some((_, t)) = c.saved_prompts().into_iter().find(|(n, _)| norm(n) == norm(key)) { return t; }
    let q = QUICK.iter().find(|n| norm(n) == norm(key) || (text.starts_with('/') && norm(n).starts_with(&norm(key)) && !key.is_empty()));
    match q.copied() {
        Some("Catch me up") => format!("Catch me up. Look at my unread inbox mail from the last 3 days{}. Then give me a short, prioritized briefing: what needs a reply or action first (with deadlines), what is FYI, and what can be ignored.",
            if calendar { " and my calendar for the next 3 days" } else { "" }),
        Some("Summarize this email") => "Summarize the email I have open in 3 to 5 bullet points.".into(),
        Some("Summarize this conversation") => "Read the whole conversation of the email I have open and summarize it: who said what, decisions made, and open questions.".into(),
        Some("To-dos and dates") => "List the action items, deadlines and dates in the email I have open.".into(),
        Some("Reply ideas") => "Suggest three short, distinct replies to the email I have open, numbered 1 to 3.".into(),
        Some("Triage my inbox") => "Look through my latest 50 inbox messages. Group them into: needs a reply, FYI, and newsletters or notifications. Then offer to archive the newsletters and notifications.".into(),
        _ => text.to_string(),
    }
}

/// One line of the chat as shown: `role` is user, assistant, tool or error.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatLine {
    pub role: String,
    pub text: String,
}

/// The chat as shown for a history: the user's lines, the assistant's answers and one line per
/// tool it used.
pub fn display_chat(h: &[agent::Msg]) -> Vec<ChatLine> {
    let line = |role: &str, text: String| ChatLine { role: role.into(), text };
    let mut v = vec![];
    for m in h {
        match m {
            agent::Msg::User(t) => v.push(line("user", t.clone())),
            agent::Msg::Assistant { text, calls } => {
                if !text.trim().is_empty() { v.push(line("assistant", text.trim().to_string())); }
                for c in calls { v.push(line("tool", format!("{} {}", agent::icon(&c.name), agent::label(&c.name, &c.args)))); }
            }
            agent::Msg::Results(_) => {}
        }
    }
    v
}

/// The chat file's name for an account (signing out removes it).
pub fn chat_file(user: &str) -> String {
    let safe: String = user.chars().map(|c| if c.is_alphanumeric() || c == '.' || c == '@' || c == '-' { c } else { '_' }).collect();
    if safe.is_empty() { "chat.json".to_string() } else { format!("chat-{safe}.json") }
}

/// The assistant's chat history is kept per account (chat-<account>.json).
fn chat_path() -> std::path::PathBuf {
    config_dir().join(chat_file(&CHAT_USER.lock().unwrap()))
}

/// The signed-in account's saved chat.
pub fn load_chat() -> Vec<agent::Msg> {
    std::fs::read_to_string(chat_path()).ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .map(|v| agent::from_json(&v)).unwrap_or_default()
}

/// "New chat": the saved chat goes.
pub fn clear_chat() { let _ = std::fs::remove_file(chat_path()); }

/// The history kept after a turn: at most the last 80 messages, never starting with an answer or
/// tool results whose question was cut off.
pub fn trim_history(mut h: Vec<agent::Msg>) -> Vec<agent::Msg> {
    let keep = h.len().saturating_sub(80);
    let mut h = h.split_off(keep);
    while matches!(h.first(), Some(agent::Msg::Results(_)) | Some(agent::Msg::Assistant { .. })) { h.remove(0); }
    h
}

/// What the assistant is told about the reader for a chat turn (UI thread): the open message
/// (`open_mail`, its list id; empty: none) only when it is the signed-in account's own, neither
/// a shared account's nor another login's unified row (the agent's tools act on this session's
/// account), by its server id; and the reader's subject.
pub fn chat_ctx(open_mail: &str, subject: &str) -> agent::Ctx {
    chat_ctx_for(open_mail, subject, &crate::unified::active_user())
}

fn chat_ctx_for(open_mail: &str, subject: &str, active: &str) -> agent::Ctx {
    agent::Ctx {
        open_message: Some(open_mail).filter(|s| !s.is_empty())
            .filter(|s| crate::mail::shared_account(s).is_none() && crate::mail::owner(s).is_none_or(|o| o == active))
            .map(|s| crate::unified::real_id(s).to_string()),
        open_subject: subject.to_string(),
    }
}

/// One chat turn (blocking): `prompt` (already [`expand_prompt`]ed) is added to `history`, the
/// agent runs with `host` (progress, confirmations, Stop), and the history is saved for the
/// account unless the session changed meanwhile (the answer belongs to an account that is gone).
/// Returns the answer to show, or the error.
pub fn chat_turn(conf: &ai::Config, c: &jmap::Client, history: &Mutex<Vec<agent::Msg>>, prompt: String, ctx: &agent::Ctx, host: &dyn agent::Host) -> Result<String, String> {
    let gen = session_gen();
    history.lock().unwrap().push(agent::Msg::User(prompt));
    let mut h = history.lock().unwrap().clone();
    let res = agent::run(conf, c, &mut h, ctx, host);
    if let Err(e) = &res {
        // keep history consistent: drop a dangling tool-call turn
        while matches!(h.last(), Some(agent::Msg::Assistant { calls, .. }) if !calls.is_empty()) { h.pop(); }
        h.push(agent::Msg::Assistant { text: format!("(error: {e})"), calls: vec![] });
    }
    let h = trim_history(h);
    if is_current(gen) {
        let _ = std::fs::write(chat_path(), agent::to_json(&h).to_string());
        *history.lock().unwrap() = h;
    }
    res.map(|t| if t.is_empty() { "Done.".into() } else { t })
}

// ---------------- settings ----------------

/// The account the settings pages describe.
pub fn account_info(st: &Shared) -> settings::Account {
    let c = st.lock().unwrap().clone();
    settings::Account {
        email: c.as_ref().map(|c| c.username.clone()).unwrap_or_default(),
        server: c.as_ref().map(|c| c.base.clone()).unwrap_or_default(),
        auth: c.as_ref().map(|c| if c.tokens().is_some() { "OAuth / single sign-on" } else { "Password" }.to_string()).unwrap_or_default(),
    }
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
    fn the_assistant_sees_only_the_own_accounts_open_message() {
        let row = |u: &str, sh: Option<&str>| crate::unified::row_id(u, sh, "m1");
        assert_eq!(chat_ctx_for("m1", "Hi", "me").open_message.as_deref(), Some("m1"));
        assert_eq!(chat_ctx_for(&row("me", None), "Hi", "me").open_message.as_deref(), Some("m1"));
        assert_eq!(chat_ctx_for(&row("other", None), "Hi", "me").open_message, None);
        assert_eq!(chat_ctx_for(&row("me", Some("acc2")), "Hi", "me").open_message, None);
        assert_eq!(chat_ctx_for("", "Hi", "me").open_message, None);
        assert_eq!(chat_ctx_for("m1", "Hi", "me").open_subject, "Hi");
    }

    #[test]
    fn an_ended_session_of_another_account_does_not_sign_out() {
        let st: Shared = Arc::new(Mutex::new(None));
        assert_eq!(session_ended(&st, &Default::default(), "a@x", "other-key".into(), "Password changed."), None);
        assert!(SIGN_OUT_ONLY.lock().unwrap().is_none(), "the marker does not outlive the attempt");
        assert!(!KEEP_SAVED_SIGN_IN.load(Ordering::SeqCst));
    }

    #[test]
    fn history_never_starts_mid_turn() {
        let mut h = vec![agent::Msg::User("q0".into())];
        for i in 0..85 { h.push(agent::Msg::Assistant { text: format!("a{i}"), calls: vec![] }); }
        h.push(agent::Msg::User("q1".into()));
        h.push(agent::Msg::Assistant { text: "a".into(), calls: vec![] });
        let t = trim_history(h);
        assert!(matches!(t.first(), Some(agent::Msg::User(q)) if q == "q1"), "the cut-off answers go");
        assert_eq!(t.len(), 2);
    }
}
