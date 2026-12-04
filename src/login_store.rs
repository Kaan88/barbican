//! The profile-local login index. Credential mutations are serialized by OAuth's profile lock.
use crate::secrets::{self, Backend};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginId {
    pub key: String,
    pub user: String,
    pub server: String,
    pub kind: String,
    pub accounts: Vec<String>,
}

impl LoginId {
    pub fn from_entry(v: &Value) -> Self {
        let field = |name: &str| v[name].as_str().unwrap_or("").to_owned();
        let mut accounts: Vec<String> = v["accountIds"].as_array().into_iter().flatten()
            .filter_map(|id| id.as_str().map(str::to_owned)).collect();
        accounts.sort();
        accounts.dedup();
        Self { key: field("loginId"), user: field("user"), server: canonical_server(&field("server")),
            kind: field("kind"), accounts }
    }

    pub fn new(mut self) -> Self {
        self.key = new_id();
        self
    }

    pub fn descriptor_eq(&self, other: &Self) -> bool {
        self.same_principal(other) && self.accounts == other.accounts
    }

    fn same_principal(&self, other: &Self) -> bool {
        self.user == other.user && self.server == other.server && self.kind == other.kind
    }

    pub fn same_account(&self, other: &Self, account: &str) -> bool {
        self.server == other.server && origin(&self.server).is_some()
            && other.accounts.iter().any(|a| a == account)
    }

    pub fn matches(&self, user: &str, server: &str) -> bool {
        self.user == user && self.server == canonical_server(server)
    }

    fn value(&self) -> Value {
        json!({"loginId":self.key, "user":self.user, "server":self.server, "kind":self.kind, "accountIds":self.accounts})
    }
}

pub fn new_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).expect("random login id");
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

fn valid_id(id: &str) -> bool {
    id.len() == 36 && id.bytes().enumerate().all(|(i, b)| {
        if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() && !b.is_ascii_uppercase() }
    })
}

pub fn origin(server: &str) -> Option<String> {
    if server.is_empty() { return None; }
    let url = reqwest::Url::parse(server).ok()?;
    url.host_str()?;
    Some(url.origin().ascii_serialization())
}

/// URL parsing canonicalizes host and port. Keep the original path bytes, including case.
pub fn canonical_server(server: &str) -> String {
    let server = server.trim();
    if server.is_empty() { return String::new(); }
    let input = if server.contains("://") { server.to_owned() } else { format!("https://{server}") };
    let Some(base) = origin(&input) else { return server.into(); };
    let suffix = input.split_once("://").and_then(|(_, rest)| rest.find('/').map(|i| &rest[i..])).unwrap_or("");
    format!("{base}{suffix}")
}

pub fn account_scope(server: &str, account: &str) -> String {
    format!("account:{}\n{}", canonical_server(server), account)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error { Read, Write, Removed }

#[derive(Clone, Default)]
pub struct Index {
    generation: u64,
    pub startup: Option<String>,
    pub rows: Vec<LoginId>,
    pending_delete: Vec<String>,
}

pub struct Store<'a> {
    backend: &'a dyn Backend,
    profile: &'a str,
    file: PathBuf,
}

impl<'a> Store<'a> {
    pub fn new(backend: &'a dyn Backend, profile: &'a str, dir: &Path) -> Self {
        Self { backend, profile, file: dir.join("login-index.json") }
    }

    fn target(key: &str) -> String { format!("mdmail/login/{key}") }

    pub fn read(&self) -> Result<Option<Index>, Error> {
        let text = match std::fs::read_to_string(&self.file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(Error::Read),
        };
        let data: Value = serde_json::from_str(&text).map_err(|_| Error::Read)?;
        let rows: Vec<_> = data["logins"].as_array().ok_or(Error::Read)?.iter().map(LoginId::from_entry).collect();
        let mut keys = std::collections::HashSet::new();
        if rows.iter().any(|row| !valid_id(&row.key) || !keys.insert(&row.key)) { return Err(Error::Read); }
        let pending_delete = serde_json::from_value::<Vec<String>>(data["pendingDelete"].clone()).map_err(|_| Error::Read)?;
        if pending_delete.iter().any(|key| !valid_id(key) || keys.contains(key)) { return Err(Error::Read); }
        let startup = serde_json::from_value::<Option<String>>(data["startup"].clone()).map_err(|_| Error::Read)?;
        if startup.as_ref().is_some_and(|id| !keys.contains(id)) { return Err(Error::Read); }
        Ok(Some(Index { generation: data["generation"].as_u64().ok_or(Error::Read)?, startup, rows, pending_delete }))
    }

    fn publish(&self, index: &Index) -> Result<(), Error> {
        let data = json!({"generation":index.generation.checked_add(1).ok_or(Error::Write)?,
            "startup":index.startup, "logins":index.rows.iter().map(LoginId::value).collect::<Vec<_>>(),
            "pendingDelete":index.pending_delete});
        crate::settings::write_file(&self.file, data.as_object().unwrap()).map_err(|_| Error::Write)
    }

    fn secret(&self, key: &str) -> Result<Option<Value>, Error> {
        self.backend.read_checked(&Self::target(key)).map_err(|_| Error::Read)?
            .map(|s| serde_json::from_str(&s).map_err(|_| Error::Read)).transpose()
    }

    fn write_secret(&self, key: &str, secret: &Value) -> Result<(), Error> {
        let target = Self::target(key);
        let text = secret.to_string();
        if !self.backend.write(&target, &text) && !self.backend.write(&target, &text) { return Err(Error::Write); }
        if self.secret(key)?.as_ref() != Some(secret) { return Err(Error::Write); }
        Ok(())
    }

    fn payload(v: &Value) -> Value {
        let mut secret = serde_json::Map::new();
        for key in ["pass", "refresh", "endpoint", "client"] {
            if let Some(value) = v.get(key) { secret.insert(key.into(), value.clone()); }
        }
        Value::Object(secret)
    }

    pub fn entry(&self, row: &LoginId) -> Result<Value, Error> {
        let mut entry = row.value();
        if let Some(secret) = self.secret(&row.key)? {
            for (key, value) in Self::payload(&secret).as_object().unwrap() { entry[key] = value.clone(); }
        }
        Ok(entry)
    }

    fn legacy(&self, name: &str) -> Result<[Option<Value>; 2], Error> {
        let new = self.backend.read_checked(&secrets::target(self.profile, name)).map_err(|_| Error::Read)?;
        let old = if crate::profile::is_default(self.profile) {
            self.backend.read_legacy_checked(name).map_err(|_| Error::Read)?
        } else { None };
        let parse = |text: Option<String>| text.map(|text| serde_json::from_str(&text).map_err(|_| Error::Read)).transpose();
        Ok([parse(new)?, parse(old)?])
    }

    /// Read both generations successfully before making any change. The published index is the
    /// migration marker; the original credentials stay untouched.
    pub fn migrate(&self) -> Result<Index, Error> {
        if let Some(index) = self.read()? { return Ok(index); }
        let [current, legacy] = self.legacy("accounts")?;
        let [session, legacy_session] = self.legacy("session")?;
        if session.iter().chain(&legacy_session).any(|v| !v.is_object()) { return Err(Error::Read); }
        let startup = session.as_ref().or(legacy_session.as_ref()).map(LoginId::from_entry);
        let mut entries = Vec::new();
        for (session, list) in [(session, current), (legacy_session, legacy)] {
            entries.extend(session);
            if let Some(list) = list { entries.extend(list.as_array().ok_or(Error::Read)?.iter().cloned()); }
        }
        let mut index = Index::default();
        let mut staged = Vec::new();
        for entry in entries {
            let row = LoginId::from_entry(&entry);
            if index.rows.iter().any(|old| row.descriptor_eq(old)) { continue; }
            let row = row.new();
            if startup.as_ref().is_some_and(|old| old.descriptor_eq(&row)) { index.startup = Some(row.key.clone()); }
            staged.push((row.key.clone(), Self::payload(&entry)));
            index.rows.push(row);
        }
        self.stage(&staged, &index)?;
        self.read()?.ok_or(Error::Read)
    }

    /// New keys are unreachable until the index commits. Roll back staged keys on failure.
    fn stage(&self, staged: &[(String, Value)], index: &Index) -> Result<(), Error> {
        if staged.is_empty() { return self.publish(index); }
        self.recover_staging()?;
        let path = self.file.with_file_name("login-staging.json");
        let pending = json!({"ids": staged.iter().map(|(key, _)| key).collect::<Vec<_>>()});
        crate::settings::write_file(&path, pending.as_object().unwrap()).map_err(|_| Error::Write)?;
        let result = staged.iter().try_for_each(|(key, v)| self.write_secret(key, v))
            .and_then(|_| self.publish(index));
        if result.is_ok() {
            let _ = std::fs::remove_file(path);
        } else {
            let _ = self.recover_staging();
        }
        result
    }

    fn recover_staging(&self) -> Result<(), Error> {
        let path = self.file.with_file_name("login-staging.json");
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(Error::Read),
        };
        let data: Value = serde_json::from_str(&text).map_err(|_| Error::Read)?;
        let ids: Vec<String> = serde_json::from_value(data["ids"].clone()).map_err(|_| Error::Read)?;
        if ids.iter().any(|key| !valid_id(key)) { return Err(Error::Read); }
        let index = self.read()?.unwrap_or_default();
        for key in ids {
            if !index.rows.iter().any(|row| row.key == key) { self.delete_secret(&key)?; }
        }
        std::fs::remove_file(path).map_err(|_| Error::Write)
    }

    pub fn recover(&self) {
        let _ = self.recover_staging();
        if let Ok(Some(index)) = self.read() {
            for key in index.pending_delete {
                let _ = self.finish_delete(&key);
            }
        }
    }

    pub fn save(&self, descriptor: &LoginId, entry: &Value) -> Result<LoginId, Error> {
        let mut index = self.migrate()?;
        let exact = index.rows.iter().position(|row| row.descriptor_eq(descriptor));
        let provisional = index.rows.iter().position(|row| row.accounts.is_empty() && row.same_principal(descriptor));
        if let Some(i) = exact.or(provisional) {
            let mut row = descriptor.clone();
            row.key.clone_from(&index.rows[i].key);
            let old = self.secret(&row.key)?;
            index.rows[i] = row.clone();
            index.startup = Some(row.key.clone());
            if let Err(err) = self.write_secret(&row.key, &Self::payload(entry)).and_then(|_| self.publish(&index)) {
                if let Some(old) = old { let _ = self.write_secret(&row.key, &old); }
                return Err(err);
            }
            return Ok(row);
        }
        let row = descriptor.clone().new();
        index.startup = Some(row.key.clone());
        index.rows.insert(0, row.clone());
        self.stage(&[(row.key.clone(), Self::payload(entry))], &index)?;
        Ok(row)
    }

    pub fn update(&self, key: &str, edit: impl FnOnce(&mut Value) -> bool) -> Result<bool, Error> {
        if !self.read()?.is_some_and(|idx| idx.rows.iter().any(|row| row.key == key)) { return Ok(false); }
        let mut secret = self.secret(key)?.ok_or(Error::Removed)?;
        if !edit(&mut secret) { return Ok(false); }
        self.write_secret(key, &secret)?;
        Ok(true)
    }

    pub fn activate(&self, previous: &LoginId, observed: &LoginId) -> Result<LoginId, Error> {
        let mut index = self.read()?.ok_or(Error::Removed)?;
        let i = index.rows.iter().position(|row| row.key == previous.key).ok_or(Error::Removed)?;
        let known = &index.rows[i];
        if !known.server.eq(&observed.server) || known.kind != observed.kind
            || (!known.accounts.is_empty() && !known.same_principal(observed)) { return Err(Error::Read); }
        let mut row = observed.clone();
        row.key.clone_from(&known.key);
        if index.rows.iter().any(|other| other.key != row.key && other.descriptor_eq(&row)) { return Err(Error::Read); }
        if *known != row || index.startup.as_deref() != Some(&row.key) {
            index.rows[i] = row.clone();
            index.startup = Some(row.key.clone());
            self.publish(&index)?;
        }
        Ok(row)
    }

    pub fn remove(&self, key: &str) -> Result<Vec<LoginId>, Error> {
        let mut index = self.migrate()?;
        let before = index.rows.len();
        index.rows.retain(|r| r.key != key);
        if index.rows.len() != before {
            if index.startup.as_deref() == Some(key) { index.startup = None; }
            index.pending_delete.push(key.to_owned());
            self.publish(&index)?;
            index = self.read()?.ok_or(Error::Read)?;
        }
        if index.pending_delete.iter().any(|pending| pending == key) { self.finish_delete(key)?; }
        Ok(index.rows)
    }

    fn delete_secret(&self, key: &str) -> Result<(), Error> {
        self.backend.remove(&Self::target(key));
        if self.backend.read_checked(&Self::target(key)).map_err(|_| Error::Read)?.is_some() { return Err(Error::Write); }
        Ok(())
    }

    fn finish_delete(&self, key: &str) -> Result<(), Error> {
        let mut index = self.read()?.ok_or(Error::Read)?;
        if !index.pending_delete.iter().any(|pending| pending == key) { return Ok(()); }
        self.delete_secret(key)?;
        index.pending_delete.retain(|pending| pending != key);
        self.publish(&index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::testkit::Fake;

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self { Self(std::env::temp_dir().join(format!("mdmail-login-index-{}", new_id()))) }
    }
    impl Drop for Temp {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    fn account(user: &str, server: &str, kind: &str) -> LoginId {
        LoginId::from_entry(&json!({"user":user,"server":server,"kind":kind,"accountIds":["account-1"]}))
    }

    #[test]
    fn login_identity_distinguishes_auth_kind_exact_unicode_case_server_and_path() {
        let b = Fake::default();
        let tmp = Temp::new();
        let store = Store::new(&b, "fixture", &tmp.0);
        let mut keys = Vec::new();
        for desc in [
            account("Éva", "HTTPS://MX.example.test/Jmap", "password"),
            account("Éva", "https://mx.example.test/Jmap", "oauth"),
            account("éva", "https://mx.example.test/Jmap", "password"),
            account("Éva", "https://other.example.test/Jmap", "password"),
            account("Éva", "https://mx.example.test/jmap", "password"),
        ] {
            keys.push(store.save(&desc, &json!({"pass":"fixture"})).unwrap().key);
        }
        let index = store.read().unwrap().unwrap();
        assert_eq!(index.rows.len(), 5);
        assert_eq!(keys.iter().collect::<std::collections::HashSet<_>>().len(), 5);
        assert_eq!(index.generation, 6);
        let row = store.save(&account("Éva", "https://mx.example.test/Jmap", "password"), &json!({"pass":"changed"})).unwrap();
        assert_eq!(row.key, keys[0]);
        assert_eq!(store.entry(&index.rows.iter().find(|r| r.key == keys[1]).unwrap()) .unwrap()["pass"], "fixture");
        assert!(!std::fs::read_to_string(&store.file).unwrap().contains("\"pass\""));
    }

    #[test]
    fn a_returned_identity_and_an_alias_have_separate_credentials_but_share_the_account() {
        let b = Fake::default();
        let tmp = Temp::new();
        let store = Store::new(&b, "fixture", &tmp.0);
        let host = "https://mx.example.test";
        let alice = store.save(&account("alice", host, "oauth"), &json!({"refresh":"alice"})).unwrap();
        let bob = store.save(&account("bob", host, "oauth"), &json!({"refresh":"bob"})).unwrap();
        assert_ne!(alice.key, bob.key);
        assert_eq!(store.entry(&alice).unwrap()["refresh"], "alice");
        let alias = store.save(&account("bob@example.test", host, "password"), &json!({"pass":"fixture"})).unwrap();
        assert!(bob.same_account(&alias, "account-1"));
        assert!(!bob.same_account(&account("bob", "https://other.example.test", "oauth"), "account-1"));
        assert!(store.remove(&bob.key).unwrap().iter().any(|row| bob.same_account(row, "account-1") && row.key == alias.key));
    }

    #[test]
    fn read_failure_cannot_fall_back_to_a_stale_legacy_list() {
        let b = Fake::default();
        let tmp = Temp::new();
        let store = Store::new(&b, "default", &tmp.0);
        let current = json!([{"user":"mail","server":"https://mx.example.test","kind":"password","pass":"current"}]);
        let legacy = json!([{"user":"mail","server":"https://mx.example.test","kind":"password","pass":"stale"},
                            {"user":"old","server":"https://mx.example.test","kind":"password","pass":"legacy"}]);
        b.new.borrow_mut().insert(secrets::target("default", "accounts"), current.to_string());
        b.old.borrow_mut().insert("accounts".into(), legacy.to_string());
        b.unreadable.set(Some("accounts"));
        assert_eq!(store.migrate().err(), Some(Error::Read));
        assert!(!store.file.exists());
        assert_eq!(b.new.borrow().len(), 1);
        b.unreadable.set(None);
        let index = store.migrate().unwrap();
        assert_eq!(index.rows.len(), 2);
        assert_eq!(store.entry(&index.rows[0]).unwrap()["pass"], "current");
        assert_eq!(b.old.borrow()["accounts"], legacy.to_string());
        assert_eq!(b.new.borrow()[&secrets::target("default", "accounts")], current.to_string());
    }

    #[cfg(windows)]
    #[test]
    fn failed_index_write_preserves_other_rows_and_secrets() {
        use std::os::windows::fs::OpenOptionsExt;
        let b = Fake::default();
        let tmp = Temp::new();
        let store = Store::new(&b, "fixture", &tmp.0);
        let first = store.save(&account("mail", "https://mx.example.test", "password"), &json!({"pass":"fixture"})).unwrap();
        let previous = std::fs::read(&store.file).unwrap();
        let secret_snapshot = b.new.borrow().clone();
        let locked = std::fs::OpenOptions::new().read(true).share_mode(3).open(&store.file).unwrap();
        assert_eq!(store.save(&account("mail", "https://other.example.test", "password"), &json!({"pass":"other"})), Err(Error::Write));
        assert_eq!(store.remove(&first.key), Err(Error::Write));
        drop(locked);
        assert_eq!(std::fs::read(&store.file).unwrap(), previous);
        assert_eq!(*b.new.borrow(), secret_snapshot);
    }

    #[test]
    fn a_late_refresh_or_password_update_cannot_resurrect_a_removed_id() {
        let b = Fake::default();
        let tmp = Temp::new();
        let store = Store::new(&b, "fixture", &tmp.0);
        let row = account("mail", "https://mx.example.test", "oauth");
        let old = store.save(&row, &json!({"refresh":"initial"})).unwrap();
        assert!(store.remove(&old.key).unwrap().is_empty());
        let new = store.save(&row, &json!({"refresh":"new login"})).unwrap();
        assert_ne!(old.key, new.key);
        assert!(!store.update(&old.key, |_| panic!("removed credential must not be changed")).unwrap());
        assert!(store.secret(&old.key).unwrap().is_none());
        assert_eq!(store.entry(&new).unwrap()["refresh"], "new login");
    }

    #[test]
    fn repaired_password_is_read_back_under_the_same_id() {
        let b = Fake::default();
        let tmp = Temp::new();
        let store = Store::new(&b, "fixture", &tmp.0);
        let descriptor = account("mail", "https://mx.example.test", "password");
        let row = store.save(&descriptor, &json!({"pass":""})).unwrap();
        assert!(!crate::restore::can_restore(&store.entry(&row).unwrap()));
        let saved = store.save(&descriptor, &json!({"pass":"repaired"})).unwrap();
        let reopened = store.read().unwrap().unwrap().rows.remove(0);
        assert_eq!(saved.key, row.key);
        assert_eq!(reopened.key, saved.key);
        assert!(crate::restore::can_restore(&store.entry(&reopened).unwrap()));
    }
}
