//! Sender pictures (Bulwark components/ui/avatar.tsx, app/api/favicon, app/api/bimi):
//! a contact photo, BIMI logo, Gravatar photo, or company favicon, falling back to initials.
//! Web sources are off by default: "Sender pictures from the web" (`senderFavicons`:
//! favicons and BIMI logos; Bulwark has it on, mdmail asks first) and "Gravatar photos"
//! (`gravatarAvatars`; a plugin in Bulwark, built in here). In Junk no pictures are shown unless
//! `showAvatarsInJunk` (a logo lends a phishing mail credibility).
//!
//! The profile's `avatars/` cache keeps photos and favicons for two weeks, BIMI for up to
//! one day and definitive misses for one day. Transient failures are retried after a short delay.
use sha2::{Digest, Sha256};
use crate::ui_types::Raster;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const POSITIVE_TTL: Duration = Duration::from_secs(14 * 24 * 3600);
const NEGATIVE_TTL: Duration = Duration::from_secs(24 * 3600);
const RETRY_TTL: Duration = Duration::from_secs(10 * 60);
const BIMI_TTL: Duration = Duration::from_secs(24 * 3600);
/// Icons are a few KB; a larger answer is not one (Bulwark MAX_ICON_BYTES).
const MAX_BYTES: usize = 256 * 1024;
const EDGE: u32 = 64;
const WORKERS: usize = 4;
const MAX_PENDING: usize = 64;
const MAX_SLOTS: usize = 512;

/// Which pictures may be fetched (read once per list build).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Prefs { pub favicons: bool, pub gravatar: bool, pub in_junk: bool }

impl Prefs {
    /// `safe`: the last start crashed, so nothing is fetched from the web this run.
    fn from_settings(p: &serde_json::Map<String, Value>, safe: bool) -> Prefs {
        let flag = |key| crate::settings::get_bool(p, key, false);
        Prefs { favicons: !safe && flag("senderFavicons"), gravatar: !safe && flag("gravatarAvatars"), in_junk: flag("showAvatarsInJunk") }
    }
    pub fn any(&self) -> bool { self.favicons || self.gravatar }
}

/// Settings shared by the list and reader. A one-time "Show images" grant applies to the
/// message body only.
#[derive(Clone, PartialEq, Eq)]
pub struct Access {
    prefs: Prefs,
    policy: crate::trust::ContentPolicy,
    trusted: Vec<String>,
}

impl Access {
    pub fn read() -> Self {
        let prefs = crate::settings::snapshot();
        Self {
            prefs: Prefs::from_settings(&prefs, crate::crashguard::safe_mode()),
            policy: crate::trust::policy(&prefs, false),
            trusted: crate::trustbook::view_list(&prefs),
        }
    }

    pub fn update(&self) {
        let changed = LAST_ACCESS.with(|p| p.replace(Some(self.clone())).as_ref().is_some_and(|p| p != self));
        if changed { forget_memory(); }
    }

    fn web(&self, email: &str) -> bool {
        self.prefs.any() && crate::trust::loads_on_open(self.policy, crate::trust::is_trusted(&self.trusted, email))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sender {
    pub email: String,
    pub brand: Option<String>,
    pub junk: bool,
}

#[derive(Clone)]
pub struct Pic {
    pub image: Raster,
    pub logo: bool,
    pub brand_tip: Option<String>,
}

enum Slot { Pending, Answer(Option<Pic>, Instant) }

#[derive(Clone)]
pub struct ContactPhoto {
    key: String,
    media: Arc<Value>,
}

impl ContactPhoto {
    pub fn new(scope: &str, media: &Value) -> Self {
        let mut hash = Sha256::new();
        hash.update(scope);
        hash.update([0]);
        // A blob id is immutable on its account; an inline photo's own data versions it.
        hash.update(media["uri"].as_str().filter(|uri| crate::vcard::parse_data_uri(uri).is_some())
            .or(media["blobId"].as_str()).unwrap_or(""));
        Self { key: format!("contact:{:x}", hash.finalize()), media: Arc::new(media.clone()) }
    }
}

enum Source {
    Contact(ContactPhoto, Option<Arc<crate::jmap::Client>>),
    Web { demo: bool, access: Access },
}

struct Job { key: String, generation: u64, source: Source }
struct Answer { pic: Option<Pic>, ttl: Duration }

thread_local! {
    static SLOTS: RefCell<HashMap<String, Slot>> = RefCell::new(HashMap::new());
    static LAST_ACCESS: RefCell<Option<Access>> = const { RefCell::new(None) };
}
/// The fetch queue (key, generation) and how many workers run, under one lock so a worker
/// that finds the queue empty and stops can never miss a key pushed in the same moment.
static WORK: Mutex<(VecDeque<Job>, usize)> = Mutex::new((VecDeque::new(), 0));
/// Answers the workers fetched, waiting for the UI thread to take them ([`take_arrived`]).
static ARRIVED: Mutex<Vec<(String, u64, Answer)>> = Mutex::new(Vec::new());
/// Bumped by "Refresh sender icons": answers of an older generation are dropped.
static GEN: AtomicU64 = AtomicU64::new(0);
static DISK: Mutex<()> = Mutex::new(());

/// The queue lock; a poisoned lock is still a usable queue.
fn work() -> std::sync::MutexGuard<'static, (VecDeque<Job>, usize)> {
    WORK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Known multi-part TLDs (Bulwark avatar.tsx MULTI_PART_TLDS).
const MULTI_PART_TLDS: &[&str] = &[
    "co.uk", "org.uk", "me.uk", "ac.uk", "gov.uk", "net.uk", "co.jp", "or.jp", "ne.jp", "ac.jp", "go.jp",
    "co.kr", "or.kr", "go.kr", "ac.kr", "co.in", "net.in", "org.in", "ac.in", "gov.in",
    "co.nz", "org.nz", "net.nz", "govt.nz", "ac.nz", "co.za", "org.za", "net.za", "gov.za", "ac.za",
    "com.au", "net.au", "org.au", "edu.au", "gov.au", "com.br", "net.br", "org.br", "edu.br", "gov.br",
    "com.cn", "net.cn", "org.cn", "gov.cn", "edu.cn", "com.mx", "net.mx", "org.mx", "gob.mx", "edu.mx",
    "com.ar", "net.ar", "org.ar", "gob.ar", "edu.ar", "com.tw", "net.tw", "org.tw", "edu.tw", "gov.tw",
    "com.hk", "net.hk", "org.hk", "edu.hk", "gov.hk", "com.sg", "net.sg", "org.sg", "edu.sg", "gov.sg",
    "com.my", "net.my", "org.my", "edu.my", "gov.my", "com.ph", "net.ph", "org.ph", "edu.ph", "gov.ph",
    "com.pk", "net.pk", "org.pk", "edu.pk", "gov.pk", "com.ng", "net.ng", "org.ng", "edu.ng", "gov.ng",
    "co.il", "org.il", "net.il", "ac.il", "gov.il", "co.th", "or.th", "ac.th", "go.th", "in.th",
    "co.id", "or.id", "ac.id", "go.id", "web.id", "com.tr", "net.tr", "org.tr", "edu.tr", "gov.tr",
    "com.ua", "net.ua", "org.ua", "edu.ua", "gov.ua", "com.eg", "net.eg", "org.eg", "edu.eg", "gov.eg",
    "com.sa", "net.sa", "org.sa", "edu.sa", "gov.sa", "co.ke", "or.ke", "ac.ke", "go.ke", "ne.ke",
];

/// Mail providers whose favicon is the provider's logo, not the sender's (Bulwark PERSONAL_DOMAINS).
const PERSONAL_DOMAINS: &[&str] = &[
    "gmail.com", "googlemail.com", "outlook.com", "hotmail.com", "live.com", "msn.com", "yahoo.com", "yahoo.fr",
    "yahoo.co.uk", "yahoo.co.jp", "aol.com", "icloud.com", "me.com", "mac.com", "mail.com", "proton.me",
    "protonmail.com", "pm.me", "tutanota.com", "tuta.com", "zoho.com", "yandex.com", "yandex.ru", "gmx.com",
    "gmx.net", "fastmail.com", "hey.com", "posteo.de", "mailbox.org", "example.com", "example.org",
];

/// "newsletter.example.co.uk" -> "example.co.uk" (Bulwark getRootDomain).
pub fn root_domain(domain: &str) -> String {
    let d = domain.trim().trim_end_matches('.').to_lowercase();
    let parts: Vec<&str> = d.split('.').collect();
    if parts.len() <= 2 { return d; }
    let last_two = parts[parts.len() - 2..].join(".");
    if MULTI_PART_TLDS.contains(&last_two.as_str()) { parts[parts.len() - 3..].join(".") } else { last_two }
}

/// A domain an icon may be asked for (Bulwark's favicon route isValidDomain: no SSRF to local names).
pub fn valid_domain(d: &str) -> bool {
    let d = d.to_lowercase();
    let label_ok = |l: &str| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    d.len() <= 253 && d.contains('.') && d.split('.').all(label_ok)
        && d != "localhost" && !d.ends_with(".local") && !d.ends_with(".internal") && !d.ends_with(".arpa")
}

/// Gravatar's address hash (SHA-256 of the trimmed, lowercased address).
pub fn gravatar_hash(email: &str) -> String {
    Sha256::digest(email.trim().to_lowercase().as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

thread_local! {
    /// [`gravatar_hash`] by normalised address, so a list rebuild re-hashes each sender only once.
    static HASHES: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

/// The most addresses the memo keeps: one list rebuild hashes each of its senders once, so this is
/// far more than one list needs. Past it the memo starts over rather than growing for the session.
const HASH_CACHE_MAX: usize = 1024;

/// [`gravatar_hash`], memoised by the normalised address for the session (bounded, see
/// [`HASH_CACHE_MAX`]).
pub fn gravatar_hash_cached(email: &str) -> String {
    let norm = email.trim().to_lowercase();
    HASHES.with(|h| {
        let mut h = h.borrow_mut();
        // the borrow of `get` must end before the map is cleared (as in `look`)
        let known = h.get(&norm).cloned();
        match known {
            Some(v) => v,
            None => {
                if h.len() >= HASH_CACHE_MAX { h.clear(); }
                let v = gravatar_hash(&norm);
                h.insert(norm, v.clone());
                v
            }
        }
    })
}

/// Forget the memoised hashes: they are the previous account's senders.
fn forget_hashes() { HASHES.with(|h| h.borrow_mut().clear()); }

/// Tests: how many addresses the memo holds.
#[cfg(test)]
pub(crate) fn hash_cache_len() -> usize { HASHES.with(|h| h.borrow().len()) }

/// The cache keys to try for a sender, best first (Bulwark: BIMI logo > Gravatar >
/// company favicon). `brand` is the From domain of a message that passed DMARC.
pub fn candidates(email: &str, brand: Option<&str>, p: &Prefs) -> Vec<String> {
    let Some(domain) = crate::bimi::normalize_domain(&crate::trust::domain_of(email)) else { return vec![] };
    if !crate::trust::is_address(email) { return vec![]; }
    let mut v = vec![];
    if p.favicons && brand.is_some_and(|b| b.eq_ignore_ascii_case(&domain)) { v.push(format!("bimi:{domain}")); }
    if p.gravatar { v.push(format!("grav:{}", gravatar_hash_cached(email))); }
    let root = root_domain(&domain);
    if p.favicons && !PERSONAL_DOMAINS.contains(&root.as_str()) { v.push(format!("fav:{root}")); }
    v
}

/// The picture for a sender if one is ready; starts fetching what is not known yet. None while
/// the best candidate is still on its way (the initials show meanwhile), or when there is none.
/// Never panics: a failure here shows the initials instead of taking the app down.
pub fn get(sender: &Sender, access: &Access, contacts_loading: bool) -> Option<Pic> {
    let contact = || crate::contacts::sender_photo(&sender.email)
        .map(|photo| (photo, crate::contacts::client()));
    guarded(|| get_with(sender, access, contacts_loading, contact, enqueue)).flatten()
}

/// Runs `f`, turning a panic into None (the avatar code must never end the app).
fn guarded<T>(f: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok()
}

/// What the in-memory cache knows about a key.
enum Look { Ready(Pic), Pending, Missing }

/// The cache entry for a key; an unknown key is marked pending and handed to `start`.
fn look(key: &str, start: impl FnOnce() -> bool) -> Look {
    // The borrow must end before the key is inserted: a `match` on `s.borrow().get(..)` keeps
    // the Ref alive through its arms, and borrow_mut() there panicked on the first unknown key.
    let known = SLOTS.with(|s| s.borrow().get(key).and_then(|slot| match slot {
        Slot::Answer(Some(pic), end) if *end > Instant::now() => Some(Look::Ready(pic.clone())),
        Slot::Answer(None, end) if *end > Instant::now() => Some(Look::Missing),
        Slot::Pending => Some(Look::Pending),
        _ => None,
    }));
    match known {
        Some(l) => l,
        None if start() => {
            SLOTS.with(|s| s.borrow_mut().insert(key.to_owned(), Slot::Pending));
            Look::Pending
        }
        None => Look::Pending, // the queue is full; retry when the next answer arrives
    }
}

fn get_with(
    sender: &Sender, access: &Access, contacts_loading: bool,
    contact: impl FnOnce() -> Option<(ContactPhoto, Option<Arc<crate::jmap::Client>>)>,
    start: impl Fn(String, Source) -> bool,
) -> Option<Pic> {
    if sender.email.is_empty() || sender.email.len() > 320 || (sender.junk && !access.prefs.in_junk) { return None; }
    if let Some((photo, client)) = contact() {
        let key = photo.key.clone();
        match look(&key, || start(key.clone(), Source::Contact(photo, client))) {
            Look::Ready(pic) => return Some(pic),
            Look::Pending => return None,
            Look::Missing => {}
        }
    }
    if contacts_loading || !access.web(&sender.email) { return None; }
    for key in candidates(&sender.email, sender.brand.as_deref(), &access.prefs) {
        match look(&key, || start(key.clone(), Source::Web { demo: crate::ui::demo::enabled(), access: access.clone() })) {
            Look::Ready(pic) => return Some(pic),
            Look::Pending => return None,
            Look::Missing => {}
        }
    }
    None
}

/// Sign-out: answers still being fetched must not write the cache again.
pub fn cancel_pending() { forget_memory(); }

/// "Refresh sender icons": forget every answer (memory and disk) so they are fetched again.
pub fn refresh(config: &Path) -> crate::cachedata::Report {
    forget_memory();
    crate::cachedata::clear_in(config)
}

/// Forget this session's pictures (the disk folder is left alone: "Refresh cached data" clears
/// that, src/cachedata.rs). Answers still being fetched are dropped when they arrive.
pub fn forget_memory() {
    {
        let _disk = DISK.lock().unwrap_or_else(|e| e.into_inner());
        GEN.fetch_add(1, Ordering::SeqCst);
        work().0.clear();
    }
    SLOTS.with(|s| s.borrow_mut().clear());
    forget_hashes();
}

fn enqueue(key: String, source: Source) -> bool {
    let mut work = work();
    if work.0.len() >= MAX_PENDING { return false; }
    if work.1 < WORKERS && std::thread::Builder::new().name("sender-picture".into()).spawn(worker).is_ok() {
        work.1 += 1;
    }
    if work.1 == 0 { return false; }
    work.0.push_back(Job { key, generation: GEN.load(Ordering::SeqCst), source });
    true
}

fn worker() {
    while let Some(job) = next_job() {
        let answer = guarded(|| fetch(&job)).unwrap_or(Answer { pic: None, ttl: RETRY_TTL });
        let wake = {
            let mut arrived = ARRIVED.lock().unwrap_or_else(|e| e.into_inner());
            let wake = arrived.is_empty();
            arrived.push((job.key, job.generation, answer));
            wake
        };
        if wake { crate::ui::post::post(crate::ui::Msg::SenderPictures); }
    }
}

/// The next key for a worker; when there is none the worker is counted out under the same lock.
fn next_job() -> Option<Job> {
    let mut work = work();
    let job = work.0.pop_front();
    if job.is_none() { work.1 = work.1.saturating_sub(1); }
    job
}

/// Take the answers the workers have fetched into the cache (UI thread). True when any arrived:
/// a picture arrived, or a missing logo or photo lets the next candidate in, so the rows and the
/// reader look again.
pub fn take_arrived() -> bool {
    let got = std::mem::take(&mut *ARRIVED.lock().unwrap_or_else(|e| e.into_inner()));
    let mut any = false;
    for (key, gen, answer) in got {
        if gen != GEN.load(Ordering::SeqCst) { continue; }
        any = true;
        SLOTS.with(|s| {
            let mut slots = s.borrow_mut();
            if slots.len() > MAX_SLOTS {
                let oldest = slots.iter().filter_map(|(k, v)| match v {
                    Slot::Answer(_, end) => Some((k, end)),
                    Slot::Pending => None,
                }).min_by_key(|(_, end)| *end).map(|(k, _)| k.clone());
                if let Some(oldest) = oldest { slots.remove(&oldest); }
            }
            slots.insert(key, Slot::Answer(answer.pic, Instant::now() + answer.ttl));
        });
    }
    any
}

/// A bounded subset of SVG Tiny. No nested documents, filters, external resources or
/// expansion via <use>; untrusted SVG is never handed to the WebView or decoded on the UI thread.
pub fn svg_raster(bytes: &[u8]) -> Option<Raster> {
    use resvg::{tiny_skia, usvg};
    if bytes.len() > 64 * 1024 { return None; }
    let text = std::str::from_utf8(bytes).ok()?;
    let doc = usvg::roxmltree::Document::parse_with_options(text, usvg::roxmltree::ParsingOptions {
        nodes_limit: 2048, ..Default::default()
    }).ok()?;
    for node in doc.descendants().filter(|n| n.is_element()) {
        let tag = node.tag_name().name();
        if node.ancestors().take(33).count() > 32
            || !matches!(tag, "svg" | "g" | "title" | "desc" | "defs" | "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "linearGradient" | "radialGradient" | "stop")
            || node.attributes().any(|a| a.name() == "href")
        {
            return None;
        }
    }
    let tree = usvg::Tree::from_xmltree(&doc, &usvg::Options::default()).ok()?;
    let s = tree.size();
    let scale = EDGE as f32 / s.width().max(s.height());
    if !scale.is_finite() { return None; }
    let (w, h) = (((s.width() * scale).ceil() as u32).clamp(1, EDGE), ((s.height() * scale).ceil() as u32).clamp(1, EDGE));
    let mut pixmap = tiny_skia::Pixmap::new(w, h)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let rgba: Vec<u8> = pixmap.pixels().iter().flat_map(|p| { let c = p.demultiply(); [c.red(), c.green(), c.blue(), c.alpha()] }).collect();
    image::RgbaImage::from_raw(w, h, rgba).map(Arc::new)
}

// ---------------- fetching and the disk cache ----------------

fn cache_path(key: &str) -> PathBuf {
    // The prefix also versions the format and ignores older, unvalidated logos.
    let name = format!("{:x}", Sha256::digest(format!("sender-v1:{key}").as_bytes()));
    crate::config_dir().join("avatars").join(name)
}

/// The cache holds a bounded JSON metadata line followed by the original image, or zero
/// bytes for a definitive miss. A verified mark also expires with its certificate.
#[derive(Default)]
struct Meta { brand_tip: Option<String>, expires: Option<i64> }

fn ttl(key: &str, meta: &Meta, age: Duration, now: SystemTime) -> Duration {
    let max = if key.starts_with("bimi:") { BIMI_TTL } else { POSITIVE_TTL };
    let left = max.saturating_sub(age);
    if let Some(not_after) = meta.expires {
        let Some(end) = SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(not_after.max(0) as u64)) else {
            return Duration::ZERO;
        };
        return left.min(end.duration_since(now).unwrap_or_default());
    }
    left
}

fn cached(path: &Path, key: &str, max: usize, now: SystemTime) -> Option<Answer> {
    let file = std::fs::File::open(path).ok()?;
    let stat = file.metadata().ok()?;
    let age = now.duration_since(stat.modified().ok()?).ok()?;
    if stat.len() == 0 {
        let ttl = NEGATIVE_TTL.saturating_sub(age);
        return (!ttl.is_zero()).then_some(Answer { pic: None, ttl });
    }
    let limit = (max + 4096) as u64;
    if age >= POSITIVE_TTL || stat.len() > limit { return None; }
    let mut data = Vec::new();
    file.take(limit + 1).read_to_end(&mut data).ok()?;
    if data.len() as u64 > limit { return None; }
    let newline = data.iter().take(4096).position(|b| *b == b'\n')?;
    let raw: Value = serde_json::from_slice(&data[..newline]).ok()?;
    if !raw.is_object() { return None; }
    let meta = Meta { brand_tip: raw["tip"].as_str().map(String::from), expires: raw["expires"].as_i64() };
    let ttl = ttl(key, &meta, age, now);
    if ttl.is_zero() { return None; }
    let bytes = &data[newline + 1..];
    if bytes.len() > max { return None; }
    Some(Answer { pic: Some(decode(key, &meta, bytes)?), ttl })
}

fn store(path: &Path, generation: u64, entry: Option<(&Meta, &[u8])>) {
    use std::io::Write;
    let _disk = DISK.lock().unwrap_or_else(|e| e.into_inner());
    if generation != GEN.load(Ordering::SeqCst) { return; }
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() { return; }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let write = || -> Option<()> {
        let mut file = std::fs::File::create(&tmp).ok()?;
        if let Some((meta, bytes)) = entry {
            let header = serde_json::to_vec(&serde_json::json!({"tip": meta.brand_tip, "expires": meta.expires})).ok()?;
            if header.len() >= 4096 { return None; }
            file.write_all(&header).ok()?;
            file.write_all(b"\n").ok()?;
            file.write_all(bytes).ok()?;
        }
        drop(file);
        std::fs::rename(&tmp, path).ok()
    };
    if write().is_none() { let _ = std::fs::remove_file(tmp); }
}

struct PublicDns;

impl reqwest::dns::Resolve for PublicDns {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let host = format!("{}.", name.as_str().trim_end_matches('.'));
            let list: Vec<_> = tokio::net::lookup_host((host.as_str(), 0)).await?
                .filter(|addr| public_ip(addr.ip())).collect();
            Ok(Box::new(list.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

fn public_ip(ip: std::net::IpAddr) -> bool {
    crate::reader::public_ip(ip) && match ip {
        std::net::IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !matches!((a, b, c), (192, 0, 0) | (192, 88, 99) | (198, 18..=19, _))
        }
        // Only global-unicast, excluding transition and documentation ranges.
        std::net::IpAddr::V6(v) => matches!(v.segments(), [0x2000..=0x3fff, _, _, _, _, _, _, _])
            && !matches!(v.segments(), [0x2002 | 0x3fff, ..] | [0x2001, 0..=0x01ff | 0x0db8, ..]),
    }
}

pub(crate) fn http() -> Option<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(6))
        .dns_resolver(Arc::new(PublicDns))
        .no_proxy()
        // the icon services answer directly; a redirect would go somewhere nobody approved
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("mdmail")
        .build().ok()
}

/// Why a download gave nothing: a definitive answer (cached as missing) or a passing failure
/// (timeout, offline, server error; not cached, asked again next time).
#[derive(Debug, PartialEq)]
enum Miss { Definitive, Transient }

fn get_capped(url: &str) -> Result<(Vec<u8>, String), Miss> {
    let mut r = http().ok_or(Miss::Transient)?.get(url).send().map_err(|_| Miss::Transient)?;
    let st = r.status();
    if st.is_server_error() || st.as_u16() == 429 || st.as_u16() == 408 { return Err(Miss::Transient); }
    if !st.is_success() { return Err(Miss::Definitive); }
    if r.content_length().is_some_and(|n| n > MAX_BYTES as u64) { return Err(Miss::Definitive); }
    let ct = r.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    // read at most one byte past the cap, whatever the server streams
    let mut bytes = Vec::new();
    (&mut r).take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|_| Miss::Transient)?;
    if bytes.len() < 10 || bytes.len() > MAX_BYTES { return Err(Miss::Definitive); }
    Ok((bytes, ct))
}

fn fetch(job: &Job) -> Answer {
    let current = || job.generation == GEN.load(Ordering::SeqCst)
        && match &job.source {
            Source::Web { access, .. } => *access == Access::read(),
            Source::Contact(..) => true,
        };
    let key = &job.key;
    let retry = Answer { pic: None, ttl: RETRY_TTL };
    if !current() { return retry; }
    let path = cache_path(key);
    let max = if matches!(&job.source, Source::Contact(..)) { crate::vcard::MAX_IMAGE_BYTES } else { MAX_BYTES };
    if let Some(hit) = cached(&path, key, max, SystemTime::now()) { return hit; }
    if !current() { return retry; }
    let got = match &job.source {
        Source::Contact(photo, client) => crate::contacts_x::photo_media_bytes(client.as_deref(), &photo.media)
            .map(|bytes| (Meta::default(), bytes)).ok_or(Miss::Transient),
        Source::Web { demo, .. } => download(key, *demo, &current),
    };
    match got {
        Ok((meta, bytes)) if bytes.len() <= max => {
            if let Some(pic) = decode(key, &meta, &bytes) {
                let ttl = ttl(key, &meta, Duration::ZERO, SystemTime::now());
                if ttl.is_zero() { return retry; }
                store(&path, job.generation, Some((&meta, &bytes)));
                return Answer { pic: Some(pic), ttl };
            }
        }
        Err(Miss::Transient) => return retry,
        _ => {}
    }
    store(&path, job.generation, None);
    Answer { pic: None, ttl: NEGATIVE_TTL }
}

/// What a key's picture is fetched from.
fn download(key: &str, demo: bool, current: &dyn Fn() -> bool) -> Result<(Meta, Vec<u8>), Miss> {
    let (kind, v) = key.split_once(':').ok_or(Miss::Definitive)?;
    if demo { return demo_download(kind, v); }
    match kind {
        "fav" => get_capped(&format!("https://icons.duckduckgo.com/ip3/{}.ico", crate::jmap::pct(v)))
            .and_then(|(b, ct)| if ct.contains("svg") || ct.contains("html") { Err(Miss::Definitive) } else { Ok((Meta::default(), b)) }),
        "grav" => gravatar(&format!("https://gravatar.com/avatar/{v}?s=128&d=404")),
        "bimi" => {
            let now = chrono::Utc::now().timestamp().max(0) as u64;
            let start = Instant::now();
            let within_budget = || start.elapsed() < Duration::from_secs(15) && current();
            bimi(&crate::bimi::Live(&within_budget), v, &crate::bimi::roots(), now)
        }
        _ => Err(Miss::Definitive),
    }
}

fn bimi(net: &dyn crate::bimi::Net, domain: &str, roots: &[Vec<u8>], now: u64) -> Result<(Meta, Vec<u8>), Miss> {
    let (brand, svg) = crate::bimi::indicator(net, domain, roots, now).map_err(|_| Miss::Transient)?.ok_or(Miss::Definitive)?;
    let brand_tip = crate::bimi::description(domain, &brand).map(|text| crate::admin::clean_cell(&text));
    let expires = match brand { crate::bimi::Info::Verified { not_after, .. } => Some(not_after), _ => None };
    Ok((Meta { brand_tip, expires }, svg))
}

fn gravatar(url: &str) -> Result<(Meta, Vec<u8>), Miss> {
    get_capped(url).map(|(bytes, _)| (Meta::default(), bytes))
}

fn demo_download(kind: &str, key: &str) -> Result<(Meta, Vec<u8>), Miss> {
    use crate::ui::demo_senders as demo;
    match kind {
        "bimi" if key == demo::BRAND => {
            let roots = crate::bimi::split_pem(include_str!("bimi_fixtures/root.pem")).map_err(|_| Miss::Definitive)?;
            // Pin the fixture's verification time so the demo remains deterministic.
            bimi(&demo::Bimi, key, &roots, 1_800_000_000)
        }
        "grav" => gravatar(&demo::serve_gravatar(key).ok_or(Miss::Definitive)?),
        _ => Err(Miss::Definitive),
    }
}

fn decode(key: &str, meta: &Meta, bytes: &[u8]) -> Option<Pic> {
    let domain = key.strip_prefix("bimi:");
    let image = if domain.is_some() { svg_raster(bytes)? } else { raster(bytes)? };
    let brand_tip = domain.and(meta.brand_tip.clone());
    Some(Pic { image, logo: domain.is_some() || key.starts_with("fav:"), brand_tip })
}

/// Decode an icon or photo and fit it in a square (an icon of 1-2 px is the "no icon" answer).
pub fn raster(bytes: &[u8]) -> Option<Raster> {
    let reader = || image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok();
    let (w, h) = reader()?.into_dimensions().ok()?;
    if w <= 2 || h <= 2 || w > 2048 || h > 2048 { return None; }
    let mut reader = reader()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let t = img.resize_to_fill(EDGE, EDGE, image::imageops::FilterType::Triangle).to_rgba8();
    Some(Raster::new(t))
}

/// The logo URL of a BIMI record ("v=BIMI1; l=https://…/logo.svg; a=…"); https only. The record
/// is read by `bimi::pick_record`, the one parse the sender logo and the verified badge share.
pub fn bimi_logo_url(record: &str) -> Option<String> {
    crate::bimi::pick_record(&[record.to_string()]).and_then(|r| r.logo_url).filter(|u| safe_https_host(u))
}

/// A logo URL named by a sender's DNS may only reach a public host by name: no IP literals,
/// no local or internal names, no other port, no credentials (no probing of the local network).
pub fn safe_https_host(u: &str) -> bool { safe_public_host(u, false) }

/// `safe_https_host`, and with `allow_http` plain http too (a certificate's CRL address is http).
pub fn safe_public_host(u: &str, allow_http: bool) -> bool {
    let Ok(url) = reqwest::Url::parse(u) else { return false };
    let scheme_ok = url.scheme() == "https" || (allow_http && url.scheme() == "http");
    if !scheme_ok || url.port().is_some() || !url.username().is_empty() || url.password().is_some() { return false; }
    // an IP literal (v6 in brackets, or all-numeric v4) is never a brand's logo host
    let Some(d) = url.host_str() else { return false };
    !d.starts_with('[') && d.parse::<std::net::IpAddr>().is_err() && valid_domain(d) && !d.split('.').all(|l| l.chars().all(|c| c.is_ascii_digit()))
}

/// TXT records of a name, through the system resolver.
#[cfg(windows)]
pub(crate) fn txt_records(name: &str) -> Result<Vec<String>, ()> {
    use windows::Win32::NetworkManagement::Dns::*;
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut head: *mut DNS_RECORDA = std::ptr::null_mut();
    let mut out = vec![];
    unsafe {
        let opts = DNS_QUERY_TREAT_AS_FQDN | DNS_QUERY_NO_MULTICAST;
        let status = DnsQuery_W(windows::core::PCWSTR(wide.as_ptr()), DNS_TYPE_TEXT, opts, None, &mut head, None);
        if status.0 != 0 {
            return match status.0 { 9003 | 9501 => Ok(out), _ => Err(()) };
        }
        let mut rec = head as *mut DNS_RECORDW;
        while !rec.is_null() {
            let r = &*rec;
            if r.wType == DNS_TYPE_TEXT.0 {
                let txt = &r.Data.TXT;
                let arr = std::ptr::addr_of!(txt.pStringArray).cast::<windows::core::PWSTR>();
                // a record split in several strings is one value (RFC 7208 §3.3 style)
                let joined: String = (0..txt.dwStringCount as usize).filter_map(|i| (*arr.add(i)).to_string().ok()).collect();
                out.push(joined);
            }
            rec = r.pNext;
        }
        DnsFree(Some(head as *const _), DnsFreeRecordList);
    }
    Ok(out)
}

#[cfg(not(windows))]
pub(crate) fn txt_records(_name: &str) -> Result<Vec<String>, ()> { Ok(vec![]) }

/// The host of the account's JMAP URL.
pub fn host_of(base: &str) -> String { reqwest::Url::parse(base).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default() }

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn root_domains_and_validity() {
        assert_eq!(root_domain("newsletter.example.com"), "example.com");
        assert_eq!(root_domain("mail.shop.example.co.uk"), "example.co.uk");
        assert_eq!(root_domain("Example.COM."), "example.com");
        assert!(valid_domain("mail.example.org"));
        assert!(!valid_domain("localhost") && !valid_domain("printer.local") && !valid_domain("a..b") && !valid_domain("-x.com") && !valid_domain("x_y.com"));
    }

    #[test]
    fn candidate_order_follows_bulwark() {
        let all = Prefs { favicons: true, gravatar: true, in_junk: false };
        let c = candidates("Jane@News.Acme.org", Some("news.acme.org"), &all);
        assert_eq!(c.len(), 3);
        assert_eq!(c[0], "bimi:news.acme.org");
        assert!(c[1].starts_with("grav:"));
        assert_eq!(c[2], "fav:acme.org");
        // no logo without a DMARC pass for the From domain itself
        assert_eq!(candidates("a@x.acme.org", Some("acme.org"), &all).len(), 2);
        // personal providers get no favicon; off settings ask for nothing
        assert_eq!(candidates("a@gmail.com", None, &Prefs { favicons: true, ..Default::default() }), Vec::<String>::new());
        assert!(candidates("a@b.com", None, &Prefs::default()).is_empty());
        assert!(candidates("not-an-address", None, &all).is_empty());
    }

    #[test]
    fn fetch_gates_apply_before_contact_or_web_jobs() {
        use crate::trust::ContentPolicy::*;
        let mut sender = Sender { email: "a@b.com".into(), brand: Some("b.com".into()), junk: true };
        let mut access = Access { prefs: Prefs { favicons: true, ..Prefs::default() }, policy: Allow, trusted: vec![] };
        let never = |_, _| panic!("a fetch was queued");
        assert!(get_with(&sender, &access, false, || panic!("Junk gate must run first"), never).is_none());
        sender.junk = false;
        access.prefs.favicons = false;
        assert!(get_with(&sender, &access, false, || None, never).is_none());
        access.prefs.favicons = true;
        for policy in [Ask, Block] {
            access.policy = policy;
            assert!(get_with(&sender, &access, false, || None, never).is_none());
        }
        access.trusted.push(sender.email.clone());
        sender.junk = true;
        access.prefs.in_junk = true;
        assert!(get_with(&sender, &access, true, || None, never).is_none(), "wait for the address book");
        let started = RefCell::new(vec![]);
        get_with(&sender, &access, false, || None, |key, _| { started.borrow_mut().push(key); true });
        assert_eq!(*started.borrow(), vec!["bimi:b.com"]);
    }

    #[test]
    fn contact_photo_is_first_even_when_remote_images_are_blocked() {
        let photo = ContactPhoto::new("account", &json!({"blobId":"photo"}));
        let sender = Sender { email: "a@b.com".into(), ..Default::default() };
        let access = Access { prefs: Prefs::default(), policy: crate::trust::ContentPolicy::Block, trusted: vec![] };
        let started = RefCell::new(vec![]);
        let got = get_with(&sender, &access, false, || Some((photo.clone(), None)), |key, src| {
            assert!(matches!(src, Source::Contact(..)));
            started.borrow_mut().push(key);
            true
        });
        assert!(got.is_none());
        assert_eq!(*started.borrow(), vec![photo.key]);
    }

    #[test]
    fn gravatar_hash_is_sha256_of_the_normalised_address() {
        assert_eq!(gravatar_hash(" Test@Example.com "), gravatar_hash("test@example.com"));
        assert_eq!(gravatar_hash("test@example.com").len(), 64);
    }

    /// The hash memo keeps a session's senders: it must not grow with every address ever seen, and
    /// signing out must not leave the previous account's senders in memory.
    #[test]
    fn hash_memo_is_bounded_and_forgotten_on_sign_out() {
        forget_memory();
        assert_eq!(hash_cache_len(), 0);
        assert_eq!(gravatar_hash_cached(" Alice@Example.test "), gravatar_hash("alice@example.test"));
        assert_eq!(hash_cache_len(), 1);
        // the same address in other case is the same entry
        assert_eq!(gravatar_hash_cached("alice@EXAMPLE.test"), gravatar_hash("alice@example.test"));
        assert_eq!(hash_cache_len(), 1);
        forget_memory();
        assert_eq!(hash_cache_len(), 0);
        // sign-out clears it too (cancel_pending is what main.rs calls)
        gravatar_hash_cached("bob@example.test");
        assert_eq!(hash_cache_len(), 1);
        cancel_pending();
        assert_eq!(hash_cache_len(), 0);
        // past the cap the memo starts over instead of holding every sender of the session
        for i in 0..HASH_CACHE_MAX { gravatar_hash_cached(&format!("s{i}@example.test")); }
        assert_eq!(hash_cache_len(), HASH_CACHE_MAX);
        assert_eq!(gravatar_hash_cached("one-more@example.test"), gravatar_hash("one-more@example.test"));
        assert_eq!(hash_cache_len(), 1);
    }

    #[test]
    fn bimi_records_and_dmarc() {
        assert_eq!(bimi_logo_url("v=BIMI1; l=https://x.com/l.svg; a=https://x.com/c.pem").as_deref(), Some("https://x.com/l.svg"));
        assert_eq!(bimi_logo_url("v=BIMI1; l=http://x.com/l.svg"), None);
        assert_eq!(bimi_logo_url("v=spf1 include:x"), None);
        assert_eq!(host_of("https://mail.mine.org:443/jmap"), "mail.mine.org");
        // logo URLs only to public names
        for bad in ["https://10.0.0.5/l.svg", "https://localhost/l.svg", "https://[::1]/l.svg", "https://x.local/l.svg", "https://a.com:8443/l.svg", "https://u:p@a.com/l.svg", "https://127.0.0.1/x"] {
            assert!(!safe_https_host(bad), "{bad}");
            assert_eq!(bimi_logo_url(&format!("v=BIMI1; l={bad}")), None);
        }
        assert!(safe_https_host("https://brand.example.com/logo.svg"));
    }

    #[test]
    fn idle_worker_is_counted_out_under_the_queue_lock() {
        let mut w = WORK.lock().unwrap();
        w.0.clear();
        w.1 = 1;
        drop(w);
        assert!(next_job().is_none());
        assert_eq!(WORK.lock().unwrap().1, 0);
    }

    #[test]
    fn rasters_fit_a_square_and_reject_pixels() {
        let mut png = vec![];
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(32, 16, image::Rgba([1, 2, 3, 255])))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let b = raster(&png).unwrap();
        assert_eq!((b.width(), b.height()), (EDGE, EDGE));
        let mut dot = vec![];
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(1, 1)).write_to(&mut std::io::Cursor::new(&mut dot), image::ImageFormat::Png).unwrap();
        assert!(raster(&dot).is_none());
    }

    /// A one-shot local HTTP server: answers each connection with the next canned response.
    fn serve(responses: Vec<Vec<u8>>) -> String {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for r in responses {
                let Ok((mut c, _)) = l.accept() else { return };
                let mut buf = [0u8; 2048];
                let _ = c.read(&mut buf);
                let _ = c.write_all(&r);
            }
        });
        format!("http://{addr}/avatar")
    }

    fn http_reply(status: &str, ct: &str, body: &[u8]) -> Vec<u8> {
        let head = ["HTTP/1.1 ".to_string() + status, format!("Content-Type: {ct}"), format!("Content-Length: {}", body.len()), "Connection: close".into(), String::new(), String::new()];
        let mut r = head.join("\r\n").into_bytes();
        r.extend_from_slice(body);
        r
    }

    #[test]
    fn an_unknown_key_is_marked_pending_and_started_once() {
        // regression: the first unknown key used to panic with "RefCell already borrowed"
        let started = RefCell::new(vec![]);
        let start = || { started.borrow_mut().push("grav:aa".to_string()); true };
        assert!(matches!(look("grav:aa", start), Look::Pending));
        assert!(matches!(look("grav:aa", start), Look::Pending));
        assert_eq!(*started.borrow(), vec!["grav:aa".to_string()]);
        seed("grav:aa", None);
        assert!(matches!(look("grav:aa", || panic!("not again")), Look::Missing));
        seed("grav:aa", Some(solid_pic()));
        assert!(matches!(look("grav:aa", || panic!("not again")), Look::Ready(_)));
        SLOTS.with(|s| s.borrow_mut().insert("grav:aa".into(), Slot::Answer(None, Instant::now())));
        assert!(matches!(look("grav:aa", start), Look::Pending));
        assert_eq!(started.borrow().len(), 2);
    }

    fn seed(key: &str, pic: Option<Pic>) {
        SLOTS.with(|s| s.borrow_mut().insert(key.into(), Slot::Answer(pic, Instant::now() + NEGATIVE_TTL)));
    }

    fn solid_pic() -> Pic {
        Pic { image: Arc::new(image::RgbaImage::new(1, 1)), logo: false, brand_tip: None }
    }

    #[test]
    fn gravatar_on_asks_for_the_photo_once_and_falls_back_to_initials() {
        let access = Access { prefs: Prefs { gravatar: true, ..Prefs::default() }, policy: crate::trust::ContentPolicy::Allow, trusted: vec![] };
        let sender = Sender { email: "jane@example.test".into(), ..Default::default() };
        let started = RefCell::new(vec![]);
        let go = || get_with(&sender, &access, false, || None, |k, _| { started.borrow_mut().push(k); true });
        assert!(go().is_none());
        assert!(go().is_none());
        assert_eq!(*started.borrow(), vec![format!("grav:{}", gravatar_hash("jane@example.test"))]);
        // no photo for this address: no picture, and no other candidate is asked for
        seed(&started.borrow()[0], None);
        assert!(go().is_none());
        assert_eq!(started.borrow().len(), 1);
        // a photo that arrived is returned
        seed(&started.borrow()[0], Some(solid_pic()));
        assert!(go().is_some_and(|pic| !pic.logo));
    }

    #[test]
    fn a_panic_in_avatar_code_is_contained() {
        assert_eq!(guarded(|| 7), Some(7));
        assert!(guarded(|| -> u8 { panic!("boom") }).is_none());
    }

    #[test]
    fn answers_from_the_gravatar_server_are_classified() {
        let mut png = vec![];
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(128, 128, image::Rgba([9, 8, 7, 255])))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let url = serve(vec![
            http_reply("404 Not Found", "text/plain", b"Not Found"),
            http_reply("500 Internal Server Error", "text/plain", b"oops"),
            http_reply("429 Too Many Requests", "text/plain", b"slow down"),
            http_reply("302 Found", "text/plain", b"moved"),
            http_reply("200 OK", "text/html", b"<html>not a picture at all</html>"),
            http_reply("200 OK", "image/png", &vec![0u8; MAX_BYTES + 10]),
            http_reply("200 OK", "image/png", b"x"),
            http_reply("200 OK", "image/png", &png),
        ]);
        let miss = |r: Result<(Vec<u8>, String), Miss>| r.unwrap_err();
        assert_eq!(miss(get_capped(&url)), Miss::Definitive); // 404: no photo, cached as missing
        assert_eq!(miss(get_capped(&url)), Miss::Transient);
        assert_eq!(miss(get_capped(&url)), Miss::Transient);
        assert_eq!(miss(get_capped(&url)), Miss::Definitive); // redirects are not followed
        // an HTML body comes through the download, and the decoder turns it down
        let (html, _) = get_capped(&url).unwrap();
        assert!(decode("grav:x", &Meta::default(), &html).is_none());
        assert_eq!(miss(get_capped(&url)), Miss::Definitive); // over the cap
        assert_eq!(miss(get_capped(&url)), Miss::Definitive); // too small to be an image
        let (bytes, ct) = get_capped(&url).unwrap();
        assert_eq!(ct, "image/png");
        assert!(decode("grav:x", &Meta::default(), &bytes).is_some_and(|b| b.image.dimensions() == (EDGE, EDGE)));
        // a refused connection is a passing failure
        assert_eq!(miss(get_capped("http://127.0.0.1:9/avatar")), Miss::Transient);
    }

    #[test]
    fn undecodable_bytes_give_no_picture() {
        assert!(decode("grav:x", &Meta::default(), &[]).is_none());
        assert!(decode("grav:x", &Meta::default(), b"GIF89a-but-not-really").is_none());
        assert!(decode("fav:example.com", &Meta::default(), &[0u8; 64]).is_none());
        // a truncated PNG
        let mut png = vec![];
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(16, 16)).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        png.truncate(png.len() / 2);
        assert!(decode("grav:x", &Meta::default(), &png).is_none());
        let mut huge = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(4096, 3)).write_to(&mut std::io::Cursor::new(&mut huge), image::ImageFormat::Png).unwrap();
        assert!(decode("grav:x", &Meta::default(), &huge).is_none());
    }

    #[test]
    fn safe_mode_turns_the_network_pictures_off() {
        let mut m = serde_json::Map::new();
        m.insert("senderFavicons".into(), json!(true));
        m.insert("gravatarAvatars".into(), json!(true));
        m.insert("showAvatarsInJunk".into(), json!(true));
        let on = Prefs::from_settings(&m, false);
        assert!(on.favicons && on.gravatar && on.any());
        let safe = Prefs::from_settings(&m, true);
        assert!(!safe.favicons && !safe.gravatar && !safe.any());
        assert!(safe.in_junk);
    }

    #[test]
    fn an_undecodable_bimi_logo_is_no_logo() {
        let ok = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#;
        let r = svg_raster(ok).expect("a valid logo draws");
        assert_eq!((r.width(), r.height()), (EDGE, EDGE));
        assert!(svg_raster(b"<html>not a logo</html>").is_none());
        let external = br#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><image href="file:///photo.png"/></svg>"#;
        assert!(svg_raster(external).is_none());
        let deep = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32">{}{}</svg>"#, "<g>".repeat(40), "</g>".repeat(40));
        assert!(svg_raster(deep.as_bytes()).is_none());
    }

    #[test]
    fn disk_entries_expire_and_corruption_is_a_cache_miss() {
        let dir = std::env::temp_dir().join(format!("mdmail-avatar-ttl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("picture");
        let mut png = vec![];
        image::RgbaImage::new(16, 16).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mut raw = b"{}\n".to_vec();
        raw.extend_from_slice(&png);
        std::fs::write(&path, raw).unwrap();
        let modified = || std::fs::metadata(&path).unwrap().modified().unwrap();
        let now = modified();
        assert!(cached(&path, "grav:x", MAX_BYTES, now + POSITIVE_TTL - Duration::from_secs(1)).unwrap().pic.is_some());
        assert!(cached(&path, "grav:x", MAX_BYTES, now + POSITIVE_TTL).is_none());
        std::fs::write(&path, b"{}\nnot a picture").unwrap();
        assert!(cached(&path, "grav:x", MAX_BYTES, modified()).is_none());
        std::fs::write(&path, []).unwrap();
        let now = modified();
        assert!(cached(&path, "grav:x", MAX_BYTES, now).unwrap().pic.is_none());
        assert!(cached(&path, "grav:x", MAX_BYTES, now + NEGATIVE_TTL).is_none());
        let expires = 1_800_000_000;
        let meta = Meta { brand_tip: Some("Verified".into()), expires: Some(expires) };
        let end = SystemTime::UNIX_EPOCH + Duration::from_secs(expires as u64);
        assert_eq!(ttl("bimi:x", &meta, Duration::ZERO, end - Duration::from_secs(1)), Duration::from_secs(1));
        assert_eq!(ttl("bimi:x", &meta, Duration::ZERO, end), Duration::ZERO);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn demo_fixtures_exercise_the_same_decoders() {
        let (meta, svg) = demo_download("bimi", crate::ui::demo_senders::BRAND).unwrap();
        let logo = decode("bimi:brand.example.test", &meta, &svg).unwrap();
        assert!(logo.logo && logo.brand_tip.unwrap().contains("Example Brand"));
        let hash = gravatar_hash(crate::ui::demo_senders::GRAVATAR);
        let (meta, png) = demo_download("grav", &hash).unwrap();
        assert!(!decode("grav:x", &meta, &png).unwrap().logo);
    }

    #[test]
    fn public_resolver_excludes_local_and_transition_addresses() {
        for ip in ["127.0.0.1", "10.0.0.1", "169.254.169.254", "::1", "fe80::1", "::ffff:127.0.0.1", "2002:7f00:1::1"] {
            assert!(!public_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "2606:4700::1111"] { assert!(public_ip(ip.parse().unwrap()), "{ip}"); }
    }
}
