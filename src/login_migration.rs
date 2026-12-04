//! Move legacy data where its old key identifies one login. Ambiguous legacy drafts and
//! notes stay on disk and are never offered under a guessed identity.
use crate::{login_store, oauth::LoginId};
use serde_json::{Map, Value};
use std::{io, path::Path};

fn edit(path: &Path, edit: impl FnOnce(&mut Map<String, Value>) -> bool) -> io::Result<()> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut values: Map<String, Value> = serde_json::from_str(&text)?;
    if edit(&mut values) { crate::settings::write_file(path, &values)?; }
    Ok(())
}

fn move_key(map: &mut Map<String, Value>, from: &str, to: &str) -> bool {
    if from == to { return false; }
    let Some(old) = map.remove(from) else { return false; };
    let Some(current) = map.get_mut(to) else { map.insert(to.into(), old); return true; };
    match (current, old) {
        (Value::Array(current), Value::Array(old)) => {
            for value in old { if !current.contains(&value) { current.push(value); } }
        }
        (Value::Object(current), Value::Object(old)) => {
            for (key, value) in old { current.entry(key).or_insert(value); }
        }
        (Value::Number(current), Value::Number(old)) if old.as_i64() > current.as_i64() => *current = old,
        (_, old) => { map.insert(from.into(), old); return false; }
    }
    true
}

fn uniquely_owned(rows: &[LoginId], row: &LoginId, old: &str, key: impl Fn(&LoginId, &str) -> String) -> bool {
    !rows.iter().any(|other| other.key != row.key && other.names().any(|name| key(other, name) == old))
}

pub fn migrate_logins(dir: &Path, rows: &[LoginId]) -> io::Result<()> {
    migrate_drafts(dir, rows)?;
    for row in rows { migrate_keys(dir, rows, row)?; }
    Ok(())
}

fn migrate_drafts(dir: &Path, rows: &[LoginId]) -> io::Result<()> {
    let path = dir.join("recovery").join("drafts.json");
    let _guard = crate::recovery::lock_at(&path)?;
    let checked = dir.join("login-drafts-v4");
    let v3_cutoff = (!checked.is_file()).then(|| {
        let time = std::fs::metadata(dir.join("login-data-v3")).ok()?.modified().ok()?;
        i64::try_from(time.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis()).ok()
    }).flatten();
    edit(&path, |root| {
        let mut changed = false;
        for draft in root.get_mut("drafts").and_then(Value::as_array_mut).into_iter().flatten() {
            let Some(old) = draft["account"].as_str() else { continue; };
            if v3_cutoff.is_some_and(|cutoff| draft["at"].as_i64().is_some_and(|at| at <= cutoff))
                && draft["server"].as_str().is_none_or(str::is_empty) {
                if let Some(row) = rows.iter().find(|row| row.key == old) {
                    draft["account"] = Value::String(row.user.clone());
                    draft["user"] = Value::String(row.user.clone());
                    changed = true;
                    continue;
                }
            }
            if login_store::valid_id(old) { continue; }
            let user = draft["user"].as_str().filter(|s| !s.is_empty()).unwrap_or(old);
            // A username or the last active server is not proof of where a draft was written.
            let Some(server) = draft["server"].as_str().filter(|s| login_store::origin(s).is_some()) else { continue; };
            let mut candidates = rows.iter().filter(|row| row.names().any(|name| row.server == login_store::canonical_server(server) && name == user));
            if let Some(row) = candidates.next().filter(|_| candidates.next().is_none()) {
                if draft["user"].as_str().is_none_or(str::is_empty) { draft["user"] = Value::String(user.to_owned()); }
                draft["account"] = Value::String(row.key.clone());
                changed = true;
            }
        }
        changed
    })?;
    if v3_cutoff.is_some() { crate::settings::write_text(&checked, "1\n")?; }
    Ok(())
}

fn migrate_keys(dir: &Path, rows: &[LoginId], row: &LoginId) -> io::Result<()> {
    let reminders = dir.join(crate::reminders::STATE_FILE);
    for user in row.names().filter(|name| !name.is_empty()) {
        if uniquely_owned(rows, row, user, |_, name| name.to_owned()) {
            crate::settings::with_live(|settings| {
                if let Some(colors) = settings.prefs.get_mut("sharedCalendarColors").and_then(Value::as_object_mut) {
                    let prefix = format!("{user}|");
                    let keys: Vec<_> = colors.keys().filter(|k| k.starts_with(&prefix)).cloned().collect();
                    let mut changed = false;
                    for key in keys { changed |= move_key(colors, &key, &format!("{}|{}", row.key, &key[prefix.len()..])); }
                    if changed { settings.save(); }
                }
            });
        }
        let chat = |_: &LoginId, name: &str| crate::chat_file(name).to_lowercase();
        if uniquely_owned(rows, row, &chat(row, user), chat) {
            migrate_chat(&dir.join(crate::chat_file(user)), &dir.join(crate::chat_file(&row.key)))?;
        }
        let legacy_login = |row: &LoginId, name: &str| crate::assistant::logins::login_key(&row.server, name);
        let old = legacy_login(row, user);
        if uniquely_owned(rows, row, &old, legacy_login) {
            crate::assistant::memory::Store::directory(dir).migrate_account(&old, &row.key)?;
        }
        let owner = |r: &LoginId, name: &str| crate::reminders::owner_key(&r.server, name);
        let old = owner(row, user);
        if uniquely_owned(rows, row, &old, owner) {
            let _guard = crate::reminders::state_guard();
            edit(&reminders, |root| {
                let mut changed = false;
                for field in ["acked", "lastCheck"] {
                    if let Some(map) = root.get_mut(field).and_then(Value::as_object_mut) {
                        changed |= move_key(map, &old, &row.key);
                    }
                }
                if let Some(list) = root.get_mut("subscriptions").and_then(Value::as_array_mut) {
                    for entry in list.iter_mut().filter(|v| v["owner"] == old) {
                        entry["owner"] = Value::String(row.key.clone());
                        changed = true;
                    }
                }
                changed
            })?;
        }
    }
    Ok(())
}


fn migrate_file(from: &Path, to: &Path) -> io::Result<()> {
    if !from.exists() || to.exists() { return Ok(()); }
    std::fs::rename(from, to)
}

fn migrate_chat(from: &Path, to: &Path) -> io::Result<()> {
    if !from.exists() || from == to { return Ok(()); }
    if !to.exists() { return std::fs::rename(from, to); }
    let Some(old) = serde_json::from_str::<Vec<Value>>(&std::fs::read_to_string(from)?).ok() else { return Ok(()); };
    let Some(mut saved) = serde_json::from_str::<Vec<Value>>(&std::fs::read_to_string(to)?).ok() else { return Ok(()); };
    if !saved.ends_with(&old) {
        saved.extend(old);
        crate::settings::write_text(to, &serde_json::to_string(&saved)?)?;
    }
    std::fs::remove_file(from)
}

/// Account-ID keyed state can only be attributed once a server session supplies its IDs.
pub fn bind_session(c: &crate::jmap::Client) {
    let Some(id) = &c.login else { return; };
    let dir = crate::config_dir();
    let rows = crate::oauth::descriptors();
    let _ = migrate_keys(&dir, &rows, id);
    let _ = migrate_drafts(&dir, &rows);
    for account in &id.accounts {
        let next = login_store::account_scope(&id.server, account);
        let prior_scope = format!("account:{}\n{account}", id.server);
        if prior_scope != next {
            crate::settings::migrate_account_scope(&prior_scope, &next, None);
            crate::settings_sync::migrate_owner(&prior_scope, &next);
            let _ = crate::retention::migrate_scope(&prior_scope, &next);
        }
        for user in id.names() {
            let before = format!("{}\n{}\n{}", c.base, user, account);
            let preferred = crate::identities::account_key(user, &id.server);
            let can_move_preferred = account == &c.account && rows.iter()
                .filter(|other| other.names().any(|name| crate::identities::account_key(name, &other.server) == preferred))
                .all(|other| other.key == id.key || id.same_account(other, account));
            crate::settings::migrate_account_scope(&before, &next,
                can_move_preferred.then_some(preferred.as_str()));
            crate::settings_sync::migrate_owner(&before, &next);
            let _ = crate::retention::migrate_scope(&before, &next);
            let cache = dir.join("avatars");
            let _ = migrate_file(&cache.join(crate::avatars::account_scope(&before)),
                &cache.join(crate::avatars::account_scope(&c.key_for(account))));
        }
    }
}

#[test]
fn an_ambiguous_legacy_draft_is_kept_and_never_assigned_to_another_server() {
    let dir = std::env::temp_dir().join(format!("mdmail-recovery-index-{}", login_store::new_id()));
    let path = dir.join("recovery").join("drafts.json");
    let data = serde_json::json!({"drafts":[{"id":"ambiguous","account":"mail"},
        {"id":"unique-name-only","account":"single"},
        {"id":"specific","account":"single","server":"https://b.example.test"} ]});
    crate::settings::write_file(&path, data.as_object().unwrap()).unwrap();
    let row = |user, server| LoginId::from_entry(&serde_json::json!({"user":user,"server":server,"kind":"password"})).new();
    let a = row("mail", "https://a.example.test");
    let b = row("mail", "https://b.example.test");
    let only = row("single", "https://b.example.test");
    migrate_logins(&dir, &[a.clone(), b, only.clone()]).unwrap();
    migrate_logins(&dir, &[a, only.clone()]).unwrap();
    let data: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(data["drafts"][0]["account"], "mail");
    assert_eq!(data["drafts"][1]["account"], "single");
    assert_eq!(data["drafts"][2]["account"], only.key);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn principal_and_saved_username_both_contribute_to_migrated_account_data() {
    let dir = std::env::temp_dir().join(format!("mdmail-legacy-names-{}", login_store::new_id()));
    let row = LoginId::from_entry(&serde_json::json!({"user":"Principal","aliases":["mail@example.test"],
        "server":"https://example.test","kind":"password"})).new();
    let (one, two) = (crate::reminders::owner_key(&row.server, &row.user), crate::reminders::owner_key(&row.server, &row.aliases[0]));
    let old = serde_json::json!({"acked":{(one.clone()):{"a":10},(two.clone()):{"b":20}},
        "lastCheck":{(one):10,(two):20}});
    let path = dir.join(crate::reminders::STATE_FILE);
    crate::settings::write_file(&path, old.as_object().unwrap()).unwrap();
    let notes = crate::assistant::memory::Store::directory(&dir);
    for user in row.names() {
        notes.add(&crate::assistant::logins::login_key(&row.server, user), user).unwrap();
        let chat = serde_json::json!([{"u":user}]);
        crate::settings::write_text(&dir.join(crate::chat_file(user)), &chat.to_string()).unwrap();
    }
    migrate_keys(&dir, std::slice::from_ref(&row), &row).unwrap();
    assert_eq!(notes.notes(&row.key).unwrap(), [row.user.clone(), row.aliases[0].clone()]);
    let chat: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(crate::chat_file(&row.key))).unwrap()).unwrap();
    assert_eq!(chat, serde_json::json!([{"u":row.user},{"u":row.aliases[0]}]));
    let updated: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(updated["acked"][&row.key], serde_json::json!({"a":10,"b":20}));
    assert_eq!(updated["lastCheck"][&row.key], 20);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_draft_that_predates_the_round_three_guess_returns_to_older_recovery() {
    let dir = std::env::temp_dir().join(format!("mdmail-draft-provenance-{}", login_store::new_id()));
    let path = dir.join("recovery").join("drafts.json");
    let row = LoginId::from_entry(&serde_json::json!({"user":"mail","server":"https://example.test"})).new();
    let data = serde_json::json!({"drafts":[{"id":"guessed","account":row.key,"at":1},
        {"id":"newer","account":row.key,"at":i64::MAX}]});
    crate::settings::write_file(&path, data.as_object().unwrap()).unwrap();
    std::fs::write(dir.join("login-data-v3"), "1\n").unwrap();
    migrate_drafts(&dir, std::slice::from_ref(&row)).unwrap();
    assert_eq!(crate::recovery::read_at(&path).iter().map(|e| e.account.as_str()).collect::<Vec<_>>(), ["mail", row.key.as_str()]);
    assert!(dir.join("login-drafts-v4").is_file());
    let _ = std::fs::remove_dir_all(dir);
}
