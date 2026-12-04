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
    if from == to || map.contains_key(to) { return false; }
    let Some(value) = map.remove(from) else { return false; };
    map.insert(to.into(), value);
    true
}

fn uniquely_owned(rows: &[LoginId], row: &LoginId, old_key: impl Fn(&LoginId) -> String) -> bool {
    let target = old_key(row);
    rows.iter().filter(|r| old_key(r) == target).count() == 1
}

pub fn migrate_logins(dir: &Path, rows: &[LoginId]) -> io::Result<()> {
    let marker = dir.join("login-data-v3");
    if marker.is_file() { return Ok(()); }
    let draft_path = dir.join("recovery").join("drafts.json");
    let reminders = dir.join(crate::reminders::STATE_FILE);
    for row in rows.iter().filter(|r| !r.user.is_empty()) {
        if uniquely_owned(rows, row, |r| r.user.clone()) {
            edit(&draft_path, |root| {
                let mut changed = false;
                if let Some(drafts) = root.get_mut("drafts").and_then(Value::as_array_mut) {
                    for draft in drafts {
                        if draft["account"] == row.user {
                            draft["account"] = Value::String(row.key.clone());
                            changed = true;
                        }
                    }
                }
                changed
            })?;
            crate::settings::with_live(|settings| {
                if let Some(colors) = settings.prefs.get_mut("sharedCalendarColors").and_then(Value::as_object_mut) {
                    let prefix = format!("{}|", row.user);
                    let keys: Vec<_> = colors.keys().filter(|k| k.starts_with(&prefix)).cloned().collect();
                    let mut changed = false;
                    for key in keys { changed |= move_key(colors, &key, &format!("{}|{}", row.key, &key[prefix.len()..])); }
                    if changed { settings.save(); }
                }
            });
        }
        if uniquely_owned(rows, row, |r| crate::chat_file(&r.user).to_lowercase()) {
            migrate_file(&dir.join(crate::chat_file(&row.user)), &dir.join(crate::chat_file(&row.key)))?;
        }
        let legacy_login = |r: &LoginId| crate::assistant::logins::login_key(&r.server, &r.user);
        if uniquely_owned(rows, row, legacy_login) {
            let old = legacy_login(row);
            edit(&dir.join("ai-memory.json"), |map| move_key(map, &old, &row.key))?;
        }
        let owner = |r: &LoginId| crate::reminders::owner_key(&r.server, &r.user);
        if uniquely_owned(rows, row, owner) {
            let old = owner(row);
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
    std::fs::write(marker, b"1\n")
}

fn migrate_file(from: &Path, to: &Path) -> io::Result<()> {
    if !from.exists() || to.exists() { return Ok(()); }
    std::fs::rename(from, to)
}

/// Account-ID keyed state can only be attributed once a server session supplies its IDs.
pub fn bind_session(c: &crate::jmap::Client) {
    let Some(id) = &c.login else { return; };
    let dir = crate::config_dir();
    let rows = crate::oauth::descriptors();
    for account in &id.accounts {
        let next = login_store::account_scope(&id.server, account);
        for user in [&c.username, &id.user] {
            let before = format!("{}\n{}\n{}", c.base, user, account);
            let preferred = crate::identities::account_key(user, &id.server);
            let can_move_preferred = account == &c.account && rows.iter()
                .filter(|other| crate::identities::account_key(&other.user, &other.server) == preferred)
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
    let data = serde_json::json!({"drafts":[{"id":"ambiguous","account":"mail"},{"id":"specific","account":"single"}]});
    crate::settings::write_file(&path, data.as_object().unwrap()).unwrap();
    let row = |user, server| LoginId::from_entry(&serde_json::json!({"user":user,"server":server,"kind":"password"})).new();
    let a = row("mail", "https://a.example.test");
    let b = row("mail", "https://b.example.test");
    let only = row("single", "https://b.example.test");
    migrate_logins(&dir, &[a.clone(), b, only.clone()]).unwrap();
    migrate_logins(&dir, &[a, only.clone()]).unwrap();
    let data: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(data["drafts"][0]["account"], "mail");
    assert_eq!(data["drafts"][1]["account"], only.key);
    let _ = std::fs::remove_dir_all(dir);
}
