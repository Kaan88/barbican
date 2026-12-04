//! Draft recovery: the text of a draft the server does not hold yet, kept on this machine so a
//! crash or a forced sign-in cannot take it.
//!
//! While a draft (the open composer, or a parked one, `parked`) holds content that is not on the
//! server, it is written to `<profile config>/recovery/drafts.json` (inside the profile's own
//! folder, never outside it): the recipients, subject, text, identity, threading ids and the
//! blob ids of attachments that finished uploading. Once the server holds it (a save landed, it
//! was sent or discarded) its entry goes. On the next start the window offers what is left for the
//! signed-in account: restored as parked drafts (saved to the server at once), or discarded. An
//! explicit sign-out forgets the account's entries. Nothing of a draft is ever logged.
//!
//! The file is written whole or not at all (`settings::write_file`).

use crate::jmap::{Attachment, Outgoing};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// One recovered draft.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// This machine's name for it (`new_id`), the same for its whole life (parked, resumed).
    pub id: String,
    /// The login it belongs to (only that account is offered it).
    pub account: String,
    pub login_bound: bool,
    pub source_server: String,
    pub source_user: String,
    /// "Reply", "New message", ... and the message it answers (empty for a new one).
    pub title: String,
    pub of: String,
    /// The sending identity's address and its place in the identity list, and a typed sender.
    pub from: String,
    pub from_index: usize,
    /// The identity's server id (two identities may share one address).
    pub from_id: String,
    pub from_override: Option<(String, String)>,
    pub sub_address: Option<String>,
    pub read_receipt: bool,
    pub keywords: Vec<String>,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    pub draft_signature: Option<(usize, usize)>,
    // None means a legacy entry or malformed metadata. It cannot replace a server draft.
    pub inline: Option<Vec<(String, String, String, String, usize)>>,
    pub in_reply_to: Vec<String>,
    pub references: Vec<String>,
    pub answering: Option<String>,
    pub forwarding: bool,
    /// (blob id, name, type, size) of the attachments already uploaded.
    pub attachments: Vec<(String, String, String, usize)>,
    pub draft_id: Option<String>,
    pub draft_account: Option<String>,
    pub priority: i8,
    pub classification: Option<crate::classification::Label>,
    /// When it was written (Unix ms).
    pub at: i64,
    /// The answered message's attachments could not be copied in (`Composer::missing`): why.
    pub missing: Option<String>,
}

impl Entry {
    /// The entry for a draft that would go out as `o`.
    pub fn from_outgoing(id: &str, account: &str, title: &str, of: &str, from_index: usize, o: &Outgoing) -> Entry {
        Entry {
            id: id.into(), account: account.into(), login_bound: crate::login_store::valid_id(account),
            source_server: String::new(), source_user: String::new(), title: title.into(), of: of.into(),
            from: o.from.clone(), from_index, from_id: o.identity_id.clone().unwrap_or_default(), from_override: o.from_override.clone(),
            sub_address: o.sub_address.clone(), read_receipt: o.read_receipt, keywords: o.keywords.clone(),
            to: o.to.clone(), cc: o.cc.clone(), bcc: o.bcc.clone(), subject: o.subject.clone(), text: o.text.clone(),
            html: o.html.clone(),
            draft_signature: o.draft_signature,
            inline: Some(o.inline.iter().map(|(cid, part)| {
                (cid.clone(), part.blob_id.clone(), part.name.clone(), part.mime.clone(), part.size)
            }).collect()),
            in_reply_to: o.in_reply_to.clone(), references: o.references.clone(), answering: o.answering.clone(), forwarding: o.forwarding,
            attachments: o.attachments.iter().map(|a| (a.blob_id.clone(), a.name.clone(), a.mime.clone(), a.size)).collect(),
            draft_id: o.replaces_draft.clone(), draft_account: o.mail_account.clone(), priority: o.priority, classification: o.classification,
            at: chrono::Utc::now().timestamp_millis(),
            missing: o.missing_attachments.clone(),
        }
    }

    pub fn with_source(mut self, login: Option<&crate::oauth::LoginId>) -> Entry {
        if let Some(login) = login {
            self.source_server.clone_from(&login.server);
            self.source_user.clone_from(&login.user);
        }
        self
    }

    pub fn source_label(&self) -> String {
        let user = if !self.source_user.is_empty() { &self.source_user }
            else if !self.account.is_empty() { &self.account } else { "Original user unknown" };
        let server = if self.source_server.is_empty() { "Original server unknown" } else { &self.source_server };
        format!("{user} · {server}")
    }

    pub fn attachments(&self) -> Vec<Attachment> {
        self.attachments.iter().map(|(b, n, m, s)| Attachment { blob_id: b.clone(), name: n.clone(), mime: m.clone(), size: *s }).collect()
    }

    /// Rebuild the editor document and determine whether the saved server version can be replaced.
    pub fn document(&self) -> (crate::rte::model::Doc, Vec<(String, Attachment)>, bool) {
        use crate::rte::{html, model::{Doc, Kind}};
        let plain = || {
            let mut doc = Doc::from_text(&self.text);
            if let Some(lines) = self.draft_signature { html::restore_signature_lines(&mut doc, lines); }
            doc
        };
        let fallback = || (plain(), Vec::new(), false);
        let Some(parts) = self.inline.as_ref() else { return fallback() };
        if self.attachments.iter().any(|(blob, _, mime, _)| blob.is_empty() || mime.is_empty()) { return fallback(); }
        let Some(source) = self.html.as_deref() else {
            return (plain(), Vec::new(), parts.is_empty());
        };
        let cids = html::cid_references(source);
        if cids.iter().any(|id| !parts.iter().any(|(cid, ..)| cid == id)) {
            return fallback();
        }
        let mut ids = std::collections::HashSet::new();
        if parts.iter().any(|(cid, blob, _, mime, _)| {
            cid.is_empty() || blob.is_empty() || mime.is_empty()
                || !cids.contains(cid) || !ids.insert(cid)
        }) { return fallback(); }
        let inline: Vec<_> = parts.iter().map(|(cid, blob, name, mime, size)| (
            cid.clone(), Attachment { blob_id: blob.clone(), name: name.clone(), mime: mime.clone(), size: *size }
        )).collect();
        let mut doc = Doc { blocks: html::import_with_quotes(&html::clean_draft_html(source)) };
        if let Some(lines) = self.draft_signature { html::restore_signature_lines(&mut doc, lines); }
        let quoted = crate::compose::bind_inline(&mut doc, &inline);
        if inline.iter().any(|(cid, _)| !quoted.iter().any(|(q, _)| q == cid)
            && !doc.blocks.iter().any(|b| matches!(&b.kind, Kind::Image(i) if i.cid.as_ref() == Some(cid) && i.blob_id.is_some()))) {
            return fallback();
        }
        (doc, quoted, true)
    }

    /// What a save of a recovered draft sends.
    pub fn to_outgoing(&self) -> Outgoing {
        let (mut doc, quoted, complete) = self.document();
        for block in &mut doc.blocks {
            if block.kind == crate::rte::model::Kind::Para {
                for run in &mut block.runs {
                    if let std::borrow::Cow::Owned(text) = crate::rte::strip_image_markers(&run.text) {
                        run.text = text;
                    }
                }
            }
        }
        let images = doc.blocks.iter().filter_map(|b| {
            let crate::rte::model::Kind::Image(i) = &b.kind else { return None };
            Some((i.cid.clone()?, Attachment { blob_id: i.blob_id.clone()?, name: i.name.clone(), mime: i.mime.clone(), size: i.size }))
        });
        let inline = crate::jmap::unique_inline(images.chain(quoted));
        Outgoing {
            operation_scope: Some(self.id.clone()),
            mail_account: self.draft_account.clone(),
            html: self.html.as_ref().filter(|_| complete).map(|_| crate::rte::html::export(&doc)),
            inline,
            from: self.from.clone(), to: self.to.clone(), cc: self.cc.clone(), bcc: self.bcc.clone(),
            subject: self.subject.clone(), text: crate::rte::strip_image_markers(&self.text).into_owned(), attachments: self.attachments(),
            in_reply_to: self.in_reply_to.clone(), references: self.references.clone(), answering: self.answering.clone(),
            forwarding: self.forwarding, replaces_draft: self.draft_id.clone().filter(|_| complete), priority: self.priority, classification: self.classification,
            from_override: self.from_override.clone(), sub_address: self.sub_address.clone(),
            read_receipt: self.read_receipt, keywords: self.keywords.clone(),
            identity_id: (!self.from_id.is_empty()).then(|| self.from_id.clone()),
            missing_attachments: self.missing.clone(),
            draft_signature: crate::rte::html::signature_lines(&doc),
            ..Default::default()
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id, "account": self.account, "loginBound": self.login_bound, "server": self.source_server, "user": self.source_user,
            "title": self.title, "of": self.of,
            "from": self.from, "fromIndex": self.from_index, "fromId": self.from_id,
            "fromOverride": self.from_override.as_ref().map(|(n, e)| json!([n, e])),
            "subAddress": self.sub_address, "readReceipt": self.read_receipt, "keywords": self.keywords,
            "to": self.to, "cc": self.cc, "bcc": self.bcc, "subject": self.subject, "text": self.text,
            "inReplyTo": self.in_reply_to, "references": self.references, "answering": self.answering, "forwarding": self.forwarding,
            "attachments": self.attachments.iter().map(|(b, n, m, s)| json!([b, n, m, s])).collect::<Vec<_>>(),
            "html": self.html, "inline": self.inline, "draftSignature": self.draft_signature,
            "draftId": self.draft_id, "draftAccount": self.draft_account, "priority": self.priority, "at": self.at, "missingAttachments": self.missing,
            "classification": self.classification.map(crate::classification::Label::name),
        })
    }

    fn from_json(v: &Value) -> Option<Entry> {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let list = |k: &str| v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        let id = v["id"].as_str()?.to_string();
        let attachments = serde_json::from_value(v["attachments"].clone()).ok();
        Some(Entry {
            id, account: s("account"), login_bound: v["loginBound"] == true,
            source_server: s("server"), source_user: s("user"),
            title: s("title"), of: s("of"), from: s("from"),
            from_index: v["fromIndex"].as_u64().unwrap_or(0) as usize,
            from_id: s("fromId"),
            from_override: v["fromOverride"].as_array().and_then(|a| Some((a.first()?.as_str()?.to_string(), a.get(1)?.as_str()?.to_string()))),
            sub_address: v["subAddress"].as_str().map(String::from),
            read_receipt: v["readReceipt"].as_bool().unwrap_or(false), keywords: list("keywords"),
            to: s("to"), cc: s("cc"), bcc: s("bcc"), subject: s("subject"), text: s("text"),
            in_reply_to: list("inReplyTo"), references: list("references"),
            answering: v["answering"].as_str().map(String::from), forwarding: v["forwarding"].as_bool().unwrap_or(false),
            attachments: attachments.clone().unwrap_or_default(),
            html: v["html"].as_str().map(String::from),
            draft_signature: serde_json::from_value(v["draftSignature"].clone()).ok(),
            inline: (attachments.is_some() && v.get("html").is_some_and(|html| html.is_null() || html.is_string()))
                .then(|| serde_json::from_value(v["inline"].clone()).ok()).flatten(),
            draft_id: v["draftId"].as_str().map(String::from),
            draft_account: v["draftAccount"].as_str().map(String::from),
            priority: v["priority"].as_i64().unwrap_or(0).clamp(-1, 1) as i8,
            classification: v["classification"].as_str().and_then(crate::classification::Label::from_name),
            at: v["at"].as_i64().unwrap_or(0),
            missing: v["missingAttachments"].as_str().map(String::from),
        })
    }
}

/// A new entry name: unique on this machine (process, time, a counter).
pub fn new_id() -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!("{}-{}-{}", std::process::id(), chrono::Utc::now().timestamp_millis(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst))
}

/// The store of the current profile.
fn path() -> PathBuf { crate::config_dir().join("recovery").join("drafts.json") }

pub(crate) fn read_at(p: &Path) -> Vec<Entry> { read_checked(p).unwrap_or_default() }

fn read_checked(p: &Path) -> std::io::Result<Vec<Entry>> {
    let text = match std::fs::read_to_string(p) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error),
    };
    let value: Value = serde_json::from_str(&text).map_err(std::io::Error::other)?;
    let drafts = value["drafts"].as_array().ok_or_else(|| std::io::Error::other("Draft recovery entries are missing."))?;
    Ok(drafts.iter().filter_map(Entry::from_json).collect())
}

fn write_at(p: &Path, all: &[Entry]) -> std::io::Result<()> {
    if all.is_empty() {
        return match std::fs::remove_file(p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
    }
    let mut m = Map::new();
    m.insert("drafts".into(), Value::Array(all.iter().map(Entry::to_json).collect()));
    crate::settings::write_file(p, &m)
}

pub(crate) fn put_at(p: &Path, e: Entry) -> std::io::Result<()> {
    let mut all = read_checked(p)?;
    match all.iter_mut().find(|x| x.id == e.id) { Some(x) => *x = e, None => all.push(e) }
    write_at(p, &all)
}

fn remove_at(p: &Path, id: &str) -> std::io::Result<()> {
    let all = read_checked(p)?;
    if !all.iter().any(|x| x.id == id) { return Ok(()); }
    write_at(p, &all.into_iter().filter(|x| x.id != id).collect::<Vec<_>>())
}

#[cfg(test)]
fn forget_at(p: &Path, account: &str) {
    let all = read_at(p);
    if !all.iter().any(|x| x.account == account) { return; }
    let _ = write_at(p, &all.into_iter().filter(|x| x.account != account).collect::<Vec<_>>());
}

pub(crate) const WRITE_FAILED: &str = "Could not save draft recovery. Retrying…";

/// Writes (or replaces) entry `e`.
pub fn put(e: Entry) -> std::io::Result<()> {
    let path = path();
    let _lock = lock_at(&path)?;
    put_at(&path, e)
}
/// The server holds draft `id` now, or it is gone on purpose: its entry goes.
pub fn remove(id: &str) { let _ = remove_checked(id); }
pub(crate) fn remove_checked(id: &str) -> std::io::Result<()> {
    if id.is_empty() { return Ok(()); }
    let path = path();
    let _lock = lock_at(&path)?;
    remove_at(&path, id)
}

pub(crate) fn lock_at(path: &Path) -> std::io::Result<std::fs::File> {
    let dir = path.parent().ok_or_else(|| std::io::Error::other("Draft recovery folder is missing."))?;
    std::fs::create_dir_all(dir)?;
    let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join("drafts.lock"))?;
    file.lock()?;
    Ok(file)
}
/// What is left for `account`, oldest first, less the drafts this window holds (`live` ids).
pub fn left_for(account: &str, live: &[String]) -> Vec<Entry> {
    let mut v: Vec<Entry> = read_at(&path()).into_iter().filter(|e| e.account == account && !live.contains(&e.id)
        && (e.login_bound || (crate::ui::demo::enabled() && !crate::login_store::valid_id(account)))).collect();
    v.sort_by_key(|e| e.at);
    v
}

pub fn older() -> Vec<Entry> {
    let rows = crate::oauth::descriptors().ok();
    older_at(&path(), rows.as_deref())
}

fn manual(draft: &Entry, rows: Option<&[crate::oauth::LoginId]>) -> bool {
    !draft.login_bound || rows.is_some_and(|rows| !rows.iter().any(|row| row.key == draft.account))
}

fn older_at(path: &Path, rows: Option<&[crate::oauth::LoginId]>) -> Vec<Entry> {
    read_at(path).into_iter().filter(|e| manual(e, rows)).collect()
}

pub fn assign_older(id: &str, login: &crate::oauth::LoginId) -> std::io::Result<bool> {
    crate::oauth::with_inventory(|rows| {
        if !rows.iter().any(|row| row == login && !row.conflict) { return Ok(false); }
        let path = path();
        let _lock = lock_at(&path)?;
        assign_older_at(&path, id, login, rows)
    }).map_err(|_| std::io::Error::other("The saved logins could not be verified."))?
}

fn assign_older_at(path: &Path, id: &str, login: &crate::oauth::LoginId, rows: &[crate::oauth::LoginId]) -> std::io::Result<bool> {
    if !crate::login_store::valid_id(&login.key) { return Ok(false); }
    let mut all: Map<String, Value> = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let drafts = all.get_mut("drafts").and_then(Value::as_array_mut).ok_or_else(|| std::io::Error::other("Draft recovery entries are missing."))?;
    let Some(value) = drafts.iter_mut().find(|e| e["id"] == id) else { return Ok(false); };
    let mut draft = Entry::from_json(value).ok_or_else(|| std::io::Error::other("The recovered draft could not be read."))?;
    if !manual(&draft, Some(rows)) { return Ok(false); }
    // The original server may be different. Blob, message and sender IDs are local to it.
    if !draft.attachments.is_empty() || draft.inline.as_ref().is_some_and(|parts| !parts.is_empty()) {
        draft.missing = Some("Attachments from the older draft must be added again.".into());
    }
    draft.attachments.clear();
    draft.inline = Some(Vec::new());
    draft.html = None;
    draft.draft_id = None;
    draft.draft_account = None;
    draft.answering = None;
    draft.forwarding = false;
    draft.of.clear();
    draft.in_reply_to.clear();
    draft.references.clear();
    draft.from.clear();
    draft.from_id.clear();
    draft.from_index = 0;
    draft.from_override = None;
    draft.sub_address = None;
    draft.keywords.clear();
    if draft.source_user.is_empty() { draft.source_user.clone_from(&draft.account); }
    draft.account.clone_from(&login.key);
    draft.login_bound = true;
    *value = draft.to_json();
    crate::settings::write_file(path, &all)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mdmail-recovery-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("recovery").join("drafts.json")
    }

    fn sample(id: &str, account: &str) -> Entry {
        let o = Outgoing {
            from: "robin@example.com".into(), to: "Ada <ada@example.com>".into(), subject: "Re: Lunch".into(), text: "Yes, Friday.\n\n> Lunch?".into(),
            in_reply_to: vec!["<m1@x>".into()], references: vec!["<m0@x>".into(), "<m1@x>".into()], answering: Some("e1".into()),
            attachments: vec![Attachment { blob_id: "b1".into(), name: "a.pdf".into(), mime: "application/pdf".into(), size: 12 }],
            replaces_draft: Some("d7".into()), priority: 1, from_override: Some(("Robin".into(), "r@x.org".into())),
            ..Default::default()
        };
        let o = Outgoing { identity_id: Some("ident-b".into()), ..o };
        Entry::from_outgoing(id, account, "Reply", "e1", 2, &o)
    }

    #[test]
    fn an_older_draft_is_readable_and_only_moves_to_the_selected_login_without_server_ids() {
        let p = tmp("older-draft");
        let mut old = sample("legacy", "mail");
        old.source_server = "https://old.example.test".into();
        old.draft_account = Some("old-account".into());
        put_at(&p, old.clone()).unwrap();
        let other = crate::oauth::LoginId::from_entry(&json!({"user":"mail","server":"https://new.example.test"})).new();
        let selected = crate::oauth::LoginId::from_entry(&json!({"user":"mail","server":"https://chosen.example.test"})).new();
        let before = older_at(&p, Some(std::slice::from_ref(&selected))).remove(0);
        assert_eq!(before.source_label(), "mail · https://old.example.test");
        assert_eq!(before.text, old.text);
        assert!(assign_older_at(&p, "legacy", &selected, std::slice::from_ref(&selected)).unwrap());
        assert!(older_at(&p, Some(std::slice::from_ref(&selected))).is_empty());
        let saved = read_at(&p).remove(0);
        assert_eq!(saved.account, selected.key);
        assert_eq!(saved.source_server, old.source_server);
        assert_eq!(saved.text, old.text);
        assert_eq!(saved.to, old.to);
        assert!(saved.attachments.is_empty() && saved.from_id.is_empty());
        assert!(saved.draft_id.is_none() && saved.draft_account.is_none() && saved.answering.is_none());
        assert!(!assign_older_at(&p, "legacy", &other, &[selected, other.clone()]).unwrap());
    }

    #[test]
    fn removed_uuids_and_uuid_shaped_old_usernames_enter_manual_recovery() {
        let p = tmp("orphan-and-uuid-name");
        let old = crate::login_store::new_id();
        let kept = crate::oauth::LoginId::from_entry(&json!({"user":"new","server":"https://test.invalid"})).new();
        let mut legacy = sample("legacy-username", &kept.key);
        legacy.login_bound = false;
        let removed = sample("removed", &old);
        let active = sample("active", &kept.key);
        for draft in [legacy, removed, active] { put_at(&p, draft).unwrap(); }
        let inventory = std::slice::from_ref(&kept);
        let choices = older_at(&p, Some(inventory));
        assert_eq!(choices.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["legacy-username", "removed"]);
        assert_eq!(older_at(&p, None).iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["legacy-username"]);
        assert!(assign_older_at(&p, "removed", &kept, inventory).unwrap());
        assert!(assign_older_at(&p, "legacy-username", &kept, inventory).unwrap());
        assert!(older_at(&p, Some(inventory)).is_empty());
    }

    #[test]
    fn an_unwritable_recovery_path_returns_failure_and_accepts_the_same_entry_on_retry() {
        let path = tmp("write-retry");
        let dir = path.parent().unwrap();
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        std::fs::write(dir, "block the recovery directory").unwrap();
        let entry = sample("retry", "a@x");
        assert!(put_at(&path, entry.clone()).is_err());
        assert!(!path.is_file());
        std::fs::remove_file(dir).unwrap();
        put_at(&path, entry.clone()).unwrap();
        assert_eq!(read_at(&path)[0].id, entry.id);
    }

    #[test]
    fn image_recovery_keeps_the_blocks_and_checks_every_part_before_replacing() {
        let mut out = sample("img", "a").to_outgoing();
        out.html = Some("<p>Edited</p><img src=\"cid:logo@example.test\">".into());
        out.inline = vec![("logo@example.test".into(), Attachment {
            blob_id: "image-blob".into(), name: "logo.png".into(), mime: "image/png".into(), size: 123,
        })];
        let entry = Entry::from_outgoing("img", "a", "Draft", "", 0, &out);
        let path = tmp("image");
        put_at(&path, entry.clone()).unwrap();
        let out = read_at(&path).remove(0).to_outgoing();
        assert_eq!(out.replaces_draft.as_deref(), Some("d7"));
        assert_eq!(out.inline[0].1.size, 123);
        assert!(out.html.unwrap().contains("cid:logo@example.test"));
        let mut bad = entry.to_json();
        bad["inline"][0][1] = json!("");
        assert!(Entry::from_json(&bad).unwrap().to_outgoing().replaces_draft.is_none());
        bad.as_object_mut().unwrap().remove("inline");
        assert!(Entry::from_json(&bad).unwrap().to_outgoing().replaces_draft.is_none());
    }

    #[test]
    fn an_entry_survives_the_file_and_comes_back_as_the_same_outgoing() {
        let p = tmp("round");
        let e = sample("one", "robin@example.com");
        put_at(&p, e.clone()).unwrap();
        let back = read_at(&p);
        assert_eq!(back, vec![e.clone()]);
        let o = back[0].to_outgoing();
        assert_eq!((o.to.as_str(), o.subject.as_str(), o.text.as_str()), ("Ada <ada@example.com>", "Re: Lunch", "Yes, Friday.\n\n> Lunch?"));
        assert_eq!(o.references, vec!["<m0@x>".to_string(), "<m1@x>".to_string()]);
        assert_eq!((o.answering.as_deref(), o.replaces_draft.as_deref(), o.priority), (Some("e1"), Some("d7"), 1));
        assert_eq!(o.attachments.len(), 1);
        assert_eq!(o.attachments[0].blob_id, "b1");
        assert_eq!(o.from_override, Some(("Robin".to_string(), "r@x.org".to_string())));
    }

    /// v31-xacct: a reply whose answered message's attachments were not copied in keeps that
    /// mark in the recovered draft (its Send still asks); an old file without it reads as none.
    #[test]
    fn a_missing_attachments_mark_survives_recovery() {
        let p = tmp("missing");
        let mut e = sample("one", "robin@example.com");
        e.missing = Some("plan.pdf: no answer".into());
        put_at(&p, e.clone()).unwrap();
        let restored = &read_at(&p)[0];
        assert_eq!(restored.missing.as_deref(), Some("plan.pdf: no answer"));
        assert_eq!(restored.to_outgoing().missing_attachments.as_deref(), restored.missing.as_deref());
        let p2 = tmp("missing-old");
        put_at(&p2, sample("two", "a@x")).unwrap();
        assert_eq!(read_at(&p2)[0].missing, None);
    }

    #[test]
    fn writing_again_replaces_and_a_saved_draft_leaves_no_file() {
        let p = tmp("replace");
        let mut e = sample("one", "a@x");
        put_at(&p, e.clone()).unwrap();
        e.text = "newer".into();
        put_at(&p, e.clone()).unwrap();
        put_at(&p, sample("two", "a@x")).unwrap();
        let all = read_at(&p);
        assert_eq!(all.len(), 2);
        assert_eq!(all.iter().find(|x| x.id == "one").unwrap().text, "newer");
        remove_at(&p, "one").unwrap();
        remove_at(&p, "two").unwrap();
        assert!(read_at(&p).is_empty());
        assert!(!p.exists(), "nothing left: no file");
    }

    #[test]
    fn a_sign_out_forgets_only_that_account() {
        let p = tmp("forget");
        put_at(&p, sample("one", "a@x")).unwrap();
        put_at(&p, sample("two", "b@y")).unwrap();
        forget_at(&p, "a@x");
        let all = read_at(&p);
        assert_eq!(all.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec!["two"]);
    }

    #[test]
    fn a_broken_file_is_no_drafts_and_ids_are_unique() {
        let p = tmp("broken");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "{not json").unwrap();
        assert!(read_at(&p).is_empty());
        assert_ne!(new_id(), new_id());
    }

    /// The store is the profile's: under its config folder, never another place.
    #[test]
    fn the_store_is_inside_the_profile_folder() {
        assert!(path().starts_with(crate::config_dir()));
    }
}
