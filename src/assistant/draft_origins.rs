use super::tools::mail::MessageId;
use serde_json::{Map, Value};
use std::{collections::HashSet, io, path::{Path, PathBuf}, sync::Mutex};

static LOCK: Mutex<()> = Mutex::new(());

fn path() -> PathBuf { crate::account_data_dir().join("assistant-draft-origins.json") }

fn key(login: &str, account: &str, id: &str) -> String {
    serde_json::json!([login, account, id]).to_string()
}

fn read(path: &Path) -> io::Result<Map<String, Value>> {
    match std::fs::read(path) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Map::new()),
        Err(error) => Err(error),
    }
}

fn get(all: &Map<String, Value>, draft: &MessageId) -> io::Result<Vec<MessageId>> {
    all.get(&key(&draft.login, &draft.account, &draft.id)).cloned()
        .map(|value| serde_json::from_value(value).map_err(io::Error::from))
        .unwrap_or_else(|| Ok(Vec::new()))
}

pub(crate) fn for_draft(draft: &MessageId) -> io::Result<Vec<MessageId>> {
    let _guard = LOCK.lock().unwrap_or_else(|error| error.into_inner());
    get(&read(&path())?, draft)
}

pub(crate) fn expand(messages: &mut Vec<MessageId>) -> io::Result<()> {
    if messages.is_empty() { return Ok(()); }
    let _guard = LOCK.lock().unwrap_or_else(|error| error.into_inner());
    expand_from(&read(&path())?, messages)
}

fn expand_from(all: &Map<String, Value>, messages: &mut Vec<MessageId>) -> io::Result<()> {
    let mut seen: HashSet<_> = messages.iter().cloned().collect();
    let mut i = 0;
    while let Some(message) = messages.get(i) {
        for origin in get(all, message)? {
            if seen.insert(origin.clone()) { messages.push(origin); }
        }
        i += 1;
    }
    Ok(())
}

pub(crate) fn store(login: &str, account: &str, id: &str, origins: &[MessageId]) -> Result<(), String> {
    if origins.is_empty() { return Ok(()); }
    store_at(&path(), login, account, id, origins).map_err(|error| format!("Could not record draft origins: {error}"))
}

fn store_at(path: &Path, login: &str, account: &str, id: &str, origins: &[MessageId]) -> io::Result<()> {
    let _guard = LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let mut all = read(path)?;
    let draft = MessageId { login: login.into(), account: account.into(), id: id.into() };
    let mut combined = get(&all, &draft)?;
    for origin in origins {
        if *origin != draft && !combined.contains(origin) { combined.push(origin.clone()); }
    }
    all.insert(key(login, account, id), serde_json::to_value(combined)?);
    if let Some(parent) = path.parent() { std::fs::create_dir_all(parent)?; }
    crate::settings::write_file(path, &all)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        expand_from(&read(&path).unwrap(), &mut members).unwrap();
        assert_eq!(members, vec![restored, draft, original]);
        std::fs::remove_file(path).unwrap();
    }
}
