//! Plan all legacy data changes against one checked inventory. The keystore generation
//! commits the plan, so a failed or interrupted first migration can restore the original files.
use crate::{login_store, oauth::LoginId};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{collections::BTreeMap, io, path::{Component, Path}};

const STAGING: &str = "login-data-staging.json";
const ARCHIVE: &str = "legacy-unassigned.json";

#[derive(Default, Serialize, Deserialize)]
pub struct Plan {
    namespace: String,
    edits: BTreeMap<String, Edit>,
}

#[derive(Serialize, Deserialize)]
struct Edit {
    before: Option<String>,
    after: Option<String>,
    #[serde(default)]
    rollback_only: bool,
}

fn invalid() -> io::Error { io::Error::other("Legacy account data could not be verified.") }

fn read(dir: &Path, name: &str) -> io::Result<Option<String>> {
    match std::fs::read_to_string(dir.join(name)) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn object(text: Option<&str>) -> io::Result<Map<String, Value>> {
    text.map(serde_json::from_str).transpose().map(|v| v.unwrap_or_default()).map_err(Into::into)
}

fn write(dir: &Path, name: &str, text: Option<&str>) -> io::Result<()> {
    if !allowed(name) { return Err(invalid()); }
    let path = dir.join(name);
    if let Some(text) = text { crate::settings::write_text(&path, text) }
    else { crate::signout::remove_any(&path) }
}

fn allowed(name: &str) -> bool {
    let path = Path::new(name);
    path.components().all(|part| matches!(part, Component::Normal(_)))
        && (matches!(name, STAGING | ARCHIVE | "login-index.json" | "prefs.json" | "ai-memory.json"
            | "settings-sync.json" | "recovery/drafts.json" | "retention/consent.json" | crate::reminders::STATE_FILE)
            || name.strip_prefix("retention/").and_then(|name| name.strip_suffix(".json"))
                .is_some_and(|hash| hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            || (path.components().count() == 1 && name.starts_with("chat") && name.ends_with(".json")))
}

impl Plan {
    fn change(&mut self, name: &str, before: Option<String>, after: Option<String>) {
        if before != after { self.edits.insert(name.into(), Edit { before, after, rollback_only: false }); }
    }

    fn json(&mut self, name: &str, before: Option<String>, old: &Map<String, Value>, new: &Map<String, Value>) {
        if old != new { self.change(name, before, Some(Value::Object(new.clone()).to_string())); }
    }

    pub fn stage(&self, dir: &Path, namespace: &str) -> io::Result<()> {
        let bytes = serde_json::to_string(&json!({"namespace":namespace,"edits":self.edits}))?;
        write(dir, STAGING, Some(&bytes))
    }

    pub fn apply(&self, dir: &Path) -> io::Result<()> {
        for (name, edit) in &self.edits {
            if read(dir, name)? != edit.before { return Err(invalid()); }
        }
        for (name, edit) in &self.edits {
            if !edit.rollback_only { write(dir, name, edit.after.as_deref())?; }
        }
        Ok(())
    }
}

pub fn recover(dir: &Path, namespace: &str, committed: bool) -> io::Result<()> {
    let Some(raw) = read(dir, STAGING)? else { return Ok(()); };
    let plan: Plan = serde_json::from_str(&raw)?;
    if plan.namespace != namespace || plan.edits.keys().any(|key| !allowed(key) || key == STAGING) { return Err(invalid()); }
    if !committed {
        for (name, edit) in plan.edits.iter().rev() {
            let current = read(dir, name)?;
            let staged_index = edit.rollback_only && current.as_deref().and_then(|s| serde_json::from_str::<Value>(s).ok())
                .is_some_and(|v| v["namespace"] == namespace);
            if current != edit.before && (current == edit.after || staged_index) { write(dir, name, edit.before.as_deref())?; }
        }
    }
    write(dir, STAGING, None)
}

fn folded(name: &str) -> String {
    use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};
    name.nfkd().filter(|&c| !is_combining_mark(c)).flat_map(char::to_lowercase).collect()
}

fn unique<'a>(rows: &'a [LoginId], user: &str, server: Option<&str>) -> Option<&'a LoginId> {
    let target = folded(user);
    let mut possible = rows.iter().filter(|row| row.names().any(|name| folded(name) == target)
        && server.is_none_or(|server| row.server.is_empty() || row.server == login_store::canonical_server(server)));
    let first = possible.next()?;
    if possible.next().is_some() || first.conflict || first.server.is_empty() { return None; }
    Some(first)
}

fn note(archive: &mut Map<String, Value>, category: &str, key: &str, value: Value) {
    let records = archive.entry(category).or_insert_with(|| json!([])).as_array_mut();
    if let Some(records) = records {
        let item = json!({"source": key, "data": value});
        if !records.contains(&item) { records.push(item); }
    }
}

fn union(a: &mut Value, b: Value) {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            for (key, value) in b {
                match a.entry(key) {
                    serde_json::map::Entry::Vacant(entry) => { entry.insert(value); }
                    serde_json::map::Entry::Occupied(mut entry) => union(entry.get_mut(), value),
                }
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            for value in b { if !a.contains(&value) { a.push(value); } }
        }
        (Value::Number(a), Value::Number(b)) if b.as_i64() > a.as_i64() => *a = b,
        _ => {}
    }
}

fn merge_pending(current: &mut Value, incoming: Value) {
    // Different main-format login names can resolve to the same JMAP account. Keep the
    // newest pending edit and its merge base for each setting independently.
    let Some(dirty) = incoming["dirty"].as_object() else { return; };
    for (key, stamp) in dirty {
        let Some(stamp) = stamp.as_i64() else { continue; };
        if current["dirty"][key].as_i64().is_some_and(|old| old >= stamp) { continue; }
        current["dirty"][key] = json!(stamp);
        current["values"][key] = incoming["values"][key].clone();
        if let Some(base) = incoming["common"].get(key) { current["common"][key] = base.clone(); }
        else if let Some(common) = current["common"].as_object_mut() { common.remove(key); }
    }
}

fn move_entries(map: &mut Map<String, Value>, category: &str, archive: &mut Map<String, Value>,
                assign: impl Fn(&str) -> Option<String>) {
    for (old, value) in std::mem::take(map) {
        if let Some(new) = assign(&old) {
            match map.entry(new) {
                serde_json::map::Entry::Vacant(entry) => { entry.insert(value); }
                serde_json::map::Entry::Occupied(mut entry) => {
                    if category == "Offline settings edits" { merge_pending(entry.get_mut(), value); }
                    else { union(entry.get_mut(), value); }
                }
            }
        } else {
            note(archive, category, &old, value);
        }
    }
}

fn owner_key(rows: &[LoginId], old: &str, previous_ids: bool, archived: &Map<String, Value>) -> Option<String> {
    if let Some(rest) = old.strip_prefix("account:") {
        let (server, account) = rest.split_once('\n')?;
        // Older versions keyed this by origin. It is only attributable if exactly one
        // configured session URL at that origin could have written it.
        let servers: std::collections::BTreeSet<_> = rows.iter().filter(|row|
            login_store::origin(&row.server) == login_store::origin(server)).map(|row| row.server.as_str()).collect();
        let matches_path = |s: &str| login_store::canonical_server(s) == login_store::canonical_server(server);
        let server = if server != login_store::origin(server).as_deref().unwrap_or("")
            && servers.iter().any(|s| matches_path(s)) { server }
            else if servers.len() == 1 { *servers.first()? } else { return None; };
        return Some(login_store::account_scope(server, account));
    }
    let mut parts = old.split('\n');
    let (server, user, account) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || account.is_empty() { return None; }
    if previous_ids && rows.iter().any(|r| r.key == server) { return Some(old.into()); }
    // An older, already archived source stays unassigned even after a login was removed.
    if archived.values().filter_map(Value::as_array).flatten().any(|v| v["source"] == old) { return None; }
    let row = unique(rows, user, Some(server))?;
    Some(login_store::account_scope(&row.server, account))
}

fn scopes(rows: &[LoginId], sync: &Map<String, Value>) -> Vec<String> {
    let mut keys: Vec<String> = sync.get("owner").and_then(Value::as_str).map(str::to_owned).into_iter().collect();
    keys.extend(sync.get("pending").and_then(Value::as_object).into_iter().flatten().map(|(key, _)| key.clone()));
    for row in rows {
        for id in &row.accounts {
            keys.push(login_store::account_scope(&row.server, id));
            if let Some(origin) = login_store::origin(&row.server) { keys.push(format!("account:{origin}\n{id}")); }
            keys.extend(row.names().map(|name| format!("{}\n{name}\n{id}", row.server)));
        }
    }
    keys.sort();
    keys.dedup();
    keys
}

fn read_json_map(dir: &Path, name: &str) -> io::Result<(Option<String>, Map<String, Value>)> {
    let before = read(dir, name)?;
    let data = object(before.as_deref())?;
    Ok((before, data))
}

pub fn prepare(dir: &Path, rows: &[LoginId], previous_ids: bool) -> io::Result<Plan> {
    let mut plan = Plan::default();
    let prior_index = read(dir, "login-index.json")?;
    plan.edits.insert("login-index.json".into(), Edit { before: prior_index, after: None, rollback_only: true });
    let (archive_raw, original_archive) = read_json_map(dir, ARCHIVE)?;
    let mut archive = original_archive.clone();

    let prefs_name = "prefs.json";
    let (prefs_raw, original_prefs) = read_json_map(dir, prefs_name)?;
    let reminders_name = crate::reminders::STATE_FILE;
    let (reminders_raw, original_reminders) = read_json_map(dir, reminders_name)?;
    let notes_name = "ai-memory.json";
    let (notes_raw, original_notes) = read_json_map(dir, notes_name)?;
    let sync_name = "settings-sync.json";
    let (sync_raw, original_sync) = read_json_map(dir, sync_name)?;
    let draft_name = "recovery/drafts.json";
    let (draft_raw, original_drafts) = read_json_map(dir, draft_name)?;

    let known = |id: &str| previous_ids && rows.iter().any(|row| row.key == id);
    let scopes = scopes(rows, &original_sync);
    let resolve_scope = |old_hash: &str| {
        let found = scopes.iter().find(|scope| crate::retention::account_id(scope) == old_hash)?;
        owner_key(rows, found, previous_ids, &original_archive)
    };
    let consent_name = "retention/consent.json";
    let (consent_raw, original_consent) = read_json_map(dir, consent_name)?;
    let mut consent = original_consent.clone();
    if consent.values().any(|v| !v.is_i64()) { return Err(invalid()); }
    move_entries(&mut consent, "Retention consent", &mut archive, |key| {
        let (old, role) = key.split_once('|')?;
        Some(crate::retention::consent_key(&resolve_scope(old)?, role))
    });
    plan.json(consent_name, consent_raw, &original_consent, &consent);
    match std::fs::read_dir(dir.join("retention")) {
        Ok(files) => for file in files {
            let file = file?;
            let Some(name) = file.file_name().into_string().ok() else { continue; };
            let source = format!("retention/{name}");
            if source == consent_name || !allowed(&source) { continue; }
            let (before, ledger) = read_json_map(dir, &source)?;
            let old_hash = name.trim_end_matches(".json");
            if let Some(key) = resolve_scope(old_hash) {
                let target = format!("retention/{}.json", crate::retention::account_id(&key));
                if target == source { continue; }
                if read(dir, &target)?.is_none() && !plan.edits.contains_key(&target) {
                    plan.change(&target, None, before.clone());
                    plan.change(&source, before, None);
                    continue;
                }
            }
            note(&mut archive, "Retention history", old_hash, json!(ledger));
            plan.change(&source, before, None);
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut prefs = original_prefs.clone();
    if let Some(value) = prefs.get_mut("sharedCalendarColors") {
        let colors = value.as_object_mut().ok_or_else(invalid)?;
        move_entries(colors, "Calendar colors", &mut archive, |key| {
            let (user, calendar) = key.split_once('|')?;
            if known(user) { return Some(key.into()); }
            Some(format!("{}|{calendar}", unique(rows, user, None)?.key))
        });
    }
    for field in crate::folders::APPEARANCE_KEYS {
        if let Some(value) = prefs.get_mut(field) {
            let maps = value.as_object_mut().ok_or_else(invalid)?;
            move_entries(maps, field, &mut archive, |key| {
                let raw = key.strip_prefix("account:").unwrap_or(key);
                let new = resolve_scope(raw)?;
                Some(format!("account:{}", crate::retention::account_id(&new)))
            });
        }
    }
    if let Some(value) = prefs.get_mut(crate::folders::KEY_PINNED) {
        let pins = value.as_array_mut().ok_or_else(invalid)?;
        for pin in std::mem::take(pins) {
            let key = pin.as_str().ok_or_else(invalid)?;
            if let Some((old, mailbox)) = key.rsplit_once('/') {
                if let Some(scope) = owner_key(rows, &old.replace('|', "\n"), previous_ids, &original_archive) {
                    let new = json!(crate::folders::pin_key(&scope, mailbox));
                    if !pins.contains(&new) { pins.push(new); }
                    continue;
                }
            }
            note(&mut archive, "Pinned folders", key, pin.clone());
        }
    }
    if let Some(value) = prefs.get_mut(crate::identities::KEY_PREFERRED) {
        move_entries(value.as_object_mut().ok_or_else(invalid)?, "Default senders", &mut archive, |key| {
            if key.starts_with("account:") { return owner_key(rows, key, previous_ids, &original_archive); }
            let matched = rows.iter().find_map(|row| row.names().find(|name| crate::identities::account_key(name, &row.server) == key)
                .and_then(|name| unique(rows, name, Some(&row.server))))?;
            let mut candidates = scopes.iter().filter_map(|old| {
                let (base, rest) = old.split_once('\n')?;
                let (user, id) = rest.split_once('\n')?;
                let matched = unique(rows, user, Some(base)).filter(|row| row.key == matched.key)?;
                Some(login_store::account_scope(&matched.server, id))
            }).collect::<Vec<_>>();
            candidates.sort();
            candidates.dedup();
            if candidates.len() == 1 { candidates.pop() } else { None }
        });
    }
    plan.json(prefs_name, prefs_raw, &original_prefs, &prefs);

    let old_owner = |owner: &str| {
        if known(owner) { return Some(owner.into()); }
        let (base, user) = owner.rsplit_once('|')?;
        let candidates: Vec<_> = rows.iter().filter(|row| row.names().any(|name| folded(name) == folded(user))
            && (row.server.is_empty() || row.server.eq_ignore_ascii_case(base))).collect();
        match candidates.as_slice() {
            [row] if !row.conflict && !row.server.is_empty() => Some(row.key.clone()),
            _ => None,
        }
    };
    let mut reminders = original_reminders.clone();
    for field in ["acked", "lastCheck"] {
        if let Some(value) = reminders.get_mut(field) {
            move_entries(value.as_object_mut().ok_or_else(invalid)?, field, &mut archive, old_owner);
        }
    }
    if let Some(value) = reminders.get_mut("subscriptions") {
        let list = value.as_array_mut().ok_or_else(invalid)?;
        for mut subscription in std::mem::take(list) {
            let owner = subscription["owner"].as_str().ok_or_else(invalid)?;
            if let Some(id) = old_owner(owner) {
                subscription["owner"] = json!(id);
                if !list.contains(&subscription) { list.push(subscription); }
            } else {
                note(&mut archive, "Reminder subscriptions", owner, subscription.clone());
            }
        }
    }
    plan.json(reminders_name, reminders_raw, &original_reminders, &reminders);

    let mut notes = original_notes.clone();
    for data in notes.values() {
        if !data.as_array().is_some_and(|a| a.iter().all(Value::is_string)) { return Err(invalid()); }
    }
    move_entries(&mut notes, "Assistant notes", &mut archive, |key| {
        if known(key) { return Some(key.into()); }
        let matches: Vec<_> = rows.iter().filter(|row| row.names().any(|name|
            crate::assistant::logins::login_key(&row.server, name) == key)).collect();
        let [owner] = matches.as_slice() else { return None; };
        let user = owner.names().find(|name| crate::assistant::logins::login_key(&owner.server, name) == key)?;
        unique(rows, user, Some(&owner.server)).map(|row| row.key.clone())
    });
    plan.json(notes_name, notes_raw, &original_notes, &notes);

    let mut sync = original_sync.clone();
    if let Some(value) = sync.get_mut("pending") {
        let pending = value.as_object_mut().ok_or_else(invalid)?;
        for state in pending.values() {
            if !state.is_object() || !state["dirty"].is_object() || !state["values"].is_object()
                || !(state["common"].is_null() || state["common"].is_object()) { return Err(invalid()); }
        }
        move_entries(pending, "Offline settings edits", &mut archive,
            |key| owner_key(rows, key, previous_ids, &original_archive));
    }
    if let Some(owner) = sync.get("owner").and_then(Value::as_str).map(str::to_owned) {
        if let Some(new) = owner_key(rows, &owner, previous_ids, &original_archive) { sync.insert("owner".into(), json!(new)); }
        else {
            let state = json!({"dirty":sync.get("dirty"), "base":sync.get("base"), "common":sync.get("common")});
            note(&mut archive, "Offline settings owner", &owner, state);
            sync.insert("owner".into(), Value::Null);
            sync.insert("dirty".into(), json!({}));
            sync.insert("blocked".into(), json!(true));
        }
    }
    plan.json(sync_name, sync_raw, &original_sync, &sync);

    let mut drafts = original_drafts.clone();
    if draft_raw.is_some() {
        let entries = drafts.get_mut("drafts").and_then(Value::as_array_mut).ok_or_else(invalid)?;
        let v3 = std::fs::metadata(dir.join("login-data-v3")).ok().and_then(|m| m.modified().ok())
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|time| i64::try_from(time.as_millis()).ok());
        let already_reviewed = dir.join("login-drafts-v4").is_file();
        for draft in entries {
            let account = draft["account"].as_str().ok_or_else(invalid)?.to_owned();
            if !draft["id"].is_string() { return Err(invalid()); }
            let source_user = draft["user"].as_str().filter(|s| !s.is_empty()).unwrap_or(&account).to_owned();
            let server = draft["server"].as_str().filter(|s| login_store::origin(s).is_some()).map(str::to_owned);
            let guessed = !already_reviewed && server.is_none()
                && v3.is_some_and(|cutoff| draft["at"].as_i64().is_some_and(|at| at <= cutoff));
            if known(&account) && !guessed {
                draft["loginBound"] = json!(true);
            } else if let Some(row) = server.as_ref().and_then(|server| unique(rows, &source_user, Some(server))) {
                draft["account"] = json!(row.key);
                draft["user"] = json!(source_user);
                draft["loginBound"] = json!(true);
            } else {
                draft["loginBound"] = json!(false);
            }
        }
    }
    plan.json(draft_name, draft_raw, &original_drafts, &drafts);

    let mut chats = BTreeMap::new();
    match std::fs::read_dir(dir) {
        Ok(files) => for file in files {
            let file = file?;
            let Some(name) = file.file_name().into_string().ok() else { continue; };
            if !name.starts_with("chat") || !name.ends_with(".json") { continue; }
            let raw = read(dir, &name)?.ok_or_else(invalid)?;
            let parsed: Vec<Value> = serde_json::from_str(&raw)?;
            chats.insert(name, (raw, parsed));
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut assigned: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let chat_label = |file: &str| folded(file);
    for (name, (raw, messages)) in &chats {
        if rows.iter().any(|row| known(&row.key) && crate::chat_file(&row.key) == *name) { continue; }
        let mut candidates = rows.iter().filter(|row| row.names().any(|username|
            chat_label(&crate::chat_file(username)) == chat_label(name)));
        let owner = candidates.next().filter(|_| candidates.next().is_none()).filter(|row| !row.conflict && !row.server.is_empty());
        if let Some(owner) = owner {
            assigned.entry(crate::chat_file(&owner.key)).or_default().extend(messages.clone());
        } else {
            note(&mut archive, "Chats", name, json!(messages));
        }
        plan.change(name, Some(raw.clone()), None);
    }
    for (name, messages) in assigned {
        let before = chats.get(&name).map(|(raw, _)| raw.clone());
        let mut after = chats.get(&name).map(|(_, old)| old.clone()).unwrap_or_default();
        after.extend(messages);
        plan.change(&name, before, Some(json!(after).to_string()));
    }

    plan.json(ARCHIVE, archive_raw, &original_archive, &archive);
    Ok(plan)
}

pub fn unassigned() -> Option<Value> {
    let path = crate::config_dir().join(ARCHIVE);
    let data: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    data.as_object().is_some_and(|map| !map.is_empty()).then_some(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(std::path::PathBuf);
    impl Temp {
        fn new() -> Self { Self(std::env::temp_dir().join(format!("mdmail-legacy-data-{}", login_store::new_id()))) }
        fn put(&self, name: &str, value: Value) { crate::settings::write_text(&self.0.join(name), &value.to_string()).unwrap(); }
        fn get(&self, name: &str) -> Value { serde_json::from_str(&read(&self.0, name).unwrap().unwrap()).unwrap() }
    }
    impl Drop for Temp {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    fn login(user: &str, server: &str) -> LoginId {
        LoginId::from_entry(&json!({"kind":"password","user":user,"server":server})).new()
    }

    #[test]
    fn ambiguous_case_and_accent_variants_are_archived_once_even_after_an_account_goes_away() {
        let dir = Temp::new();
        let base = "https://mx.test/path";
        let one = login("Éva", base);
        let two = login("eva", base);
        let old = crate::reminders::owner_key(base, "éva");
        dir.put("chat-éva.json", json!([{"u":"fixture"}]));
        dir.put("prefs.json", json!({"sharedCalendarColors":{"Éva|calendar":"violet"}}));
        dir.put(crate::reminders::STATE_FILE, json!({"subscriptions":[{"owner":old,"id":"one"}]}));
        let plan = prepare(&dir.0, &[one.clone(), two], false).unwrap();
        plan.apply(&dir.0).unwrap();
        let archive = dir.get(ARCHIVE);
        assert_eq!(archive["Chats"][0]["data"][0]["u"], "fixture");
        assert_eq!(archive["Calendar colors"][0]["data"], "violet");
        assert_eq!(archive["Reminder subscriptions"][0]["data"]["id"], "one");
        prepare(&dir.0, &[one.clone()], true).unwrap().apply(&dir.0).unwrap();
        assert_eq!(dir.get(ARCHIVE), archive);
        assert!(!dir.0.join(crate::chat_file(&one.key)).exists());
        assert_eq!(dir.get(crate::reminders::STATE_FILE)["subscriptions"], json!([]));
    }

    #[test]
    fn migrates_offline_sync_edits_for_inactive_main_format_owners_too() {
        let dir = Temp::new();
        let base = "https://mx.test/path";
        let mut alice = login("alice", base);
        alice.aliases.push("a@example.test".into());
        let bob = login("bob", base);
        let a = format!("{base}\nalice\na1");
        let b = format!("{base}\nbob\nb1");
        let alias = format!("{base}\na@example.test\na1");
        dir.put("settings-sync.json", json!({"owner":a,"pending":{
            (a):{"values":{"showPreview":false},"dirty":{"showPreview":12}},
            (alias):{"values":{"showPreview":true,"showAvatar":false},"dirty":{"showPreview":56,"showAvatar":2}},
            (b):{"values":{"showPreview":true},"dirty":{"showPreview":34}}
        }}));
        prepare(&dir.0, &[alice, bob], false).unwrap().apply(&dir.0).unwrap();
        let now = dir.get("settings-sync.json");
        assert_eq!(now["owner"], login_store::account_scope(base, "a1"));
        let alice = &now["pending"][login_store::account_scope(base, "a1")];
        assert_eq!(alice["dirty"]["showPreview"], 56);
        assert_eq!(alice["values"]["showAvatar"], false);
        assert_eq!(now["pending"][login_store::account_scope(base, "b1")]["values"]["showPreview"], true);
        assert_eq!(now["pending"].as_object().unwrap().len(), 2);
    }

    #[test]
    fn retention_consent_and_history_follow_an_unambiguous_legacy_owner() {
        let dir = Temp::new();
        let base = "https://mx.test/path";
        let login = login("alice", base);
        let old = format!("{base}\nalice\na1");
        let new = login_store::account_scope(base, "a1");
        let ledger = json!({"lastLook":24});
        dir.put("settings-sync.json", json!({"owner":old}));
        dir.put("retention/consent.json", json!({(crate::retention::consent_key(&old, "trash")):30}));
        dir.put(&format!("retention/{}.json", crate::retention::account_id(&old)), ledger.clone());
        prepare(&dir.0, &[login], false).unwrap().apply(&dir.0).unwrap();
        assert_eq!(dir.get("retention/consent.json"), json!({(crate::retention::consent_key(&new, "trash")):30}));
        assert_eq!(dir.get(&format!("retention/{}.json", crate::retention::account_id(&new))), ledger);
    }

    #[test]
    fn recovery_rolls_back_the_prepared_disk_batch_when_the_index_did_not_commit() {
        let dir = Temp::new();
        let original = json!([{"u":"fixture"}]);
        dir.put("chat-other.json", original.clone());
        let plan = prepare(&dir.0, &[], false).unwrap();
        plan.stage(&dir.0, "fixture-scope").unwrap();
        plan.apply(&dir.0).unwrap();
        assert!(!dir.0.join("chat-other.json").exists());
        recover(&dir.0, "fixture-scope", false).unwrap();
        assert_eq!(dir.get("chat-other.json"), original);
        assert!(!dir.0.join(ARCHIVE).exists());
        assert!(!dir.0.join(STAGING).exists());
    }
}
