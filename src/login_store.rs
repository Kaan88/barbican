//! The profile-local login index. Credential mutations are serialized by OAuth's profile lock.
use crate::secrets::{self, Backend};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginId {
    #[serde(rename = "loginId")]
    pub key: String,
    pub user: String,
    pub server: String,
    pub kind: String,
    #[serde(default, rename = "accountIds")]
    pub accounts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub conflict: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sign_again: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_source: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub legacy_unbound: bool,
}

impl LoginId {
    pub fn from_entry(v: &Value) -> Self {
        let field = |name: &str| v[name].as_str().unwrap_or("").to_owned();
        let mut accounts: Vec<String> = v["accountIds"].as_array().into_iter().flatten()
            .filter_map(|id| id.as_str().map(str::to_owned)).collect();
        accounts.sort();
        accounts.dedup();
        Self { key: field("loginId"), user: field("user"), server: canonical_server(&field("server")),
            kind: field("kind"), accounts, aliases: serde_json::from_value(v["aliases"].clone()).unwrap_or_default(),
            conflict: v["conflict"] == true, sign_again: v["signAgain"] == true,
            legacy_source: v["legacySource"].as_str().map(str::to_owned), legacy_unbound: v["legacyUnbound"] == true }
    }

    pub fn new(mut self) -> Self {
        self.key = new_id();
        self
    }

    pub fn descriptor_eq(&self, other: &Self) -> bool {
        self.user == other.user && self.kind == other.kind
            && origin(&self.server).zip(origin(&other.server)).map_or(self.server == other.server, |(a, b)| a == b)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.user.as_str()).chain(self.aliases.iter().map(String::as_str))
    }

    pub fn same_account(&self, other: &Self, account: &str) -> bool {
        origin(&self.server).zip(origin(&other.server)).is_some_and(|(a, b)| a == b)
            && other.accounts.iter().any(|a| a == account)
    }

    pub fn matches(&self, user: &str, server: &str) -> bool {
        self.user == user && self.server == canonical_server(server)
    }

    fn value(&self) -> Value {
        json!(self)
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

pub fn valid_id(id: &str) -> bool {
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
    format!("account:{}\n{}", origin(server).unwrap_or_else(|| canonical_server(server)), account)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error { Read, Write, Removed }

#[derive(Clone, Default)]
pub struct Index {
    generation: u64,
    pub startup: Option<String>,
    pub rows: Vec<LoginId>,
    pending_delete: Vec<LoginId>,
}

impl Index {
    pub fn fully_removed(&self) -> bool { self.rows.is_empty() && self.pending_delete.is_empty() }

    fn data(&self) -> Value {
        json!({"version":4, "generation":self.generation, "startup":self.startup,
            "logins":self.rows, "pendingDelete":self.pending_delete})
    }

    fn digest(&self) -> String {
        use sha2::Digest;
        format!("{:x}", sha2::Sha256::digest(self.data().to_string().as_bytes()))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Marker {
    generation: u64,
    digest: Option<String>,
    head: Option<String>,
    startup: Option<String>,
    pending: Option<String>,
    #[serde(default)]
    applying: bool,
    // The old head is the end of the committed transaction's backup chain.
    release: Option<(String, Option<String>)>,
}

#[derive(Clone, Serialize, Deserialize)]
enum Change {
    Put(LoginId),
    Remove(LoginId),
    Clean(String),
}

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    previous: Option<String>,
    change: Change,
    undo: Option<bool>,
}

impl Change {
    fn apply(&self, index: &mut Index) {
        match self {
            Self::Put(row) => {
                if let Some(existing) = index.rows.iter_mut().find(|r| r.key == row.key) {
                    *existing = row.clone();
                } else {
                    index.rows.insert(0, row.clone());
                }
            }
            Self::Remove(row) => {
                index.rows.retain(|r| r.key != row.key);
                index.pending_delete.push(row.clone());
            }
            Self::Clean(key) => index.pending_delete.retain(|r| &r.key != key),
        }
    }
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

    fn marker_target(&self) -> String { secrets::target(self.profile, "login-migrated") }

    fn record_target(&self, key: &str) -> String {
        secrets::target(self.profile, &format!("login-history/{key}"))
    }

    fn undo_target(&self, key: &str) -> String {
        secrets::target(self.profile, &format!("login-undo/{key}"))
    }

    fn raw(&self, target: &str) -> Result<Option<String>, Error> {
        self.backend.read_checked(target).map_err(|_| Error::Read)
    }

    fn decode<T: serde::de::DeserializeOwned>(&self, target: &str) -> Result<Option<T>, Error> {
        self.raw(target)?.map(|s| serde_json::from_str(&s).map_err(|_| Error::Read)).transpose()
    }

    fn write_raw(&self, target: &str, text: &str) -> Result<(), Error> {
        if !self.backend.write(target, text) && !self.backend.write(target, text) { return Err(Error::Write); }
        if self.raw(target)?.as_deref() != Some(text) { return Err(Error::Write); }
        Ok(())
    }

    fn write<T: Serialize>(&self, target: &str, data: &T) -> Result<(), Error> {
        self.write_raw(target, &serde_json::to_string(data).map_err(|_| Error::Write)?)
    }

    fn erase(&self, target: &str) -> Result<(), Error> {
        self.backend.remove(target);
        if self.raw(target)?.is_some() { return Err(Error::Write); }
        Ok(())
    }

    fn read_disk(&self) -> Result<Option<Index>, Error> {
        let text = match std::fs::read_to_string(&self.file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(Error::Read),
        };
        let data: Value = serde_json::from_str(&text).map_err(|_| Error::Read)?;
        let rows: Vec<LoginId> = if data["version"] == 4 {
            serde_json::from_value(data["logins"].clone()).map_err(|_| Error::Read)?
        } else {
            data["logins"].as_array().ok_or(Error::Read)?.iter().map(LoginId::from_entry).collect()
        };
        let mut keys = std::collections::HashSet::new();
        if rows.iter().any(|row| !valid_id(&row.key) || !keys.insert(&row.key)) { return Err(Error::Read); }
        let pending_delete: Vec<LoginId> = if data["version"] == 4 {
            serde_json::from_value(data["pendingDelete"].clone()).map_err(|_| Error::Read)?
        } else {
            // Round 3's index only recorded IDs. Complete credential removal without guessing a scope.
            data["pendingDelete"].as_array().ok_or(Error::Read)?.iter().map(|v| {
                LoginId::from_entry(&json!({"loginId":v}))
            }).collect()
        };
        if pending_delete.iter().any(|row| !valid_id(&row.key) || !keys.insert(&row.key)) { return Err(Error::Read); }
        let startup = serde_json::from_value::<Option<String>>(data["startup"].clone()).map_err(|_| Error::Read)?;
        if startup.as_ref().is_some_and(|id| !rows.iter().any(|row| &row.key == id)) { return Err(Error::Read); }
        Ok(Some(Index { generation: data["generation"].as_u64().ok_or(Error::Read)?, startup, rows, pending_delete }))
    }

    pub fn read(&self) -> Result<Option<Index>, Error> {
        let Some(marker): Option<Marker> = self.decode(&self.marker_target())? else { return Ok(None); };
        if marker.pending.is_some() || marker.generation == 0 { return Err(Error::Read); }
        let index = self.read_disk()?.ok_or(Error::Read)?;
        if index.generation != marker.generation || index.startup != marker.startup
            || marker.digest.as_deref() != Some(&index.digest()) { return Err(Error::Read); }
        Ok(Some(index))
    }

    fn publish(&self, index: &Index) -> Result<(), Error> {
        crate::settings::write_file(&self.file, index.data().as_object().unwrap()).map_err(|_| Error::Write)
    }

    fn credential(v: &Value) -> Value {
        let mut secret = serde_json::Map::new();
        for key in ["pass", "refresh", "endpoint", "client", "authUser"] {
            if let Some(value) = v.get(key) { secret.insert(key.into(), value.clone()); }
        }
        Value::Object(secret)
    }

    fn bound(row: &LoginId, credential: &Value) -> Value {
        json!({"descriptor":{"loginId":row.key, "user":row.user, "server":row.server, "kind":row.kind},
            "credential":credential})
    }

    fn verified_secret(&self, row: &LoginId) -> Result<Option<Value>, Error> {
        let Some(v): Option<Value> = self.decode(&Self::target(&row.key))? else { return Ok(None); };
        let descriptor = LoginId::from_entry(&v["descriptor"]);
        if descriptor.key != row.key || !descriptor.descriptor_eq(row) || descriptor.server != row.server
            || !v["credential"].is_object() { return Err(Error::Read); }
        Ok(Some(Self::credential(&v["credential"])))
    }

    pub fn entry(&self, row: &LoginId) -> Result<Value, Error> {
        let mut entry = row.value();
        if !row.conflict {
            if let Some(secret) = self.verified_secret(row)? {
                for (key, value) in secret.as_object().unwrap() { entry[key] = value.clone(); }
            }
        }
        Ok(entry)
    }

    fn legacy(&self, name: &str) -> Result<[Option<Value>; 2], Error> {
        let new = self.raw(&secrets::target(self.profile, name))?;
        let old = if crate::profile::is_default(self.profile) {
            self.backend.read_legacy_checked(name).map_err(|_| Error::Read)?
        } else { None };
        let parse = |text: Option<String>| text.map(|text| serde_json::from_str(&text).map_err(|_| Error::Read)).transpose();
        Ok([parse(new)?, parse(old)?])
    }

    fn record_chain(&self, head: Option<&str>, stop: Option<&str>) -> Result<Vec<(String, Record)>, Error> {
        let mut next = head.map(str::to_owned);
        let mut seen = std::collections::HashSet::new();
        let mut records = Vec::new();
        while next.as_deref() != stop {
            let key = next.filter(|key| valid_id(key) && seen.insert(key.clone())).ok_or(Error::Read)?;
            let record = self.read_record(&key)?;
            let id = match &record.change { Change::Put(row) | Change::Remove(row) => &row.key, Change::Clean(id) => id };
            if !valid_id(id) { return Err(Error::Read); }
            next = record.previous.clone();
            records.push((key, record));
        }
        Ok(records)
    }

    // Credential Manager limits each blob to 2,560 bytes. A shared mailbox grant can make
    // a descriptor larger than that, so big non-secret history records use separate parts.
    fn write_record(&self, key: &str, record: &Record) -> Result<(), Error> {
        const PART_BYTES: usize = 2400;
        let target = self.record_target(key);
        let text = serde_json::to_string(record).map_err(|_| Error::Write)?;
        if text.len() <= PART_BYTES { return self.write_raw(&target, &text); }
        let mut parts = 0;
        let mut remaining = text.as_str();
        while !remaining.is_empty() {
            let end = remaining.floor_char_boundary(PART_BYTES.min(remaining.len()));
            self.write_raw(&format!("{target}/{parts}"), &remaining[..end])?;
            remaining = &remaining[end..];
            parts += 1;
            if parts >= 1024 { return Err(Error::Write); }
        }
        self.write(&target, &json!({"parts":parts}))
    }

    fn read_record(&self, key: &str) -> Result<Record, Error> {
        let target = self.record_target(key);
        let mut value: Value = self.decode(&target)?.ok_or(Error::Read)?;
        if let Some(parts) = value["parts"].as_u64() {
            if !(1..1024).contains(&parts) { return Err(Error::Read); }
            let mut text = String::new();
            for part in 0..parts { text.push_str(&self.raw(&format!("{target}/{part}"))?.ok_or(Error::Read)?); }
            value = serde_json::from_str(&text).map_err(|_| Error::Read)?;
        }
        serde_json::from_value(value).map_err(|_| Error::Read)
    }

    fn replay(&self, marker: &Marker) -> Result<Index, Error> {
        let records = self.record_chain(marker.head.as_deref(), None)?;
        let mut index = Index { generation: marker.generation, startup: marker.startup.clone(), ..Index::default() };
        for (_, record) in records.into_iter().rev() { record.change.apply(&mut index); }
        if index.startup.as_ref().is_some_and(|key| !index.rows.iter().any(|row| &row.key == key)) { return Err(Error::Read); }
        Ok(index)
    }

    fn rebuild(&self, marker: &Marker) -> Result<Index, Error> {
        let index = self.replay(marker)?;
        if marker.digest.as_deref() != Some(&index.digest()) { return Err(Error::Read); }
        self.publish(&index)?;
        Ok(index)
    }

    fn restore_undo(&self, marker: &Marker) -> Result<(), Error> {
        for (key, record) in self.record_chain(marker.pending.as_deref(), marker.head.as_deref())? {
            let (Change::Put(row), Some(had_old)) = (record.change, record.undo) else { continue; };
            let target = Self::target(&row.key);
            if had_old {
                let old = self.raw(&self.undo_target(&key))?.ok_or(Error::Read)?;
                self.write_raw(&target, &old)?;
            } else {
                self.erase(&target)?;
            }
        }
        Ok(())
    }

    fn release_undo(&self, marker: &mut Marker) -> Result<(), Error> {
        let Some((head, stop)) = &marker.release else { return Ok(()); };
        for (key, record) in self.record_chain(Some(head), stop.as_deref())? {
            if record.undo == Some(true) { self.erase(&self.undo_target(&key))?; }
        }
        marker.release = None;
        self.write(&self.marker_target(), marker)
    }

    fn recover(&self, marker: &mut Marker) -> Result<(), Error> {
        if let Some(head) = marker.pending.clone() {
            if marker.applying { self.restore_undo(marker)?; }
            // The first import may have published an index before the keystore commit failed.
            if marker.generation != 0 { self.rebuild(marker)?; }
            marker.release = Some((head, marker.head.clone()));
            marker.pending = None;
            marker.applying = false;
            self.write(&self.marker_target(), marker)?;
        }
        self.release_undo(marker)
    }

    /// Prepare the identity record and an optional keystore-only undo copy, then commit
    /// the generation. A crash or failed index publication restores the old credential.
    fn transact(&self, mut marker: Marker, mut index: Index, startup: Option<String>,
                changes: Vec<(Change, Option<Value>)>) -> Result<Index, Error> {
        let mut head = marker.head.clone();
        let mut writes = Vec::new();
        let mut backups = Vec::new();
        for (change, secret) in changes {
            let key = new_id();
            let mut undo = None;
            if let (Change::Put(row), Some(value)) = (&change, secret) {
                let target = Self::target(&row.key);
                let old = self.raw(&target)?;
                undo = Some(old.is_some());
                if let Some(old) = old { backups.push((self.undo_target(&key), old)); }
                writes.push((target, (!value.is_null()).then(|| Self::bound(row, &value))));
            }
            change.apply(&mut index);
            self.write_record(&key, &Record { previous: head, change, undo })?;
            head = Some(key);
        }
        index.generation = marker.generation.checked_add(1).ok_or(Error::Write)?;
        index.startup = startup;
        let old_head = marker.head.clone();
        let mut prepared = marker.clone();
        if head != old_head {
            prepared.pending.clone_from(&head);
            self.write(&self.marker_target(), &prepared)?;
        } else if marker.generation == 0 {
            self.write(&self.marker_target(), &prepared)?;
        }
        let result = backups.iter().try_for_each(|(target, old)| self.write_raw(target, old)).and_then(|_| {
            if !writes.is_empty() {
                prepared.applying = true;
                self.write(&self.marker_target(), &prepared)?;
            }
            Ok(())
        }).and_then(|_| writes.iter().try_for_each(|(target, payload)| match payload {
            Some(payload) => self.write(target, payload),
            None => self.erase(target),
        }))
            .and_then(|_| self.publish(&index));
        if let Err(error) = result {
            // Even if the index itself is locked, roll back the secret immediately.
            if prepared.pending.is_some() && (!prepared.applying || self.restore_undo(&prepared).is_ok()) {
                prepared.release = head.map(|key| (key, old_head));
                prepared.pending = None;
                prepared.applying = false;
                if self.write(&self.marker_target(), &prepared).is_ok() { let _ = self.release_undo(&mut prepared); }
            }
            return Err(error);
        }
        marker.generation = index.generation;
        marker.digest = Some(index.digest());
        marker.startup.clone_from(&index.startup);
        marker.head = head.clone();
        marker.release = head.filter(|key| Some(key) != old_head.as_ref()).map(|key| (key, old_head));
        if let Err(error) = self.write(&self.marker_target(), &marker) {
            // A write that succeeded but could not be read back is resolved by the next checked read.
            if let Ok(Some(mut current)) = self.decode(&self.marker_target()) {
                let _ = self.recover(&mut current);
            }
            return Err(error);
        }
        let _ = self.release_undo(&mut marker);
        Ok(index)
    }

    /// A checked keystore marker supersedes the disk index and all legacy lists.
    pub fn migrate(&self) -> Result<Index, Error> {
        let marker_target = self.marker_target();
        let existing: Option<Marker> = self.decode(&marker_target)?;
        let mut marker = existing.clone().unwrap_or_default();
        self.recover(&mut marker)?;
        if marker.generation > 0 {
            return match self.read() {
                Ok(Some(index)) => Ok(index),
                _ => self.rebuild(&marker),
            };
        }
        let disk = if existing.is_none() { self.read_disk()? } else { None };
        if let Some(disk) = disk {
            // Round 3 did not bind credential blobs to identities. Keep its UUIDs and recovery
            // data, and require authenticated repair of any blob with no verifiable descriptor.
            if std::fs::read_to_string(&self.file).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok())
                .is_some_and(|v| v["version"] == 4) { return Err(Error::Read); }
            let adopted = disk.rows.into_iter().rev().map(|mut row| {
                row.legacy_unbound = true;
                Change::Put(row)
            });
            for change in adopted.chain(disk.pending_delete.into_iter().map(Change::Remove)) {
                let key = new_id();
                self.write_record(&key, &Record { previous: marker.head.take(), change, undo: None })?;
                marker.head = Some(key);
            }
            marker.generation = disk.generation.checked_add(1).ok_or(Error::Write)?;
            marker.startup = disk.startup;
            marker.digest = Some(self.replay(&marker)?.digest());
            self.write(&self.marker_target(), &marker)?;
            return self.rebuild(&marker);
        }
        self.import_legacy(marker)
    }

    fn import_legacy(&self, marker: Marker) -> Result<Index, Error> {
        let [current, legacy] = self.legacy("accounts")?;
        let [session, legacy_session] = self.legacy("session")?;
        let mut entries = Vec::new();
        let mut startup = None;
        for (session, list) in [(session, current), (legacy_session, legacy)] {
            if let Some(session) = session {
                if !session.is_object() { return Err(Error::Read); }
                let first = startup.is_none();
                let id = Self::import_entry(session, "Previous startup sign-in", &mut entries)?;
                if first { startup = Some(id); }
            }
            if let Some(list) = list {
                for v in list.as_array().ok_or(Error::Read)? { Self::import_entry(v.clone(), "Previous account list", &mut entries)?; }
            }
        }
        let mut changes = Vec::new();
        for (mut row, payload) in entries.iter().cloned().rev() {
            row.conflict = entries.iter().any(|(other, _)| other.key != row.key && other.descriptor_eq(&row));
            if !row.conflict { row.legacy_source = None; }
            changes.push((Change::Put(row), Some(payload)));
        }
        self.transact(marker, Index::default(), startup, changes)
    }

    fn import_entry(entry: Value, source: &str, entries: &mut Vec<(LoginId, Value)>) -> Result<String, Error> {
        if !entry.is_object() { return Err(Error::Read); }
        let mut row = LoginId::from_entry(&entry).new();
        let secret = Self::credential(&entry);
        if let Some((old, _)) = entries.iter().find(|(old, payload)| old.descriptor_eq(&row) && *payload == secret) {
            return Ok(old.key.clone());
        }
        row.legacy_source = Some(source.into());
        let key = row.key.clone();
        entries.push((row, secret));
        Ok(key)
    }

    fn committed(&self) -> Result<(Marker, Index), Error> {
        let index = self.migrate()?;
        let mut marker = self.decode(&self.marker_target())?.ok_or(Error::Read)?;
        self.recover(&mut marker)?;
        Ok((marker, index))
    }

    pub fn save(&self, descriptor: &LoginId, entry: &Value) -> Result<LoginId, Error> {
        let (marker, index) = self.committed()?;
        let previously_named = |row: &LoginId| {
            row.kind == descriptor.kind && (row.accounts.is_empty() || (row.legacy_unbound && row.kind == "password"
                && descriptor.accounts.iter().any(|account| row.accounts.contains(account))))
                && descriptor.names().any(|name| row.user == name && (row.server.is_empty()
                    || origin(&row.server).zip(origin(&descriptor.server)).is_some_and(|(a, b)| a == b)))
        };
        let selected = if descriptor.key.is_empty() {
            let mut exact = index.rows.iter().filter(|row| row.descriptor_eq(descriptor) && !row.conflict);
            let selected = exact.next().or_else(|| {
                let mut legacy = index.rows.iter().filter(|row| !row.conflict && previously_named(row));
                legacy.next().filter(|_| legacy.next().is_none())
            });
            if selected.is_none() && index.rows.iter().any(|row| row.conflict && row.descriptor_eq(descriptor)) {
                return Err(Error::Read);
            }
            selected
        } else {
            let row = index.rows.iter().find(|row| row.key == descriptor.key).ok_or(Error::Removed)?;
            if !row.descriptor_eq(descriptor) && !previously_named(row) {
                let mut actual = descriptor.clone();
                actual.key.clear();
                return self.save(&actual, entry);
            }
            Some(row)
        };
        let mut row = descriptor.clone();
        if let Some(old) = selected {
            row.key.clone_from(&old.key);
            for name in old.names() {
                if name != row.user && !row.aliases.iter().any(|alias| alias == name) { row.aliases.push(name.into()); }
            }
        } else {
            row = row.new();
        }
        row.conflict = false;
        row.legacy_source = None;
        row.legacy_unbound = false;
        row.sign_again = false;
        let secret = Self::credential(entry);
        let remember = crate::restore::can_restore(&Self::combined(&row, &secret));
        row.sign_again = !remember;
        let secret = if remember { secret } else { Value::Null };
        self.transact(marker, index, remember.then(|| row.key.clone()), vec![(Change::Put(row.clone()), Some(secret))])?;
        Ok(row)
    }

    fn combined(row: &LoginId, secret: &Value) -> Value {
        let mut entry = row.value();
        for (key, value) in secret.as_object().unwrap() { entry[key] = value.clone(); }
        entry
    }

    pub fn update(&self, key: &str, edit: impl FnOnce(&mut Value) -> bool) -> Result<bool, Error> {
        let index = self.read()?.ok_or(Error::Read)?;
        let Some(row) = index.rows.iter().find(|row| row.key == key && !row.conflict) else { return Ok(false); };
        let old = self.verified_secret(row)?.ok_or(Error::Removed)?;
        let mut secret = old.clone();
        if !edit(&mut secret) { return Ok(false); }
        // Refresh updates only the payload, so the published descriptor and generation stay valid.
        let target = Self::target(key);
        if let Err(e) = self.write(&target, &Self::bound(row, &secret)) {
            let _ = self.write(&target, &Self::bound(row, &old));
            return Err(e);
        }
        Ok(true)
    }

    pub fn activate(&self, previous: &LoginId, observed: &LoginId, startup: bool) -> Result<LoginId, Error> {
        if !crate::restore::valid_username(&observed.user) { return Err(Error::Read); }
        let (marker, index) = self.committed()?;
        let known = index.rows.iter().find(|row| row.key == previous.key && !row.conflict).ok_or(Error::Removed)?;
        if !known.descriptor_eq(previous) { return Err(Error::Read); }
        let secret = self.verified_secret(known)?.ok_or(Error::Read)?;
        let mut row = observed.clone();
        row.key.clone_from(&known.key);
        if !known.descriptor_eq(observed) {
            let same_origin = origin(&known.server).zip(origin(&observed.server)).is_some_and(|(a, b)| a == b);
            let same_oauth_identity = known.kind != "oauth" || known.user.is_empty();
            if !same_origin || known.kind != observed.kind || !known.accounts.is_empty() || !same_oauth_identity { return Err(Error::Read); }
            if index.rows.iter().any(|other| other.key != row.key && other.descriptor_eq(&row)) { return Err(Error::Read); }
        }
        for name in known.names() {
            if name != row.user && !row.aliases.iter().any(|alias| alias == name) { row.aliases.push(name.into()); }
        }
        let next_startup = if startup { Some(row.key.clone()) } else { index.startup.clone() };
        if *known != row || index.startup != next_startup {
            let rebind = (known.user != row.user || known.server != row.server).then_some(secret);
            self.transact(marker, index, next_startup, vec![(Change::Put(row.clone()), rebind)])?;
        }
        Ok(row)
    }

    pub fn remove(&self, key: &str) -> Result<Vec<LoginId>, Error> {
        let (marker, mut index) = self.committed()?;
        if let Some(row) = index.rows.iter().find(|row| row.key == key).cloned() {
            let startup = index.startup.clone().filter(|id| id != key);
            index = self.transact(marker, index, startup, vec![(Change::Remove(row), None)])?;
        }
        if index.pending_delete.iter().any(|r| r.key == key) { self.erase(&Self::target(key))?; }
        Ok(index.rows)
    }

    pub fn pending(&self) -> Result<Vec<LoginId>, Error> {
        Ok(self.migrate()?.pending_delete)
    }

    pub fn finish_delete(&self, key: &str, cleanup: impl FnOnce(&LoginId, &[LoginId]) -> bool) -> Result<(), Error> {
        let (marker, index) = self.committed()?;
        let Some(row) = index.pending_delete.iter().find(|r| r.key == key) else { return Ok(()); };
        self.erase(&Self::target(key))?;
        if !cleanup(row, &index.rows) { return Err(Error::Write); }
        let startup = index.startup.clone();
        self.transact(marker, index, startup, vec![(Change::Clean(key.into()), None)])?;
        Ok(())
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

    fn oauth(refresh: &str) -> Value {
        json!({"refresh":refresh,"endpoint":"https://mx.example.test/token","client":"fixture"})
    }

    #[test]
    fn login_identity_distinguishes_auth_kind_exact_unicode_case_and_origin() {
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
            let credential = if desc.kind == "oauth" { oauth("fixture") } else { json!({"pass":"fixture"}) };
            keys.push(store.save(&desc, &credential).unwrap().key);
        }
        let index = store.read().unwrap().unwrap();
        assert_eq!(index.rows.len(), 4);
        assert_eq!(keys[0], keys[4]);
        assert_eq!(index.generation, 6);
        let row = store.save(&account("Éva", "https://mx.example.test/Jmap", "password"), &json!({"pass":"changed"})).unwrap();
        assert_eq!(row.key, keys[0]);
        assert_eq!(store.entry(index.rows.iter().find(|r| r.key == keys[1]).unwrap()).unwrap()["refresh"], "fixture");
        assert!(!std::fs::read_to_string(&store.file).unwrap().contains("\"pass\""));
    }

    #[test]
    fn a_returned_identity_and_an_alias_have_separate_credentials_but_share_the_account() {
        let b = Fake::default();
        let tmp = Temp::new();
        let store = Store::new(&b, "fixture", &tmp.0);
        let host = "https://mx.example.test";
        let alice = store.save(&account("alice", host, "oauth"), &oauth("alice")).unwrap();
        let bob = store.save(&account("bob", host, "oauth"), &oauth("bob")).unwrap();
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
        let legacy = json!([{"user":"old","server":"https://mx.example.test","kind":"password","pass":"legacy"}]);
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
        let original = store.raw(&Store::target(&first.key)).unwrap();
        let locked = std::fs::OpenOptions::new().read(true).share_mode(3).open(&store.file).unwrap();
        assert_eq!(store.save(&account("mail", "https://other.example.test", "password"), &json!({"pass":"other"})), Err(Error::Write));
        assert_eq!(store.remove(&first.key), Err(Error::Write));
        drop(locked);
        assert_eq!(std::fs::read(&store.file).unwrap(), previous);
        assert_eq!(store.raw(&Store::target(&first.key)).unwrap(), original);
        assert_eq!(b.new.borrow().keys().filter(|k| k.starts_with("mdmail/login/")).count(), 1);
        assert_eq!(store.read().unwrap().unwrap().rows, vec![first]);
    }

    #[test]
    fn a_late_refresh_or_password_update_cannot_resurrect_a_removed_id() {
        let b = Fake::default();
        let tmp = Temp::new();
        let store = Store::new(&b, "fixture", &tmp.0);
        let row = account("mail", "https://mx.example.test", "oauth");
        let old = store.save(&row, &oauth("initial")).unwrap();
        assert!(store.remove(&old.key).unwrap().is_empty());
        let new = store.save(&row, &oauth("new login")).unwrap();
        assert_ne!(old.key, new.key);
        assert!(!store.update(&old.key, |_| panic!("removed credential must not be changed")).unwrap());
        assert!(store.verified_secret(&old).unwrap().is_none());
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

    #[test]
    fn a_swapped_payload_never_restores_for_the_index_identity() {
        let b = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&b, "fixture", &dir.0);
        let alice = store.save(&account("alice", "https://a.test", "password"), &json!({"pass":"a"})).unwrap();
        let bob = store.save(&account("bob", "https://b.test", "password"), &json!({"pass":"b"})).unwrap();
        let bad = store.raw(&Store::target(&bob.key)).unwrap().unwrap();
        b.write(&Store::target(&alice.key), &bad);
        assert_eq!(store.entry(&alice), Err(Error::Read));
        assert!(!crate::restore::can_restore(&alice.value()));
        let mut mismatched = Store::bound(&alice, &json!({"pass":"a"}));
        mismatched["descriptor"]["server"] = json!("https://wrong.test");
        b.write(&Store::target(&alice.key), &mismatched.to_string());
        assert_eq!(store.entry(&alice), Err(Error::Read));
        assert_eq!(store.entry(&bob).unwrap()["pass"], "b");
    }

    #[test]
    fn committed_history_rebuilds_lost_and_damaged_indexes_and_keeps_tombstones() {
        let b = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&b, "fixture", &dir.0);
        let legacy = json!([{"user":"removed","server":"https://a.test","kind":"password","pass":"old"}]);
        b.write(&secrets::target("fixture", "accounts"), &legacy.to_string());
        let removed = store.migrate().unwrap().rows.remove(0);
        let kept = store.save(&account("kept", "https://b.test", "password"), &json!({"pass":"new"})).unwrap();
        store.remove(&removed.key).unwrap();
        // A restart can replay local cleanup even after the credential itself is gone.
        std::fs::remove_file(&store.file).unwrap();
        b.unreadable.set(Some("accounts"));
        let rebuilt = store.migrate().unwrap();
        assert_eq!(rebuilt.rows, vec![kept.clone()]);
        assert_eq!(rebuilt.pending_delete, vec![removed.clone()]);
        assert_eq!(store.finish_delete(&removed.key, |row, remaining| {
            assert_eq!(row, &removed);
            assert_eq!(remaining, std::slice::from_ref(&kept));
            false
        }), Err(Error::Write));
        assert_eq!(store.pending().unwrap(), vec![removed.clone()]);
        store.finish_delete(&removed.key, |_, _| true).unwrap();
        std::fs::write(&store.file, b"broken").unwrap();
        let rebuilt = store.migrate().unwrap();
        assert_eq!(rebuilt.rows, vec![kept.clone()]);
        assert!(rebuilt.pending_delete.is_empty());
        assert_eq!(store.entry(&kept).unwrap()["pass"], "new");
        assert!(store.verified_secret(&removed).unwrap().is_none());
        let mut modified = rebuilt.data();
        modified["logins"][0]["user"] = json!("changed");
        crate::settings::write_file(&store.file, modified.as_object().unwrap()).unwrap();
        assert_eq!(store.read().err(), Some(Error::Read));
        assert_eq!(store.migrate().unwrap().rows, vec![kept]);
    }

    #[test]
    fn migration_keeps_conflicting_startup_and_list_credentials_for_explicit_repair() {
        let b = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&b, "fixture", &dir.0);
        let one = json!({"user":"mail","server":"https://mx.test","kind":"password","pass":"startup"});
        let mut two = one.clone();
        two["pass"] = json!("list");
        b.write(&secrets::target("fixture", "session"), &one.to_string());
        b.write(&secrets::target("fixture", "accounts"), &json!([two.clone()]).to_string());
        let index = store.migrate().unwrap();
        assert_eq!(index.rows.len(), 2);
        assert!(index.rows.iter().all(|row| row.conflict && !crate::restore::can_restore(&store.entry(row).unwrap())));
        assert_eq!(store.verified_secret(&index.rows[0]).unwrap().unwrap()["pass"], "startup");
        assert_eq!(store.verified_secret(&index.rows[1]).unwrap().unwrap()["pass"], "list");
        let repaired = store.save(&index.rows[1], &two).unwrap();
        assert_eq!(repaired.key, index.rows[1].key);
        assert!(!repaired.conflict);
        assert_eq!(store.read().unwrap().unwrap().rows[0], index.rows[0]);
    }

    #[cfg(windows)]
    #[test]
    fn a_failed_existing_index_write_rolls_back_with_or_without_an_old_credential() {
        use std::os::windows::fs::OpenOptionsExt;
        for entry in [json!({}), json!({"pass":"old"})] {
            let b = Fake::default();
            let dir = Temp::new();
            let store = Store::new(&b, "fixture", &dir.0);
            let row = store.save(&account("mail", "https://mx.test", "password"), &entry).unwrap();
            let before = store.raw(&Store::target(&row.key)).unwrap();
            let locked = std::fs::OpenOptions::new().read(true).share_mode(3).open(&store.file).unwrap();
            assert_eq!(store.save(&row, &json!({"pass":"new"})), Err(Error::Write));
            assert_eq!(store.raw(&Store::target(&row.key)).unwrap(), before);
            drop(locked);
            assert_eq!(store.read().unwrap().unwrap().rows, vec![row]);
        }
    }

    #[test]
    fn an_unremembered_login_keeps_its_uuid_through_new_mailbox_grants_and_index_rebuild() {
        let b = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&b, "fixture", &dir.0);
        let mut desc = account("mail", "https://mx.test", "password");
        let id = store.save(&desc, &json!({})).unwrap();
        assert!(id.sign_again);
        assert!(store.verified_secret(&id).unwrap().is_none());
        desc.accounts.push("shared".into());
        std::fs::remove_file(&store.file).unwrap();
        let saved = store.save(&desc, &json!({"pass":"fixture"})).unwrap();
        assert_eq!(saved.key, id.key);
        assert_eq!(saved.accounts, desc.accounts);
        assert!(crate::restore::can_restore(&store.entry(&saved).unwrap()));
    }

    #[test]
    fn a_long_shared_account_list_survives_keystore_blob_limits_and_index_loss() {
        let b = Fake::default();
        let dir = Temp::new();
        let store = Store::new(&b, "fixture", &dir.0);
        let mut desc = account("mail", "https://mx.test", "password");
        desc.accounts = (0..180).map(|n| format!("shared-account-{n:03}-測試")).collect();
        let saved = store.save(&desc, &json!({"pass":"fixture"})).unwrap();
        assert!(b.new.borrow().values().all(|v| v.len() < 2560));
        std::fs::remove_file(&store.file).unwrap();
        assert_eq!(store.migrate().unwrap().rows, vec![saved]);
    }
}
