//! Durable IDs for JMAP creates whose HTTP response can be lost.
//! Only operation metadata is stored locally. Mail content stays in the draft store or on JMAP.
use crate::jmap::{Client, Outgoing};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

static ACTIVE: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

pub(crate) const SEND_UNKNOWN: &str = "Sending status unknown — checking…";
pub(crate) const DRAFT_UNKNOWN: &str = "Draft save status unknown. Checking for the server copy…";

#[derive(Clone)]
pub(crate) enum Phase {
    Create,
    Submit(String),
    Saved(String),
    Sent(String),
}

pub(crate) enum RecoveredSend {
    None,
    Draft(String),
    Sent,
}

pub(crate) struct Operation {
    path: PathBuf,
    pub message_id: String,
    content: String,
    pub same_content: bool,
    pub phase: Option<Phase>,
}

fn digest(value: impl AsRef<[u8]>) -> String { format!("{:x}", Sha256::digest(value)) }

impl Operation {
    pub fn open(c: &Client, kind: &str, o: &Outgoing, replace: Option<&str>) -> Result<Self, String> {
        let attachments = o.attachments.iter().map(|a| json!([a.blob_id, a.name, a.mime, a.size])).collect::<Vec<_>>();
        let inline = o.inline.iter().map(|(cid, a)| json!([cid, a.blob_id, a.name, a.mime, a.size])).collect::<Vec<_>>();
        let content = digest(json!({
            "from": o.from, "override": o.from_override, "subAddress": o.sub_address,
            "identity": o.identity_id, "to": o.to, "cc": o.cc, "bcc": o.bcc, "subject": o.subject,
            "text": o.text, "html": o.html, "attachments": attachments, "inline": inline,
            "inReplyTo": o.in_reply_to, "references": o.references, "answering": o.answering,
            "forwarding": o.forwarding, "receipt": o.read_receipt, "priority": o.priority,
            "classification": o.classification.map(|label| label.name()), "keywords": o.keywords,
            "missing": o.missing_attachments, "signature": o.draft_signature, "hold": o.hold_seconds, "at": o.send_at
        }).to_string());
        let scope = o.operation_scope.as_deref().or(replace).unwrap_or(&content);
        let name = digest(json!([c.state_key(), kind, scope]).to_string());
        let path = crate::config_dir().join("recovery").join("mail-operations").join(format!("{name}.json"));
        let unknown = if kind == "send" { SEND_UNKNOWN } else { DRAFT_UNKNOWN };
        if !ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).insert(path.clone()) { return Err(unknown.into()); }
        let mut op = Self { path, message_id: String::new(), content, same_content: true, phase: None };
        match std::fs::read_to_string(&op.path) {
            Ok(text) => {
                let data: Value = serde_json::from_str(&text).map_err(|_| unknown)?;
                let invalid = unknown;
                op.message_id = data["messageId"].as_str().filter(|s| !s.is_empty()).ok_or(invalid)?.into();
                op.same_content = data["content"].as_str().ok_or(invalid)? == op.content;
                op.phase = Some(match data["phase"].as_str() {
                    Some("create") => Phase::Create,
                    Some("submit") => Phase::Submit(object_id(&data).ok_or(invalid)?.into()),
                    Some("saved") => Phase::Saved(object_id(&data).ok_or(invalid)?.into()),
                    Some("sent") => Phase::Sent(object_id(&data).ok_or(invalid)?.into()),
                    _ => return Err(invalid.into()),
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let mut random = [0u8; 16];
                getrandom::getrandom(&mut random).map_err(|_| "Could not generate a mail operation ID.")?;
                let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
                op.message_id = format!("{token}@mdmail.invalid");
            }
            Err(_) => return Err(unknown.into()),
        }
        Ok(op)
    }

    pub fn record(&mut self, phase: Phase) -> Result<(), String> {
        let (name, email) = match &phase {
            Phase::Create => ("create", None),
            Phase::Submit(id) => ("submit", Some(id)),
            Phase::Saved(id) => ("saved", Some(id)),
            Phase::Sent(id) => ("sent", Some(id)),
        };
        let data = json!({"messageId": self.message_id, "content": self.content, "phase": name, "emailId": email});
        crate::settings::write_text(&self.path, &data.to_string()).map_err(|_| "Could not save the mail operation on this device.")?;
        self.phase = Some(phase);
        Ok(())
    }

    pub fn clear(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        self.phase = None;
    }
}

fn object_id(data: &Value) -> Option<&str> { data["emailId"].as_str().filter(|id| !id.is_empty()) }

impl Drop for Operation {
    fn drop(&mut self) { ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.path); }
}
