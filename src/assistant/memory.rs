//! Account-local assistant notes. This file is outside settings sync and export.
use serde_json::{json, Map, Value};
use std::{fs, io, path::{Path, PathBuf}, sync::Mutex};

const FILE: &str = "ai-memory.json";
const LEGACY: &str = "memory.txt";
const MAX_NOTES: usize = 32;
pub(crate) const MAX_NOTE: usize = 300;
static LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn account_key(server: &str, user: &str) -> String { super::logins::login_key(server, user) }

pub(crate) struct Store(PathBuf);

impl Store {
    pub(crate) fn profile() -> Self { Self(crate::config_dir()) }
    pub(crate) fn directory(path: &Path) -> Self { Self(path.into()) }

    #[cfg(test)]
    pub(crate) fn fixture(path: &Path) -> Self { Self(path.into()) }

    fn read(&self) -> io::Result<Map<String, Value>> {
        match fs::read(self.0.join(FILE)) {
            Ok(data) => Ok(serde_json::from_slice(&data)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Map::new()),
            Err(e) => Err(e),
        }
    }

    pub(crate) fn notes(&self, account: &str) -> io::Result<Vec<String>> {
        let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        account_notes(&self.read()?, account)
    }

    pub(crate) fn add(&self, account: &str, note: &str) -> io::Result<()> {
        if note.trim().is_empty() || note.chars().count() > MAX_NOTE {
            return Err(io::Error::other("Use between 1 and 300 characters for a note."));
        }
        let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = self.read()?;
        let mut notes = account_notes(&all, account)?;
        if notes.iter().any(|n| n == note) { return Ok(()); }
        if notes.len() >= MAX_NOTES {
            return Err(io::Error::other("This account has 32 notes. Delete a note in Settings first."));
        }
        notes.push(note.into());
        all.insert(account.to_owned(), json!(notes));
        fs::create_dir_all(&self.0)?;
        crate::settings::write_file(&self.0.join(FILE), &all)
    }

    pub(crate) fn delete(&self, account: &str, note: &str) -> io::Result<()> {
        let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = self.read()?;
        let mut notes = account_notes(&all, account)?;
        let len = notes.len();
        notes.retain(|text| text != note);
        if len == notes.len() { return Ok(()); }
        if notes.is_empty() { all.remove(account); } else { all.insert(account.into(), json!(notes)); }
        crate::settings::write_file(&self.0.join(FILE), &all)
    }

    pub(crate) fn has_legacy(&self) -> bool { self.0.join(LEGACY).is_file() }

    pub(crate) fn forget_account(&self, account: &str) -> io::Result<()> {
        let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = self.read()?;
        if all.remove(account).is_some() { crate::settings::write_file(&self.0.join(FILE), &all)?; }
        Ok(())
    }

    pub(crate) fn migrate_account(&self, old: &str, login: &str) -> io::Result<()> {
        if old == login { return Ok(()); }
        let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = self.read()?;
        if !all.contains_key(old) { return Ok(()); }
        let mut notes = account_notes(&all, login)?;
        for note in account_notes(&all, old)? {
            if !notes.contains(&note) { notes.push(note); }
        }
        all.remove(old);
        all.insert(login.into(), json!(notes));
        crate::settings::write_file(&self.0.join(FILE), &all)
    }

    pub(crate) fn delete_legacy(&self) -> io::Result<()> { fs::remove_file(self.0.join(LEGACY)) }
}

fn account_notes(all: &Map<String, Value>, account: &str) -> io::Result<Vec<String>> {
    match all.get(account) {
        Some(notes) => Ok(serde_json::from_value(notes.clone())?),
        None => Ok(vec![]),
    }
}

pub(crate) fn remove_old_chats() {
    match remove_old_chats_in(&crate::config_dir()) {
        Ok(Some(count)) => crate::restore::log(&format!("Assistant privacy migration removed {count} obsolete chat file(s).")),
        Ok(None) => {}
        Err(e) => crate::restore::log(&format!("Assistant privacy migration could not remove every obsolete chat file: {e}")),
    }
}

fn remove_old_chats_in(dir: &Path) -> io::Result<Option<usize>> {
    let marker = dir.join("ai-chat-cleaned");
    if marker.is_file() { return Ok(None); }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut removed = 0;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_str().is_some_and(|n| n == "chat.json" || (n.starts_with("chat-") && n.ends_with(".json")))
            && entry.file_type()?.is_file() {
            fs::remove_file(entry.path())?;
            removed += 1;
        }
    }
    fs::File::create_new(marker)?;
    Ok(Some(removed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_persist_and_delete_only_from_the_current_account() {
        let dir = super::super::claude::TestScratch::new();
        let store = Store(dir.path().into());
        let alice = account_key("http://127.0.0.1:18090", "alice");
        let bob = account_key("http://127.0.0.1:18090", "bob");
        store.add(&alice, "Tea").unwrap();
        store.add(&bob, "Coffee").unwrap();
        store.add(&alice, "Tea").unwrap();
        assert_eq!(Store(dir.path().into()).notes(&alice).unwrap(), ["Tea"]);
        store.delete(&alice, "Tea").unwrap();
        assert!(store.notes(&alice).unwrap().is_empty());
        assert_eq!(store.notes(&bob).unwrap(), ["Coffee"]);
        fs::write(dir.path().join(LEGACY), "unscoped notes").unwrap();
        assert!(store.has_legacy());
        store.delete_legacy().unwrap();
        assert!(!store.has_legacy());
    }

    #[test]
    fn old_chats_are_removed_once_and_other_files_stay() {
        let dir = super::super::claude::TestScratch::new();
        for name in ["chat-old.json", "chat.json", "chat-note.txt", LEGACY] { fs::write(dir.path().join(name), "test").unwrap(); }
        assert_eq!(remove_old_chats_in(dir.path()).unwrap(), Some(2));
        assert!(!dir.path().join("chat-old.json").exists());
        assert!(dir.path().join(LEGACY).exists());
        assert!(dir.path().join("chat-note.txt").exists());
        assert_eq!(remove_old_chats_in(dir.path()).unwrap(), None);
    }
}
