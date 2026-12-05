//! First pages of message lists kept in memory (the preload): a folder opened, hovered or
//! predicted shows its rows at once from here, and the server's answer refreshes them behind.
//!
//! Keyed by the account (the client's `state_key`), the list filter and the unread-first size,
//! so a folder on another tab or account is another entry. Bounded by entry count and by an
//! estimate of the bytes the rows hold, least recently used out first. Only first pages are
//! kept (what `mail::page_size` asks for), never a search's. Signing out and the "clear cache"
//! action empty it. A page is only ever shown while its refresh runs, so a stale entry costs a
//! moment of old rows, not a wrong state: the refresh replaces them by id (`mail::list_loaded`).
use crate::jmap::ListPage;
use serde_json::Value;
use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;

/// At most this many first pages ...
pub const MAX_ENTRIES: usize = 24;
/// ... and this many estimated bytes of rows (a page of 50 is about 50 KB).
pub const MAX_BYTES: usize = 6 * 1024 * 1024;

struct Entry { key: String, page: ListPage, section: usize, bytes: usize }

#[derive(Default)]
pub struct ListCache {
    /// Least recently used first.
    entries: VecDeque<Entry>,
    bytes: usize,
    inflight: HashSet<String>,
    hits: u64,
    misses: u64,
    max_entries: usize,
    max_bytes: usize,
    /// Bumped by `clear`: a worker that began before a sign-out must not refill the cache.
    epoch: u64,
}

/// The cache key of a first page.
pub fn key(account: &str, filter: &Value, unread_first: Option<usize>, collapse: bool) -> String {
    format!("{account}\u{1}{filter}\u{1}{}\u{1}{collapse}", unread_first.map_or(String::new(), |n| n.to_string()))
}

/// Rough size of a page of rows in memory (headers, preview, keywords).
pub fn weight(p: &ListPage) -> usize {
    crate::bodycache::thread_weight(&p.emails)
        + p.emails.iter().map(|m| crate::bodycache::thread_weight(crate::thread_rows::siblings(m))).sum::<usize>()
        + p.threads.len() * 64 + 256
}

impl ListCache {
    pub fn new(max_entries: usize, max_bytes: usize) -> ListCache {
        ListCache { max_entries, max_bytes, ..Default::default() }
    }

    /// The page kept under `key` (the entry becomes the newest).
    pub fn get(&mut self, key: &str) -> Option<(ListPage, usize)> {
        let Some(i) = self.entries.iter().position(|e| e.key == key) else { self.misses += 1; return None };
        let e = self.entries.remove(i)?;
        let out = (e.page.clone(), e.section);
        self.entries.push_back(e);
        self.hits += 1;
        Some(out)
    }

    pub fn contains(&self, key: &str) -> bool { self.entries.iter().any(|e| e.key == key) }

    /// Keeps `page` under `key`, the older entries going when the caps are passed. A page that
    /// alone is over the byte cap is not kept.
    pub fn put(&mut self, key: String, page: ListPage, section: usize) {
        let bytes = weight(&page);
        if let Some(i) = self.entries.iter().position(|e| e.key == key) {
            if let Some(old) = self.entries.remove(i) { self.bytes -= old.bytes; }
        }
        if bytes > self.max_bytes { return; }
        self.bytes += bytes;
        self.entries.push_back(Entry { key, page, section, bytes });
        while self.entries.len() > self.max_entries || self.bytes > self.max_bytes {
            match self.entries.pop_front() { Some(old) => self.bytes -= old.bytes, None => break }
        }
    }

    /// Whether a prefetch of `key` should start now: it is not kept and not already running.
    /// When true the key is marked running until [`done`](Self::done).
    pub fn want(&mut self, key: &str) -> bool {
        if self.contains(key) || self.inflight.contains(key) { return false; }
        self.inflight.insert(key.to_string());
        true
    }

    pub fn done(&mut self, key: &str) { self.inflight.remove(key); }

    /// The cache's generation: read before a fetch starts, passed to [`put_if`](Self::put_if).
    pub fn epoch(&self) -> u64 { self.epoch }

    /// As [`put`](Self::put), unless the cache was cleared since `epoch` was read (a fetch that
    /// began before a sign-out or a "clear cache"). True: kept.
    pub fn put_if(&mut self, epoch: u64, key: String, page: ListPage, section: usize) -> bool {
        if epoch != self.epoch { return false; }
        self.put(key, page, section);
        true
    }

    pub fn clear(&mut self) { self.entries.clear(); self.bytes = 0; self.inflight.clear(); self.epoch += 1; }
    pub fn len(&self) -> usize { self.entries.len() }

    /// Rows in the selected login's cached pages, including its shared mailboxes.
    pub fn each_login_row(&self, login: &str, mut f: impl FnMut(&str, &Value)) {
        for entry in &self.entries {
            let Some((scope, _)) = entry.key.split_once('\u{1}') else { continue; };
            if !crate::smart_compose::owns_cache_scope(scope, login) { continue; }
            for row in &entry.page.emails {
                match row["id"].as_str().and_then(crate::unified::parse_row) {
                    Some((owner, _, _)) if owner != login => continue,
                    Some((owner, Some(shared), _)) => f(&crate::login_store::account_scope(owner, shared), row),
                    _ => f(scope, row),
                }
            }
        }
    }
    pub fn bytes(&self) -> usize { self.bytes }
    pub fn stats(&self) -> (u64, u64) { (self.hits, self.misses) }
}

static CACHE: Mutex<Option<ListCache>> = Mutex::new(None);

/// Runs `f` on the process-wide cache (any thread).
pub fn with<R>(f: impl FnOnce(&mut ListCache) -> R) -> R {
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(|| ListCache::new(MAX_ENTRIES, MAX_BYTES)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page(n: usize) -> ListPage {
        ListPage { emails: (0..n).map(|i| json!({"id": format!("m{i}"), "subject": "s", "preview": "p"})).collect(), total: n, ..Default::default() }
    }

    #[test]
    fn least_recently_used_goes_first() {
        let mut c = ListCache::new(2, usize::MAX);
        c.put("a".into(), page(1), 0);
        c.put("b".into(), page(1), 0);
        assert!(c.get("a").is_some());
        c.put("c".into(), page(1), 0);
        assert!(c.contains("a") && c.contains("c") && !c.contains("b"));
    }

    #[test]
    fn bytes_are_capped_and_counted() {
        let one = weight(&page(10));
        let mut c = ListCache::new(10, one * 2 + 1);
        for k in ["a", "b", "c"] { c.put(k.into(), page(10), 0); }
        assert_eq!(c.len(), 2);
        assert_eq!(c.bytes(), one * 2);
        c.put("a".into(), page(10), 0);
        assert_eq!(c.bytes(), one * 2);
        let mut tiny = ListCache::new(10, one - 1);
        tiny.put("x".into(), page(10), 0);
        assert_eq!(tiny.len(), 0);
    }

    #[test]
    fn a_prefetch_runs_once() {
        let mut c = ListCache::new(4, usize::MAX);
        assert!(c.want("k"));
        assert!(!c.want("k"));
        c.done("k");
        c.put("k".into(), page(1), 3);
        assert!(!c.want("k"));
        assert_eq!(c.get("k").map(|(_, s)| s), Some(3));
        assert_eq!(c.stats(), (1, 0));
    }

    #[test]
    fn a_fetch_begun_before_a_clear_is_dropped() {
        let mut c = ListCache::new(4, usize::MAX);
        let ep = c.epoch();
        assert!(c.want("k"));
        c.clear();
        assert!(!c.put_if(ep, "k".into(), page(1), 0));
        assert_eq!(c.len(), 0);
        let ep = c.epoch();
        assert!(c.put_if(ep, "k".into(), page(1), 0));
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn smart_compose_sees_list_and_body_scopes_for_the_same_login_only() {
        let client = crate::jmap::Client::fake("https://mail.test", "own", &[], |_| unreachable!());
        let other = crate::jmap::Client::fake("https://other-mail.test", "own", &[], |_| unreachable!());
        let mut cache = ListCache::new(4, usize::MAX);
        let filter = json!({"inMailbox":"inbox"});
        let shared = client.scoped("shared");
        for (n, c) in [(1, &client), (2, &shared), (4, &other)] {
            cache.put(key(&c.account_scope(), &filter, None, true), page(n), 0);
        }
        let mut rows = 0;
        cache.each_login_row(client.login_key(), |_, _| rows += 1);
        assert_eq!(rows, 3);
        assert!(crate::smart_compose::owns_cache_scope(&client.account_scope(), client.login_key()));
        assert!(!crate::smart_compose::owns_cache_scope(&other.account_scope(), client.login_key()));
    }

    #[test]
    fn unified_rows_use_their_own_scope_for_style_learning() {
        let login = "unified-style";
        let own = crate::login_store::account_scope(login, "primary");
        let shared = crate::login_store::account_scope(login, "shared");
        let mut page = page(3);
        page.emails[0]["id"] = json!(crate::unified::row_id(login, None, "same"));
        page.emails[1]["id"] = json!(crate::unified::row_id(login, Some("shared"), "same"));
        page.emails[2]["id"] = json!(crate::unified::row_id("another-login", None, "same"));
        let mut cache = ListCache::new(4, usize::MAX);
        cache.put(key(&own, &json!({"unified":true}), None, true), page, 0);
        let mut scopes = Vec::new();
        cache.each_login_row(login, |scope, _| scopes.push(scope.to_owned()));
        assert_eq!(scopes, [own, shared]);
    }

    #[test]
    fn keys_tell_filters_and_accounts_apart() {
        let f = json!({"inMailbox": "inbox"});
        assert_ne!(key("a", &f, None, true), key("b", &f, None, true));
        assert_ne!(key("a", &f, None, true), key("a", &f, Some(5), true));
        assert_ne!(key("a", &f, None, true), key("a", &json!({"inMailbox": "x"}), None, true));
        assert_ne!(key("a", &f, None, true), key("a", &f, None, false));
    }
}
