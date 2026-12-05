use super::tools::mail::MessageId;
use serde_json::{Map, Value};
use std::{collections::HashSet, io, path::{Path, PathBuf}, sync::{Mutex, RwLock}};

#[derive(Clone, Default)]
struct Cache { file: PathBuf, entries: Map<String, Value> }

static CACHE: std::sync::LazyLock<Mutex<Cache>> = std::sync::LazyLock::new(|| Mutex::new(Cache::default()));
static SNAPSHOT: std::sync::LazyLock<RwLock<Cache>> = std::sync::LazyLock::new(|| RwLock::new(Cache::default()));

fn publish(path: &Path, entries: &Map<String, Value>) {
    *SNAPSHOT.write().unwrap_or_else(|error| error.into_inner()) = Cache { file:path.into(), entries:entries.clone() };
}

fn path() -> PathBuf { crate::account_data_dir().join("assistant-draft-origins.json") }

fn key(login: &str, account: &str, id: &str) -> String {
    serde_json::json!([login, account, id]).to_string()
}

fn read(path: &Path) -> io::Result<Map<String, Value>> {
    let data = match std::fs::read(path) {
        Ok(data) => data,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => return Err(error),
    };
    match serde_json::from_slice::<Map<String, Value>>(&data) {
        Ok(entries) if entries.values().all(|value| serde_json::from_value::<Vec<MessageId>>(value.clone()).is_ok()) => Ok(entries),
        _ => {
            let backup = path.with_extension(format!("corrupt-{}.json", crate::recovery::new_id()));
            std::fs::rename(path, backup)?;
            eprintln!("Backed up corrupt assistant origin data.");
            Ok(Map::new())
        }
    }
}

fn locked() -> std::sync::MutexGuard<'static, Cache> {
    let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    let path = path();
    if cache.file != path {
        match read(&path) {
            Ok(entries) => {
                publish(&path, &entries);
                cache.file = path;
                cache.entries = entries;
            }
            Err(error) => log_error(&error),
        }
    }
    cache
}

fn log_error(error: &io::Error) {
    eprintln!("Assistant origin data could not be persisted or loaded ({:?}).", error.kind());
}

fn get(all: &Map<String, Value>, draft: &MessageId) -> Vec<MessageId> {
    lookup(all, &key(&draft.login, &draft.account, &draft.id))
}

fn lookup(all: &Map<String, Value>, key: &str) -> Vec<MessageId> {
    all.get(key).cloned().and_then(|value| serde_json::from_value(value).ok()).unwrap_or_default()
}

/// The editor only consults the in-memory snapshot. Save and send also recover
/// provenance from the replaced draft on their worker, including on first use.
pub(crate) fn warm() { drop(locked()); }

pub(crate) fn cached(draft: &MessageId) -> Vec<MessageId> {
    let snapshot = SNAPSHOT.read().unwrap_or_else(|error| error.into_inner());
    if snapshot.file == path() { get(&snapshot.entries, draft) } else { Vec::new() }
}

pub(crate) fn expand(messages: &mut Vec<MessageId>) -> io::Result<()> {
    if messages.is_empty() { return Ok(()); }
    let cache = locked();
    // Unsaved in-memory observations remain useful when disk writes fail.
    expand_from(&cache.entries, messages);
    Ok(())
}

fn expand_from(all: &Map<String, Value>, messages: &mut Vec<MessageId>) {
    let mut seen: HashSet<_> = messages.iter().cloned().collect();
    let mut i = 0;
    while let Some(message) = messages.get(i) {
        for origin in get(all, message) {
            if seen.insert(origin.clone()) { messages.push(origin); }
        }
        i += 1;
    }
}

#[cfg(test)]
thread_local! {
    static WRITE_FAULT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn with_write_fault<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) { WRITE_FAULT.set(self.0); }
    }
    let _restore = Restore(WRITE_FAULT.replace(true));
    f()
}

fn write(path: &Path, entries: &Map<String, Value>) -> io::Result<()> {
    #[cfg(test)]
    if WRITE_FAULT.get() { return Err(io::ErrorKind::PermissionDenied.into()); }
    if let Some(parent) = path.parent() { std::fs::create_dir_all(parent)?; }
    crate::settings::write_file(path, entries)
}

fn edit(f: impl FnOnce(&mut Map<String, Value>) -> bool) {
    let mut cache = locked();
    update_cache(&mut cache.entries, f, |entries| {
        let path = path();
        publish(&path, entries);
        write(&path, entries)
    });
}

fn update_cache(entries: &mut Map<String, Value>, f: impl FnOnce(&mut Map<String, Value>) -> bool,
    persist: impl FnOnce(&Map<String, Value>) -> io::Result<()>) {
    if f(entries) {
        if let Err(error) = persist(entries) { log_error(&error); }
    }
}

#[cfg(test)]
pub(crate) fn pending_origin(request: &str, origin: &MessageId) -> bool {
    let cache = locked();
    cache.entries.keys().any(|key| {
        let field: Vec<String> = serde_json::from_str(key).unwrap_or_default();
        field.first().is_some_and(|kind| kind == "pending")
            && field.get(3).is_some_and(|id| id == request)
            && lookup(&cache.entries, key).contains(origin)
    })
}

fn assoc(all: &mut Map<String, Value>, login: &str, account: &str, id: &str, origins: &[MessageId]) {
    let draft = MessageId { login: login.into(), account: account.into(), id: id.into() };
    let mut combined = get(all, &draft);
    combined.extend_from_slice(origins);
    expand_from(all, &mut combined);
    let mut seen = HashSet::new();
    combined.retain(|origin| *origin != draft && seen.insert(origin.clone()));
    all.insert(key(login, account, id), serde_json::to_value(combined).expect("message IDs serialize"));
}

pub(crate) fn outgoing(login: &str, account: &str, replaced: Option<&str>, origins: &[MessageId]) -> Vec<MessageId> {
    let mut result = origins.to_vec();
    if let Some(id) = replaced {
        result.extend(get(&locked().entries, &MessageId { login: login.into(), account: account.into(), id: id.into() }));
    }
    result
}

fn pending_key(login: &str, account: &str, request: &str, creation: &str) -> String {
    serde_json::json!(["pending", login, account, request, creation]).to_string()
}

/// Record the request-scoped creation ID before reaching the mail transport.
pub(crate) fn prepare(login: &str, account: &str, request: &str, creation: &str, origins: &[MessageId]) {
    if origins.is_empty() { return; }
    edit(|entries| {
        let mut resolved = origins.to_vec();
        expand_from(entries, &mut resolved);
        entries.insert(pending_key(login, account, request, creation),
            serde_json::to_value(resolved).expect("message IDs serialize"));
        true
    });
}

pub(crate) fn bind(login: &str, account: &str, request: &str, creation: &str, id: &str) {
    let pending = pending_key(login, account, request, creation);
    // Most ordinary mail operations never had an origin reservation.
    edit(|entries| {
        let origins = lookup(entries, &pending);
        if origins.is_empty() { return false; }
        assoc(entries, login, account, id, &origins);
        entries.remove(&pending);
        true
    });
}

/// Prune on ordinary mail operations as well as inside the assistant.
pub(crate) fn observe_missing(client: &crate::jmap::Client, calls: &Value, responses: &Value) {
    let mut absent = HashSet::new();
    for response in responses.as_array().into_iter().flatten() {
        if !matches!(response[0].as_str(), Some("Email/get" | "Email/set" | "Email/changes")) { continue; }
        let body = &response[1];
        let account = body["accountId"].as_str().or_else(|| calls.as_array().into_iter().flatten()
            .find(|call| call[2] == response[2]).and_then(|call| call[1]["accountId"].as_str())).unwrap_or(&client.account);
        for field in ["notFound", "destroyed"] {
            for id in body[field].as_array().into_iter().flatten().filter_map(Value::as_str) {
                absent.insert(MessageId { login:client.login_key().into(), account:account.into(), id:id.into() });
            }
        }
    }
    prune(&absent);
}

pub(crate) fn prune(ids: &HashSet<MessageId>) {
    if ids.is_empty() { return; }
    edit(|entries| {
        let mut changed = false;
        for id in ids { changed |= entries.remove(&key(&id.login, &id.account, &id.id)).is_some(); }
        changed
    });
}

#[cfg(test)]
fn store_at(path: &Path, login: &str, account: &str, id: &str, origins: &[MessageId]) -> io::Result<()> {
    let mut all = read(path)?;
    assoc(&mut all, login, account, id, origins);
    write(path, &all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_store_is_backed_up_and_failed_writes_leave_the_live_association() {
        let root = std::env::temp_dir().join(format!("mdmail-origin-backup-{}", crate::recovery::new_id()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("origins.json");
        std::fs::write(&file, b"{broken").unwrap();
        let mut entries = read(&file).unwrap();
        assert!(entries.is_empty());
        let backup = std::fs::read_dir(&root).unwrap().next().unwrap().unwrap().path();
        assert_eq!(std::fs::read(&backup).unwrap(), b"{broken");
        let origin = MessageId { login:"orig".into(), account:"a".into(), id:"source".into() };
        update_cache(&mut entries, |entries| {
            assoc(entries, "draft", "b", "created", &[origin.clone()]);
            true
        }, |_| Err(io::Error::from(io::ErrorKind::PermissionDenied)));
        let mut members = vec![MessageId { login:"draft".into(), account:"b".into(), id:"created".into() }];
        expand_from(&entries, &mut members);
        assert!(members.contains(&origin));
        write(&file, &entries).unwrap();
        std::fs::remove_file(backup).unwrap();
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn persisted_draft_chain_expands_original_across_logins() {
        let path = std::env::temp_dir().join(format!("mdmail-draft-origins-{}.json", crate::recovery::new_id()));
        let id = |login: &str, id: &str| MessageId { login: login.into(), account: "a".into(), id: id.into() };
        let original = id("first", "same");
        let draft = id("second", "same");
        let restored = id("second", "updated");
        store_at(&path, &draft.login, &draft.account, &draft.id, &[original.clone()]).unwrap();
        store_at(&path, &restored.login, &restored.account, &restored.id, &[draft.clone()]).unwrap();
        let mut members = vec![restored.clone()];
        expand_from(&read(&path).unwrap(), &mut members);
        assert_eq!(members, vec![restored, draft, original]);
        std::fs::remove_file(path).unwrap();
    }
}
