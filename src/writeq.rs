//! Mail writes to the server (move, delete, archive, spam, star, read, tag), in the order they
//! were made, one lane per account.
//!
//! - Each account (its server and account id, [`key`]) has its own worker thread, made on its
//!   first write and ended when the account signs out ([`Queues::forget`]). Writes of one
//!   account run one after another, in the order they came (quick toggles of the same message
//!   reach the server as they were made); writes of different accounts run side by side. Keying
//!   finer (by message) was not done: a move and a tag on overlapping selections would need the
//!   sets intersected, and per account is already ordered for every message.
//! - Fail fast: a write that fails because the server could not be reached (a connection error
//!   or the client's timeout, [`unreachable`]) fails every write already waiting in that lane at
//!   once with the same error, each through its own `done` (its own rollback and message, as a
//!   failed write always had), instead of each one waiting out the 30 s timeout. A write made
//!   after that tries the server again. Nothing is retried by itself.
//! - Quit ([`Queues::drain`]): no new write is taken, the lanes get a bounded time to finish
//!   (`ui::run` gives them 3 s after the window is gone), then what still waits is not sent.
//!   The app keeps no offline action store: the list is held in memory and the next start reads
//!   the server, so a write that was not sent shows as not done there (rolled back); the count
//!   it returns is told in a desktop notification, so nothing is lost silently.
//! - A panic in a write or its `done` is caught; the lane goes on. `done` runs on the lane's
//!   thread (it posts to the UI thread, `post::hop`); nothing here runs on the UI thread or
//!   blocks it, except `drain`, which runs after the window has closed.
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub type Res = Result<(), String>;

/// What a write that was not sent because the app quit says.
pub const NOT_SENT_QUIT: &str = "Barbican was quitting; the change was not sent.";
/// What a write that was not sent because its account signed out says.
pub const NOT_SENT_SIGNED_OUT: &str = "The account signed out; the change was not sent.";

/// One server write: `run` does it (blocking), `done` hears how it went (or why it was not run).
pub struct Write {
    run: Box<dyn FnOnce() -> Res + Send>,
    done: Box<dyn FnOnce(Res) + Send>,
}

impl Write {
    pub fn new(run: impl FnOnce() -> Res + Send + 'static, done: impl FnOnce(Res) + Send + 'static) -> Write {
        Write { run: Box::new(run), done: Box::new(done) }
    }
}

/// Whether `e` says the server was not reached (and the next write would likely wait or fail
/// the same way): the client's timeout, or a transport error from reqwest (refused, reset, DNS,
/// TLS). A server's answer (4xx, 5xx, a method error) is not one.
pub fn unreachable(e: &str) -> bool {
    e == "The request timed out." || e.starts_with("error sending request") || e.contains("operation timed out")
}

/// Pending writes over every lane, for the quit drain.
#[derive(Default)]
struct Count { n: Mutex<usize>, cv: Condvar }

impl Count {
    fn add(&self) { *self.n.lock().unwrap_or_else(|e| e.into_inner()) += 1; }
    fn sub(&self) {
        let mut n = self.n.lock().unwrap_or_else(|e| e.into_inner());
        *n = n.saturating_sub(1);
        self.cv.notify_all();
    }
}

struct Lane {
    tx: mpsc::Sender<Write>,
    /// The account signed out: what waits is not sent.
    cancel: Arc<AtomicBool>,
}

/// The lanes. One per process ([`global`]); tests make their own.
#[derive(Default)]
pub struct Queues {
    lanes: Mutex<HashMap<String, Lane>>,
    count: Arc<Count>,
    /// Quitting: no new write is taken.
    closed: AtomicBool,
    /// The drain is over: what still waits is not sent.
    stop: Arc<AtomicBool>,
}

/// The lane key of a client: its server and account.
pub fn key(c: &crate::jmap::Client) -> String { format!("{}|{}", c.base, c.account) }

pub fn global() -> &'static Queues {
    static Q: OnceLock<Queues> = OnceLock::new();
    Q.get_or_init(Queues::default)
}

fn finish(done: Box<dyn FnOnce(Res) + Send>, res: Res, count: &Count) {
    let _ = catch_unwind(AssertUnwindSafe(move || done(res)));
    count.sub();
}

fn work(rx: mpsc::Receiver<Write>, cancel: Arc<AtomicBool>, stop: Arc<AtomicBool>, count: Arc<Count>) {
    while let Ok(w) = rx.recv() {
        if stop.load(Ordering::SeqCst) { finish(w.done, Err(NOT_SENT_QUIT.into()), &count); continue; }
        if cancel.load(Ordering::SeqCst) { finish(w.done, Err(NOT_SENT_SIGNED_OUT.into()), &count); continue; }
        let res = catch_unwind(AssertUnwindSafe(w.run)).unwrap_or_else(|_| Err("The change failed (an internal error).".into()));
        let down = match &res { Err(e) if unreachable(e) => Some(e.clone()), _ => None };
        finish(w.done, res, &count);
        if let Some(e) = down {
            // the server is not there: what already waits fails now, each on its own
            while let Ok(w) = rx.try_recv() { finish(w.done, Err(e.clone()), &count); }
        }
    }
}

impl Queues {
    /// Queues `w` in `key`'s lane (made now if there is none). After quit it is not run: its
    /// `done` hears so at once (on this thread).
    pub fn push(&self, key: &str, w: Write) {
        if self.closed.load(Ordering::SeqCst) { return (w.done)(Err(NOT_SENT_QUIT.into())); }
        let refused = {
            let mut lanes = self.lanes.lock().unwrap_or_else(|e| e.into_inner());
            if !lanes.contains_key(key) {
                let (tx, rx) = mpsc::channel::<Write>();
                let cancel = Arc::new(AtomicBool::new(false));
                let (c, s, n) = (cancel.clone(), self.stop.clone(), self.count.clone());
                let made = std::thread::Builder::new().name("mail-writes".into()).spawn(move || work(rx, c, s, n));
                if made.is_err() { drop(lanes); return (w.done)(Err("Could not start the server writes.".into())); }
                lanes.insert(key.to_string(), Lane { tx, cancel });
            }
            self.count.add();
            lanes[key].tx.send(w).err()
        };
        if let Some(mpsc::SendError(w)) = refused {
            // the lane's thread is gone (it cannot panic out; for safety): a new one next time
            self.lanes.lock().unwrap_or_else(|e| e.into_inner()).remove(key);
            finish(w.done, Err("The change could not be queued.".into()), &self.count);
        }
    }

    /// The account signed out: its lane ends; what waits there is not sent (a write already
    /// running finishes).
    pub fn forget(&self, key: &str) {
        if let Some(l) = self.lanes.lock().unwrap_or_else(|e| e.into_inner()).remove(key) {
            l.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// Writes queued or running, over every lane.
    pub fn pending(&self) -> usize { *self.count.n.lock().unwrap_or_else(|e| e.into_inner()) }

    /// Quit: no new write is taken; waits up to `limit` for the lanes to finish, then what still
    /// waits is not sent. Returns how many writes did not finish (waiting, or still running when
    /// the time ran out: those may or may not have reached the server).
    pub fn drain(&self, limit: Duration) -> usize {
        self.closed.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + limit;
        let mut n = self.count.n.lock().unwrap_or_else(|e| e.into_inner());
        while *n > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() { break; }
            n = self.count.cv.wait_timeout(n, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        let left = *n;
        drop(n);
        self.stop.store(true, Ordering::SeqCst);
        left
    }
}

/// After the quit drain: `n` changes did not reach the server. The window is gone, so a desktop
/// notification says so (always, as the new-mail settings are about new mail, not this).
pub fn tell_not_sent(n: usize) {
    let body = if n == 1 { "1 mail change had not reached the server when Barbican quit; it may not have been made.".to_string() }
        else { format!("{n} mail changes had not reached the server when Barbican quit; they may not have been made.") };
    crate::notify::show(crate::notify::Note { id: "action:not-sent".into(), group: "mail:failed".into(), title: "Barbican".into(), body,
        context: String::new(), actions: vec![], sound: false, tone: Default::default() });
}

/// A mail action already applied locally, sent to the server through `key(c)`'s lane: the
/// reader, the list, the menus and the notification buttons all come here. `fill_dates`: the
/// archive-by-date plan may hold messages the list had not loaded; their dates are read first.
pub fn mail(q: &Queues, c: &Arc<crate::jmap::Client>, plan: crate::mail::ApplyPlan, fill_dates: bool,
            done: impl FnOnce(crate::mail::ApplyPlan, Res) + Send + 'static) {
    let c2 = c.clone();
    let plan = Arc::new(Mutex::new(Some(plan)));
    let (p_run, p_done) = (plan.clone(), plan);
    q.push(&key(c), Write::new(move || {
        let mut g = p_run.lock().unwrap_or_else(|e| e.into_inner());
        let Some(plan) = g.as_mut() else { return Ok(()) };
        if fill_dates {
            for (id, at) in plan.received.iter_mut().filter(|(_, at)| at.is_empty()) {
                if let Ok(r) = c2.call(serde_json::json!([["Email/get", {"accountId": c2.account, "ids": [id], "properties": ["receivedAt"]}, "r"]])) {
                    if let Some(s) = r[0][1]["list"][0]["receivedAt"].as_str() { *at = s.into(); }
                }
            }
        }
        crate::mail::apply_remote(&c2, plan)
    }, move |res| {
        let plan = p_done.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(plan) = plan { done(plan, res); }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::sync::mpsc::channel;

    type Log = Arc<Mutex<Vec<String>>>;

    fn wait(rx: &mpsc::Receiver<(String, Res)>, n: usize) -> Vec<(String, Res)> {
        (0..n).map(|_| rx.recv_timeout(Duration::from_secs(10)).expect("a write finished")).collect()
    }

    fn noted(tx: &mpsc::Sender<(String, Res)>, name: &str) -> impl FnOnce(Res) + Send + 'static {
        let (tx, name) = (tx.clone(), name.to_string());
        move |r| { let _ = tx.send((name, r)); }
    }

    #[test]
    fn one_account_runs_in_order() {
        let q = Queues::default();
        let log: Log = Default::default();
        let (tx, rx) = channel();
        for i in 0..20 {
            let l = log.clone();
            // earlier writes are slower: without the order a later one would overtake them
            q.push("a", Write::new(move || { std::thread::sleep(Duration::from_millis((20 - i) as u64)); l.lock().unwrap().push(format!("w{i}")); Ok(()) }, noted(&tx, &format!("w{i}"))));
        }
        let done: Vec<String> = wait(&rx, 20).into_iter().map(|d| d.0).collect();
        let want: Vec<String> = (0..20).map(|i| format!("w{i}")).collect();
        assert_eq!(*log.lock().unwrap(), want);
        assert_eq!(done, want);
    }

    #[test]
    fn accounts_run_side_by_side() {
        let q = Queues::default();
        let (tx, rx) = channel();
        let (gate_tx, gate_rx) = channel::<()>();
        // account a's write waits until account b's has run: it can only finish if b is not
        // stuck behind it
        q.push("a", Write::new(move || gate_rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "b never ran".to_string()), noted(&tx, "a")));
        q.push("b", Write::new(move || { gate_tx.send(()).unwrap(); Ok(()) }, noted(&tx, "b")));
        let done = wait(&rx, 2);
        assert_eq!(done[0], ("b".to_string(), Ok(())));
        assert_eq!(done[1], ("a".to_string(), Ok(())));
    }

    #[test]
    fn unreachable_fails_what_waits_at_once() {
        let q = Queues::default();
        let (tx, rx) = channel();
        let ran: Log = Default::default();
        let (go_tx, go_rx) = channel::<()>();
        let r1 = ran.clone();
        // the first write holds until the rest are queued, then finds the server gone
        q.push("a", Write::new(move || { go_rx.recv().unwrap(); r1.lock().unwrap().push("w0".into()); Err("error sending request for url (http://127.0.0.1:9/jmap/)".into()) }, noted(&tx, "w0")));
        for i in 1..5 {
            let r = ran.clone();
            q.push("a", Write::new(move || { r.lock().unwrap().push(format!("w{i}")); std::thread::sleep(Duration::from_secs(30)); Ok(()) }, noted(&tx, &format!("w{i}"))));
        }
        // another account is not affected
        q.push("b", Write::new(|| Ok(()), noted(&tx, "b")));
        let t = Instant::now();
        go_tx.send(()).unwrap();
        let mut done = wait(&rx, 6);
        assert!(t.elapsed() < Duration::from_secs(5), "the waiting writes failed at once");
        done.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(done[0], ("b".to_string(), Ok(())));
        for (i, (name, r)) in done[1..].iter().enumerate() {
            assert_eq!(name, &format!("w{i}"));
            assert_eq!(r.as_ref().unwrap_err(), "error sending request for url (http://127.0.0.1:9/jmap/)", "each hears the error");
        }
        assert_eq!(*ran.lock().unwrap(), vec!["w0".to_string()], "the waiting ones were not run");
        // a write made after that tries the server again
        q.push("a", Write::new(|| Ok(()), noted(&tx, "later")));
        assert_eq!(wait(&rx, 1)[0], ("later".to_string(), Ok(())));
        // the count goes down just after `done` (the drain waits for it)
        let t = Instant::now();
        while q.pending() > 0 && t.elapsed() < Duration::from_secs(5) { std::thread::sleep(Duration::from_millis(5)); }
        assert_eq!(q.pending(), 0);
    }

    #[test]
    fn a_server_refusal_does_not_fail_the_rest() {
        let q = Queues::default();
        let (tx, rx) = channel();
        q.push("a", Write::new(|| Err("m1: forbidden".into()), noted(&tx, "w0")));
        q.push("a", Write::new(|| Ok(()), noted(&tx, "w1")));
        let done = wait(&rx, 2);
        assert!(done[0].1.is_err() && done[1].1.is_ok());
        assert!(unreachable("The request timed out.") && !unreachable("Server returned 503") && !unreachable("m1: forbidden"));
    }

    #[test]
    fn a_panic_is_caught_and_the_lane_goes_on() {
        let q = Queues::default();
        let (tx, rx) = channel();
        q.push("a", Write::new(|| panic!("boom"), noted(&tx, "w0")));
        q.push("a", Write::new(|| Ok(()), |_| panic!("done boom")));
        q.push("a", Write::new(|| Ok(()), noted(&tx, "w2")));
        let done = wait(&rx, 2);
        assert!(done[0].1.is_err());
        assert_eq!(done[1], ("w2".to_string(), Ok(())));
    }

    #[test]
    fn quit_drains_then_stops() {
        // everything finishes in time: nothing is left
        let q = Queues::default();
        let (tx, rx) = channel();
        for i in 0..3 { q.push("a", Write::new(|| { std::thread::sleep(Duration::from_millis(50)); Ok(()) }, noted(&tx, &format!("w{i}")))); }
        assert_eq!(q.drain(Duration::from_secs(3)), 0);
        assert!(wait(&rx, 3).iter().all(|d| d.1.is_ok()));

        // a slow lane: the drain gives up at its limit, and what waited is not sent
        let q = Queues::default();
        let (tx, rx) = channel();
        let ran: Log = Default::default();
        let r = ran.clone();
        let (started_tx, started_rx) = channel::<()>();
        q.push("a", Write::new(move || { started_tx.send(()).unwrap(); std::thread::sleep(Duration::from_millis(600)); r.lock().unwrap().push("w0".into()); Ok(()) }, noted(&tx, "w0")));
        let r = ran.clone();
        q.push("a", Write::new(move || { r.lock().unwrap().push("w1".into()); Ok(()) }, noted(&tx, "w1")));
        q.push("b", Write::new(|| Ok(()), noted(&tx, "b")));
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), ("b".to_string(), Ok(())));
        let t = Instant::now();
        let left = q.drain(Duration::from_millis(200));
        assert!(t.elapsed() < Duration::from_secs(1), "bounded");
        assert_eq!(left, 2, "the running write and the one behind it");
        let done = wait(&rx, 2);
        assert_eq!(done[0], ("w0".to_string(), Ok(())));
        assert_eq!(done[1], ("w1".to_string(), Err(NOT_SENT_QUIT.into())));
        assert_eq!(*ran.lock().unwrap(), vec!["w0".to_string()]);
        // after quit nothing new is taken
        q.push("a", Write::new(|| panic!("must not run"), noted(&tx, "late")));
        assert_eq!(wait(&rx, 1)[0], ("late".to_string(), Err(NOT_SENT_QUIT.into())));
    }

    #[test]
    fn sign_out_drops_what_waits() {
        let q = Queues::default();
        let (tx, rx) = channel();
        let (go_tx, go_rx) = channel::<()>();
        let (started_tx, started_rx) = channel::<()>();
        q.push("a", Write::new(move || { started_tx.send(()).unwrap(); go_rx.recv().unwrap(); Ok(()) }, noted(&tx, "w0")));
        q.push("a", Write::new(|| panic!("must not run"), noted(&tx, "w1")));
        // the first write is running when the account signs out
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        q.forget("a");
        go_tx.send(()).unwrap();
        let done = wait(&rx, 2);
        assert_eq!(done[0], ("w0".to_string(), Ok(())));
        assert_eq!(done[1], ("w1".to_string(), Err(NOT_SENT_SIGNED_OUT.into())));
        // a new sign-in of the account gets a new lane
        q.push("a", Write::new(|| Ok(()), noted(&tx, "again")));
        assert_eq!(wait(&rx, 1)[0], ("again".to_string(), Ok(())));
    }

    /// A fake server that logs each Email/set's keyword patch; `slow` ids take a while.
    fn server(log: Log, slow: &'static str) -> Arc<crate::jmap::Client> {
        Arc::new(crate::jmap::Client::fake("https://mail.example.test", "A", &[], move |calls: &Value| {
            let upd = &calls[0][1]["update"];
            let ids: Vec<String> = upd.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
            if ids.iter().any(|i| i == slow) { std::thread::sleep(Duration::from_millis(300)); }
            let patch = upd.as_object().and_then(|o| o.values().next()).cloned().unwrap_or(json!({}));
            log.lock().unwrap().push(format!("{} {}", ids.join(","), patch));
            Ok(vec![json!(["Email/set", {"updated": ids.iter().map(|i| (i.clone(), Value::Null)).collect::<serde_json::Map<_, _>>()}, "u"])])
        }))
    }

    fn plan(action: &str, ids: &[&str]) -> crate::mail::ApplyPlan {
        crate::mail::ApplyPlan { action: action.into(), ids: ids.iter().map(|s| s.to_string()).collect(), shared: None, permanent: false,
            received: vec![], archive_mode: String::new(), removed: false, close_reader: false, open_next: None }
    }

    #[test]
    fn notification_actions_share_the_accounts_lane() {
        // the reader tags m1 (slow on the server), then the notification's Mark as read on m1:
        // the notification's write waits for the reader's, as both go through `mail`
        let q = Queues::default();
        let log: Log = Default::default();
        let c = server(log.clone(), "m1");
        let (tx, rx) = channel();
        let t1 = tx.clone();
        mail(&q, &c, plan("tag:red", &["m1"]), false, move |p, r| { let _ = t1.send((p.action, r)); });
        mail(&q, &c, plan("read", &["m1"]), true, move |p, r| { let _ = tx.send((p.action, r)); });
        let done = wait(&rx, 2);
        assert_eq!(done.iter().map(|d| d.0.as_str()).collect::<Vec<_>>(), vec!["tag:red", "read"]);
        assert!(done.iter().all(|d| d.1.is_ok()));
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert!(log[0].contains("$label:red") && log[1].contains("$seen"), "{log:?}");
    }
}
