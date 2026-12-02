//! Export a folder as an .mbox file (mboxrd) or as a folder of .eml files (Bulwark
//! lib/mail-export/engine.ts, mbox-writer.ts, components/mail-transfer/mail-export-dialog.tsx).
//! Each message's raw blob is downloaded (RFC 8620 §6.2) and written at once, so only one message
//! is in memory at a time however large the folder is. The mbox keeps read / answered / flagged /
//! draft and other keywords in Status, X-Status and X-Keywords, the headers the import reads
//! back (mailimport::mbox_state), so an export imports as the same messages.
use crate::jmap::Client;
use serde_json::{json, Value};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

/// What an export needs to know about one message.
#[derive(Debug, Clone, PartialEq)]
pub struct MsgRef { pub blob_id: String, pub keywords: Vec<String>, pub received_at: Option<String>, pub subject: String }

/// A message larger than this is not downloaded into memory for an export (no server takes one).
pub const MAX_MESSAGE: usize = 200_000_000;

/// The sender on the envelope lines mdmail writes (Bulwark EXPORT_ENVELOPE_SENDER is
/// "bulwark-export").
pub const ENVELOPE_SENDER: &str = "mdmail-export";

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
/// Headers the export writes itself (and Thunderbird's), dropped from the message first so an old
/// value cannot contradict the new one.
const STATE_HEADERS: [&str; 6] = ["status", "x-status", "x-keywords", "x-mozilla-status", "x-mozilla-status2", "x-mozilla-keys"];
/// Keywords the server works out itself, or that have their own header.
const NOT_IN_X_KEYWORDS: [&str; 7] = ["$seen", "$flagged", "$answered", "$draft", "$recent", "$hasattachment", "$hasnoattachment"];

/// `From mdmail-export Tue May  5 10:11:12 2020` for a JMAP UTCDate (UTC asctime).
pub fn envelope_line(received_at: Option<&str>, eol: &str) -> String {
    use chrono::{Datelike, Timelike};
    let d = received_at.and_then(|r| chrono::DateTime::parse_from_rfc3339(r).ok()).map(|t| t.with_timezone(&chrono::Utc))
        .unwrap_or_else(|| chrono::DateTime::UNIX_EPOCH);
    format!("From {ENVELOPE_SENDER} {} {} {:>2} {:02}:{:02}:{:02} {}{eol}",
        DAYS[d.weekday().num_days_from_sunday() as usize], MONTHS[d.month0() as usize], d.day(), d.hour(), d.minute(), d.second(), d.year())
}

/// The Status / X-Status / X-Keywords lines for a message's keywords.
pub fn state_headers(keywords: &[String], eol: &str) -> String {
    let has = |k: &str| keywords.iter().any(|x| x.eq_ignore_ascii_case(k));
    let xs = format!("{}{}{}", if has("$answered") { "A" } else { "" }, if has("$flagged") { "F" } else { "" }, if has("$draft") { "T" } else { "" });
    let others: Vec<&str> = keywords.iter().map(String::as_str)
        .filter(|k| !NOT_IN_X_KEYWORDS.contains(&k.to_ascii_lowercase().as_str()) && !k.contains(char::is_whitespace)).collect();
    let mut out = format!("Status: {}{eol}", if has("$seen") { "RO" } else { "O" });
    if !xs.is_empty() { out.push_str(&format!("X-Status: {xs}{eol}")); }
    if !others.is_empty() { out.push_str(&format!("X-Keywords: {}{eol}", others.join(" "))); }
    out
}

/// `^>*From ` at the start of a line.
fn quoted_from(line: &[u8]) -> bool {
    let n = line.iter().take_while(|b| **b == b'>').count();
    line[n..].starts_with(b"From ")
}

/// One message as mboxrd: the envelope line, the state headers, the message with every `>*From `
/// line quoted with one more `>`, and the empty line that ends the entry. The message's own line
/// endings are kept and the lines added use the same ones (the first line ending decides). A
/// message without a final line ending gets one first so its last line is not joined to the next
/// envelope line; the import then sees one line ending more than the server stored.
pub fn mbox_entry(raw: &[u8], keywords: &[String], received_at: Option<&str>) -> Vec<u8> {
    let eol = match raw.iter().position(|b| *b == b'\n') { Some(i) if i > 0 && raw[i - 1] == b'\r' => "\r\n", _ => "\n" };
    let mut out = Vec::with_capacity(raw.len() + 200);
    out.extend_from_slice(envelope_line(received_at, eol).as_bytes());
    out.extend_from_slice(state_headers(keywords, eol).as_bytes());
    let (mut in_headers, mut skipping) = (true, false);
    for line in raw.split_inclusive(|b| *b == b'\n') {
        if in_headers {
            if line == b"\n" || line == b"\r\n" {
                in_headers = false;
                skipping = false;
            } else if line[0] == b' ' || line[0] == b'\t' {
                // a folded line continues the field before it
                if skipping { continue; }
            } else {
                let name = line.iter().position(|b| *b == b':').map(|c| String::from_utf8_lossy(&line[..c]).trim().to_ascii_lowercase()).unwrap_or_default();
                skipping = STATE_HEADERS.contains(&name.as_str());
                if skipping { continue; }
            }
        }
        if quoted_from(line) { out.push(b'>'); }
        out.extend_from_slice(line);
    }
    let ends_lf = raw.last() == Some(&b'\n');
    out.extend_from_slice(eol.as_bytes());
    if !ends_lf { out.extend_from_slice(eol.as_bytes()); }
    out
}

// ------------------------------------------------------------------ file names

/// Characters that are not allowed in a file name on some system, plus control and bidirectional
/// formatting characters (a right-to-left override can make "gpj.exe" read as "exe.jpg").
fn bad_char(c: char) -> bool {
    c.is_control() || "<>:\"/\\|?*".contains(c)
        || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

/// Windows device names, which cannot be file names there with or without an extension.
fn reserved(stem: &str) -> bool {
    let s = stem.trim_end_matches([' ', '.']).to_ascii_uppercase();
    matches!(s.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || (s.len() == 4 && (s.starts_with("COM") || s.starts_with("LPT")) && s.as_bytes()[3].is_ascii_digit() && s.as_bytes()[3] != b'0')
}

/// A name that is safe as a file or folder name on every system (Bulwark safeName, plus Windows
/// device names and a byte limit): separators and special characters become spaces, runs of space
/// collapse, leading and trailing dots and spaces go (so no "..", no hidden file, no name Windows
/// shortens), at most `max` characters and 150 bytes, never empty and never a device name.
pub fn safe_name(name: &str, fallback: &str, max: usize) -> String {
    let spaced: String = name.chars().map(|c| if bad_char(c) { ' ' } else { c }).collect();
    let collapsed = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for c in collapsed.trim_matches(['.', ' ']).chars() {
        if out.chars().count() >= max || out.len() + c.len_utf8() > 150 { break; }
        out.push(c);
    }
    let out = out.trim_matches(['.', ' ']).to_string();
    let out = if out.is_empty() { fallback.to_string() } else { out };
    // the part before the first dot is what Windows compares with a device name
    if reserved(out.split('.').next().unwrap_or("")) { format!("_{out}") } else { out }
}

/// "00001 Subject.eml": the number keeps the folder's order and makes every name unique.
pub fn eml_name(seq: usize, subject: &str) -> String { format!("{seq:05} {}.eml", safe_name(subject, "message", 60)) }

/// A folder name for the export that does not exist yet next to it: "Inbox", "Inbox (2)", ...
pub fn free_dir(parent: &std::path::Path, name: &str) -> std::path::PathBuf {
    let base = safe_name(name, "Folder", 80);
    let mut p = parent.join(&base);
    let mut n = 1;
    while p.exists() { n += 1; p = parent.join(format!("{base} ({n})")); }
    p
}

// ------------------------------------------------------------------ the export loop

/// What an export did.
#[derive(Debug, Default, PartialEq)]
pub struct Outcome { pub exported: usize, pub failed: usize, pub first_error: Option<String>, pub cancelled: bool }

impl Outcome {
    fn fail(&mut self, e: String) { self.failed += 1; if self.first_error.is_none() { self.first_error = Some(e); } }
}

/// Fetch each message in turn and hand it to `write`; `progress(done, total)` after each one. A
/// message that cannot be fetched is counted and skipped; a write that fails (disk full) ends the
/// export with the error. The cancel flag is checked before every message.
fn run(refs: &[MsgRef], fetch: &mut dyn FnMut(&MsgRef) -> Result<Vec<u8>, String>, write: &mut dyn FnMut(usize, &MsgRef, &[u8]) -> std::io::Result<()>,
       cancel: &AtomicBool, progress: &mut dyn FnMut(usize, usize)) -> Result<Outcome, String> {
    let mut out = Outcome::default();
    for (i, r) in refs.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) { out.cancelled = true; break; }
        match fetch(r) {
            Ok(raw) => {
                write(i + 1, r, &raw).map_err(|e| format!("Could not write the file: {e}"))?;
                out.exported += 1;
            }
            Err(e) => out.fail(e),
        }
        progress(i + 1, refs.len());
    }
    Ok(out)
}

/// Write the messages as one mbox.
pub fn export_mbox(refs: &[MsgRef], fetch: &mut dyn FnMut(&MsgRef) -> Result<Vec<u8>, String>, out: &mut dyn Write,
                   cancel: &AtomicBool, progress: &mut dyn FnMut(usize, usize)) -> Result<Outcome, String> {
    run(refs, fetch, &mut |_, r, raw| out.write_all(&mbox_entry(raw, &r.keywords, r.received_at.as_deref())), cancel, progress)
}

/// Write the messages as .eml files in `dir` (which must exist); a file is never overwritten.
pub fn export_eml(refs: &[MsgRef], fetch: &mut dyn FnMut(&MsgRef) -> Result<Vec<u8>, String>, dir: &std::path::Path,
                  cancel: &AtomicBool, progress: &mut dyn FnMut(usize, usize)) -> Result<Outcome, String> {
    run(refs, fetch, &mut |seq, r, raw| {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(eml_name(seq, &r.subject)))?;
        f.write_all(raw)
    }, cancel, progress)
}

/// The folder's messages, oldest first.
pub fn list_refs(c: &Client, mailbox: &str) -> Result<Vec<MsgRef>, String> {
    Ok(list_entries(c, mailbox)?.into_iter().map(|(_, m)| m).collect())
}

/// Keep the IDs alongside the blobs so After export can act on precisely what was saved.
pub fn list_entries(c: &Client, mailbox: &str) -> Result<Vec<(String, MsgRef)>, String> {
    let acc = c.account.clone();
    let ids = c.query_all("Email/query", &acc, json!({"filter": {"inMailbox": mailbox}, "sort": [{"property": "receivedAt", "isAscending": true}]}))?;
    let list = c.get_all("Email/get", &acc, &ids, Some(&json!(["id", "blobId", "keywords", "receivedAt", "subject"])))?;
    // Email/get returns in server order; keep the query's order
    let mut by_id: std::collections::HashMap<String, Value> = list.into_iter().filter_map(|e| Some((e["id"].as_str()?.to_string(), e))).collect();
    Ok(ids.iter().filter_map(|i| by_id.remove(i.as_str()?)).filter_map(|e| Some((e["id"].as_str()?.into(), MsgRef {
        blob_id: e["blobId"].as_str()?.to_string(),
        keywords: e["keywords"].as_object().map(|k| k.iter().filter(|(_, v)| v.as_bool() == Some(true)).map(|(k, _)| k.clone()).collect()).unwrap_or_default(),
        received_at: e["receivedAt"].as_str().map(String::from),
        subject: e["subject"].as_str().unwrap_or("").to_string(),
    }))).collect())
}

/// Save a folder as mboxrd or a ZIP of individual EMLs; return only IDs actually committed.
pub fn save_archive(entries: Vec<(String, MsgRef)>, target: &std::path::Path, mbox: bool,
    fetch: &mut dyn FnMut(&MsgRef) -> Result<Vec<u8>, String>, cancel: &AtomicBool,
    progress: &mut dyn FnMut(usize, usize)) -> Result<(Outcome, Vec<String>), String> {
    if entries.is_empty() { return Err("The folder has no messages.".into()); }
    let (ids, refs): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
    let (part, file) = crate::files_x::create_part(target).map_err(|e| e.to_string())?;
    let mut guard = crate::files_x::PartGuard { part, keep: false };
    let mut file = std::io::BufWriter::with_capacity(1 << 20, file);
    let mut saved = Vec::new();
    let out = if mbox {
        run(&refs, fetch, &mut |i, r, raw| {
            file.write_all(&mbox_entry(raw, &r.keywords, r.received_at.as_deref()))?;
            saved.push(ids[i - 1].clone());
            Ok(())
        }, cancel, progress)?
    } else {
        let mut zip = crate::zip::StreamZip::new(&mut file);
        let when = chrono::Local::now().naive_local();
        let out = run(&refs, fetch, &mut |i, r, raw| {
            zip.add_file(&eml_name(i, &r.subject), when, None, &mut |w| w.write_all(raw).map_err(|e| e.to_string()))
                .map_err(std::io::Error::other)?;
            saved.push(ids[i - 1].clone());
            Ok(())
        }, cancel, progress)?;
        if !out.cancelled { zip.finish()?; }
        out
    };
    if out.cancelled || cancel.load(Ordering::Relaxed) {
        return Ok((Outcome { cancelled: true, ..out }, vec![]));
    }
    if saved.is_empty() { return Err(out.first_error.unwrap_or_else(|| "No messages could be exported.".into())); }
    let file = file.into_inner().map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    if cancel.load(Ordering::Relaxed) { return Ok((Outcome { cancelled: true, ..out }, vec![])); }
    std::fs::rename(&guard.part, target).map_err(|e| e.to_string())?;
    guard.keep = true;
    let _ = crate::platform::mark_from_internet(target);
    Ok((out, saved))
}

/// Follow up an export with a move of the saved IDs still in the source. The conditional write
/// leaves them alone if their membership changed after the read.
pub fn move_saved(c: &Client, source: &str, ids: &[String], role: &str) -> Result<usize, String> {
    let boxes = c.mailboxes()?;
    let dest = boxes.iter().find(|m| m["role"] == role).and_then(|m| m["id"].as_str())
        .ok_or("The destination folder is unavailable.")?;
    if source == dest { return Ok(0); }
    let mut moved = 0;
    let run = (|| {
        for group in ids.chunks(c.max_get().min(c.max_set()).max(1)) {
            for attempt in 0..=2 {
                let answer = c.call(json!([["Email/get", {"accountId": c.account, "ids": group,
                    "properties": ["id", "mailboxIds"]}, "r"]]))?;
                let state = answer[0][1]["state"].as_str().ok_or("The server did not confirm the mail state.")?;
                let messages = answer[0][1]["list"].as_array().ok_or("The server did not return the messages.")?;
                let update: serde_json::Map<_, _> = messages.iter().filter_map(|m| {
                    let id = m["id"].as_str()?;
                    (m["mailboxIds"][source] == true && group.iter().any(|want| want == id))
                        .then(|| (id.to_string(), json!({"mailboxIds": { dest: true }})))
                }).collect();
                if update.is_empty() { break; }
                let answer = c.request(json!([["Email/set", {"accountId": c.account, "ifInState": state, "update": update}, "u"]]))?;
                let reply = answer.first().ok_or("The server did not confirm the move.")?;
                if reply[0] == "error" {
                    if attempt < 2 && reply[1]["type"] == "stateMismatch" { continue; }
                    return Err(crate::jmap::method_error(&reply[1]));
                }
                let updated = update.keys().filter(|id| reply[1]["updated"].get(*id).is_some()).count();
                moved += updated;
                if updated != update.len() { return Err("The server did not move every saved message.".into()); }
                break;
            }
        }
        Ok::<(), String>(())
    })();
    run.map(|()| moved).map_err(|e| format!("{moved} exported messages moved before stopping: {e}"))
}

/// Makes a new folder `name` (or "name (2)", ...) in `parent`. `create_dir` fails when the name
/// exists, so a folder that was there before is never reused (and never removed on a cancel).
pub fn make_dir(parent: &std::path::Path, name: &str) -> std::io::Result<std::path::PathBuf> {
    let mut last = None;
    for _ in 0..100 {
        let p = free_dir(parent, name);
        match std::fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no free folder name")))
}

/// Clears `RUNNING` when the export thread ends, however it ends.
struct RunningGuard;
impl Drop for RunningGuard { fn drop(&mut self) { RUNNING.store(false, Ordering::Relaxed); } }

static RUNNING: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);

/// Whether an export is running (the folder menu then offers "Cancel export").
pub fn running() -> bool { RUNNING.load(Ordering::Relaxed) }

/// Ask the running export to stop after the message it is on.
pub fn cancel() { CANCEL.store(true, Ordering::Relaxed); }

/// "Exported 12 messages", with what went wrong when something did.
pub fn summary(o: &Outcome, what: &str) -> String {
    let n = |k: usize| if k == 1 { "1 message".to_string() } else { format!("{k} messages") };
    if o.cancelled { return "Export cancelled".into(); }
    let mut s = format!("Exported {} to {what}", n(o.exported));
    if o.failed > 0 { s.push_str(&format!(", {} not exported: {}", o.failed, o.first_error.as_deref().unwrap_or("download failed"))); }
    s
}

// ------------------------------------------------------------------ the whole account

/// One folder of a whole-account export: its mailbox id and its path of safe names from the top.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanFolder { pub id: String, pub path: Vec<String> }

/// One path component: Bulwark safeName, then the attachment file-name rules on top.
fn folder_component(name: &str) -> String { crate::attachments::safe_file_name(&safe_name(name, "Folder", 80)) }

type ByParent<'a> = std::collections::HashMap<&'a str, Vec<&'a Value>>;

fn plan_visit(parent: &str, path: &[String], by_parent: &ByParent, out: &mut Vec<PlanFolder>, depth: usize) {
    const ROLES: [&str; 6] = ["inbox", "drafts", "sent", "archive", "junk", "trash"];
    let rank = |m: &Value| m["role"].as_str().and_then(|r| ROLES.iter().position(|x| *x == r)).unwrap_or(ROLES.len());
    let Some(kids) = by_parent.get(parent) else { return };
    if depth > 64 { return; }
    let mut kids = kids.clone();
    kids.sort_by(|a, b| rank(a).cmp(&rank(b))
        .then(a["sortOrder"].as_i64().unwrap_or(0).cmp(&b["sortOrder"].as_i64().unwrap_or(0)))
        .then(a["name"].as_str().unwrap_or("").to_lowercase().cmp(&b["name"].as_str().unwrap_or("").to_lowercase())));
    let mut used = std::collections::HashSet::new();
    for m in kids {
        let base = folder_component(m["name"].as_str().unwrap_or(""));
        let mut name = base.clone();
        let mut n = 2;
        // a folder takes `name` and `name.mbox` together, so "Inbox" and "Inbox.mbox" cannot meet
        let taken = |s: &str, used: &std::collections::HashSet<String>| used.contains(&s.to_lowercase()) || used.contains(&format!("{s}.mbox").to_lowercase());
        while taken(&name, &used) { name = format!("{base} ({n})"); n += 1; }
        used.insert(name.to_lowercase());
        used.insert(format!("{name}.mbox").to_lowercase());
        let mut p = path.to_vec();
        p.push(name);
        let id = m["id"].as_str().unwrap_or("");
        out.push(PlanFolder { id: id.to_string(), path: p.clone() });
        plan_visit(id, &p, by_parent, out, depth + 1);
    }
}

/// The account's folders as export paths (Bulwark lib/mail-export/engine.ts folderTree, 148-174):
/// parents first, siblings in the special-folder order then sortOrder then name, and two siblings
/// whose names agree (case-insensitively) get " (2)", " (3)", ... A folder whose parent is not in
/// the list is at the top.
pub fn folder_plan(boxes: &[Value]) -> Vec<PlanFolder> {
    let ids: std::collections::HashSet<&str> = boxes.iter().filter_map(|m| m["id"].as_str()).collect();
    let mut by_parent: ByParent = std::collections::HashMap::new();
    for m in boxes {
        if m["id"].as_str().is_none() { continue; }
        let parent = m["parentId"].as_str().filter(|p| ids.contains(p)).unwrap_or("");
        by_parent.entry(parent).or_default().push(m);
    }
    let mut out = vec![];
    plan_visit("", &[], &by_parent, &mut out, 0);
    out
}

/// Write every planned folder under `root` (which exists): as `<path>.mbox` (only folders with
/// messages; each written to `.part` and moved into place when whole) or as a directory per folder
/// of .eml files (an empty folder is kept as an empty directory). `progress(done, total)` counts
/// messages over the whole account. Stops at the first cancel or write error; a `.part` is removed.
pub fn export_tree(plan: &[(PlanFolder, Vec<MsgRef>)], root: &std::path::Path, mbox: bool,
                   fetch: &mut dyn FnMut(&MsgRef) -> Result<Vec<u8>, String>, cancel: &AtomicBool, progress: &mut dyn FnMut(usize, usize)) -> Result<Outcome, String> {
    let total: usize = plan.iter().map(|(_, r)| r.len()).sum();
    let mut all = Outcome::default();
    let mut base = 0;
    for (f, refs) in plan {
        if cancel.load(Ordering::Relaxed) { all.cancelled = true; break; }
        let Some((last, parents)) = f.path.split_last() else { continue };
        let parent_dir = parents.iter().fold(root.to_path_buf(), |d, p| d.join(p));
        let mut prog = |d: usize, _: usize| progress(base + d, total);
        let o = if mbox {
            if refs.is_empty() { continue; }
            std::fs::create_dir_all(&parent_dir).map_err(|e| format!("Could not create the folder: {e}"))?;
            let target = parent_dir.join(format!("{last}.mbox"));
            let part = parent_dir.join(format!("{last}.mbox.part"));
            let file = std::fs::File::create(&part).map_err(|e| format!("Could not create the file: {e}"))?;
            let mut out = std::io::BufWriter::with_capacity(1 << 20, file);
            let r = export_mbox(refs, fetch, &mut out, cancel, &mut prog).and_then(|o| out.flush().map(|_| o).map_err(|e| e.to_string()));
            drop(out);
            match &r {
                Ok(o) if !o.cancelled => std::fs::rename(&part, &target).map_err(|e| { let _ = std::fs::remove_file(&part); format!("Could not write the file: {e}") })?,
                _ => { let _ = std::fs::remove_file(&part); }
            }
            r?
        } else {
            let dir = parent_dir.join(last);
            std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create the folder: {e}"))?;
            export_eml(refs, fetch, &dir, cancel, &mut prog)?
        };
        base += refs.len();
        all.exported += o.exported;
        all.failed += o.failed;
        if all.first_error.is_none() { all.first_error = o.first_error; }
        if o.cancelled { all.cancelled = true; break; }
    }
    Ok(all)
}

pub fn export_account(c: &Client, target: &std::path::Path, mbox: bool, progress: &mut dyn FnMut(usize, usize)) -> Result<String, String> {
    if RUNNING.swap(true, Ordering::AcqRel) { return Err("An export is already running.".into()); }
    let _running = RunningGuard;
    CANCEL.store(false, Ordering::Relaxed);
    let mut shown = String::new();
    let mut skipped = 0usize;
    let res = (|| -> Result<Outcome, String> {
        let boxes = c.mailboxes()?;
        let plan = folder_plan(&boxes);
        skipped = boxes.len().saturating_sub(plan.len());
        let mut listed = Vec::with_capacity(plan.len());
        for f in plan {
            if CANCEL.load(Ordering::Relaxed) { return Ok(Outcome { cancelled: true, ..Default::default() }); }
            let refs = list_refs(&c, &f.id)?;
            listed.push((f, refs));
        }
        if listed.iter().all(|(_, r)| r.is_empty()) { return Err("The account has no messages.".into()); }
        let root = make_dir(&target, &format!("Mail export {}", chrono::Local::now().format("%Y-%m-%d"))).map_err(|e| format!("Could not create the folder: {e}"))?;
        shown = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let mut fetch = |r: &MsgRef| c.download(&r.blob_id, "message.eml", "message/rfc822").and_then(|b| if b.len() > MAX_MESSAGE { Err("A message is too large.".into()) } else { Ok(b) });
        let r = export_tree(&listed, &root, mbox, &mut fetch, &CANCEL, progress);
        // only the folder this export made is ever removed again
        if !matches!(&r, Ok(o) if !o.cancelled) { let _ = std::fs::remove_dir_all(&root); }
        r
    })();
    let msg = match res {
        Ok(o) if skipped > 0 && !o.cancelled => format!("{}; {skipped} folders left out (nested too deep or in a loop)", summary(&o, &shown)),
        Ok(o) => summary(&o, &shown),
        Err(e) => return Err(format!("Could not export: {e}")),
    };
    Ok(msg)
}

pub fn export_folder(c: &Client, target: &std::path::Path, mailbox: &str, folder_name: &str, mbox: bool, progress: &mut dyn FnMut(usize, usize)) -> Result<String, String> {
    if RUNNING.swap(true, Ordering::AcqRel) { return Err("An export is already running.".into()); }
    let _running = RunningGuard;
    CANCEL.store(false, Ordering::Relaxed);
    let mut shown = target.to_path_buf();
    let res = (|| -> Result<Outcome, String> {
        let refs = list_refs(&c, &mailbox)?;
        if refs.is_empty() { return Err("The folder has no messages.".into()); }
        let mut fetch = |r: &MsgRef| c.download(&r.blob_id, "message.eml", "message/rfc822").and_then(|b| if b.len() > MAX_MESSAGE { Err("A message is too large.".into()) } else { Ok(b) });
        if mbox {
            // written beside the chosen file and moved over it at the end, so a cancel or a
            // failure never destroys a file the user chose to replace
            let mut part = target.to_path_buf().into_os_string();
            part.push(".part");
            let part = std::path::PathBuf::from(part);
            let file = std::fs::File::create(&part).map_err(|e| format!("Could not create the file: {e}"))?;
            let mut out = std::io::BufWriter::with_capacity(1 << 20, file);
            let r = export_mbox(&refs, &mut fetch, &mut out, &CANCEL, progress).and_then(|o| out.flush().map(|_| o).map_err(|e| e.to_string()));
            drop(out);
            match &r {
                Ok(o) if !o.cancelled => std::fs::rename(&part, &target).map_err(|e| { let _ = std::fs::remove_file(&part); format!("Could not write the file: {e}") })?,
                _ => { let _ = std::fs::remove_file(&part); }
            }
            r
        } else {
            // only a folder this export made is ever removed again
            let dir = make_dir(&target, &folder_name).map_err(|e| format!("Could not create the folder: {e}"))?;
            shown = dir.clone();
            let r = export_eml(&refs, &mut fetch, &dir, &CANCEL, progress);
            if !matches!(&r, Ok(o) if !o.cancelled) { let _ = std::fs::remove_dir_all(&dir); }
            r
        }
    })();
    let msg = match res {
        Ok(o) => summary(&o, &shown.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()),
        Err(e) => return Err(format!("Could not export: {e}")),
    };
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mailimport::{items_of, Item};

    fn kw(k: &[&str]) -> Vec<String> { k.iter().map(|s| s.to_string()).collect() }
    const AT: &str = "2020-05-05T10:11:12Z";

    #[test]
    fn capped_mail_download_calls_it_a_message() {
        let client = Client::fake("https://example.test", "A", &[], |_| Ok(vec![json!(["blob/download", {"text": "1234"}, "d"])]));
        assert_eq!(client.download_capped("A", "blob", "message/rfc822", 3), Err("Message is too large to export.".into()));
        assert_eq!(client.download_capped("A", "blob", "image/jpeg", 3), Err("Photo is too large.".into()));
    }

    #[test]
    fn moving_saved_retries_twice_and_rechecks_source_membership() {
        let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = reads.clone();
        let client = Client::fake("https://example.test", "A", &[], move |request| {
            let call = &request[0];
            let args = &call[1];
            let body = match call[0].as_str().unwrap() {
                "Mailbox/get" => json!({"list": [{"id": "dst", "role": "archive"}]}),
                "Email/get" => {
                    let n = count.fetch_add(1, Ordering::Relaxed);
                    assert_eq!(args["ids"], json!(["a", "b"]));
                    json!({"state": n.to_string(), "list": [
                        {"id": "a", "mailboxIds": { "src": n == 0 }},
                        {"id": "b", "mailboxIds": { "src": true }},
                        {"id": "unsaved", "mailboxIds": { "src": true }}
                    ]})
                }
                "Email/set" => {
                    let n = count.load(Ordering::Relaxed) - 1;
                    let update = if n == 0 { json!({"a": {"mailboxIds": {"dst": true}}, "b": {"mailboxIds": {"dst": true}}}) }
                        else { json!({"b": {"mailboxIds": {"dst": true}}}) };
                    assert_eq!(args["update"], update);
                    assert_eq!(args["ifInState"], n.to_string());
                    if n < 2 { return Ok(vec![json!(["error", {"type": "stateMismatch"}, call[2]])]); }
                    json!({"updated": {"b": null}})
                }
                method => panic!("Unexpected {method}"),
            };
            Ok(vec![json!([call[0], body, call[2]])])
        });
        assert_eq!(move_saved(&client, "src", &["a".into(), "b".into()], "archive"), Ok(1));
        assert_eq!(reads.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn envelope_line_is_utc_asctime() {
        assert_eq!(envelope_line(Some(AT), "\n"), "From mdmail-export Tue May  5 10:11:12 2020\n");
        assert_eq!(envelope_line(Some("2021-12-25T23:59:59+02:00"), "\r\n"), "From mdmail-export Sat Dec 25 21:59:59 2021\r\n");
        assert_eq!(envelope_line(None, "\n"), "From mdmail-export Thu Jan  1 00:00:00 1970\n");
        assert_eq!(envelope_line(Some("nonsense"), "\n"), "From mdmail-export Thu Jan  1 00:00:00 1970\n");
        assert!(crate::mailimport::is_envelope_line(envelope_line(Some(AT), "\n").as_bytes()));
    }

    #[test]
    fn state_headers_by_keyword() {
        assert_eq!(state_headers(&kw(&["$seen"]), "\n"), "Status: RO\n");
        assert_eq!(state_headers(&[], "\n"), "Status: O\n");
        assert_eq!(state_headers(&kw(&["$seen", "$answered", "$flagged", "$draft", "$label:work", "$hasattachment"]), "\r\n"),
            "Status: RO\r\nX-Status: AFT\r\nX-Keywords: $label:work\r\n");
    }

    #[test]
    fn from_lines_are_quoted_once_more() {
        let raw = b"Subject: a\n\nFrom me\n>From you\n>>From them\nFrom\nx From y\n";
        let e = mbox_entry(raw, &[], Some(AT));
        let t = String::from_utf8(e).unwrap();
        assert!(t.contains("\n>From me\n>>From you\n>>>From them\nFrom\nx From y\n"), "{t}");
        assert!(t.ends_with("\n\n"));
    }

    #[test]
    fn a_from_line_among_the_headers_is_quoted_too() {
        let e = mbox_entry(b"From: a@example.test\nFrom x\nSubject: s\n\nb\n", &[], Some(AT));
        let t = String::from_utf8(e).unwrap();
        assert!(t.contains("From: a@example.test\n>From x\n"), "{t}");
    }

    #[test]
    fn old_state_headers_are_replaced_including_folded_ones() {
        let raw = b"X-Keywords: old\n folded\nStatus: R\nSubject: s\nX-Mozilla-Status: 0001\n\nStatus: in body\n";
        let t = String::from_utf8(mbox_entry(raw, &kw(&["$flagged"]), Some(AT))).unwrap();
        assert!(!t.contains("old") && !t.contains("folded") && !t.contains("0001"), "{t}");
        assert!(t.contains("Status: O\nX-Status: F\nSubject: s\n\nStatus: in body\n"), "{t}");
    }

    #[test]
    fn crlf_messages_get_crlf_lines() {
        let raw = b"Subject: s\r\n\r\nFrom x\r\n";
        let t = mbox_entry(raw, &kw(&["$seen"]), Some(AT));
        assert!(t.starts_with(b"From mdmail-export Tue May  5 10:11:12 2020\r\nStatus: RO\r\nSubject: s\r\n\r\n>From x\r\n"));
        assert!(t.ends_with(b"\r\n\r\n"));
    }

    #[test]
    fn a_message_without_final_newline_ends_cleanly() {
        let t = mbox_entry(b"Subject: s\n\nno newline", &[], Some(AT));
        assert!(t.ends_with(b"no newline\n\n"));
    }

    #[test]
    fn names_are_safe() {
        assert_eq!(safe_name("a/b\\c:d", "x", 80), "a b c d");
        assert_eq!(safe_name("../../etc/passwd", "x", 80), "etc passwd");
        assert_eq!(safe_name("..", "x", 80), "x");
        assert_eq!(safe_name("  .hidden. ", "x", 80), "hidden");
        assert_eq!(safe_name("", "message", 60), "message");
        assert_eq!(safe_name("CON", "x", 80), "_CON");
        assert_eq!(safe_name("nul.txt", "x", 80), "_nul.txt");
        assert_eq!(safe_name("com1", "x", 80), "_com1");
        assert_eq!(safe_name("COM0", "x", 80), "COM0");
        assert_eq!(safe_name("console", "x", 80), "console");
        assert_eq!(safe_name("a\u{202E}gpj.exe\u{0}b", "x", 80), "a gpj.exe b");
        assert_eq!(safe_name("a\tb\nc", "x", 80), "a b c");
        assert_eq!(safe_name(&"x".repeat(500), "x", 60).len(), 60);
        // multi-byte characters are cut by characters and by bytes, never in the middle of one
        let long = safe_name(&"é".repeat(500), "x", 80);
        assert!(long.len() <= 150 && long.chars().all(|c| c == 'é'));
        let t = safe_name(&format!("{}...", "a".repeat(60)), "x", 60);
        assert_eq!(t, "a".repeat(60));
    }

    #[test]
    fn eml_names_are_numbered_and_never_collide() {
        assert_eq!(eml_name(1, "Hello: world"), "00001 Hello world.eml");
        assert_eq!(eml_name(12, ""), "00012 message.eml");
        assert_ne!(eml_name(1, "same"), eml_name(2, "same"));
        // a device name as subject is fine behind the number, a path is never produced
        assert!(!eml_name(3, "../../x").contains(['/', '\\']));
    }

    #[test]
    fn free_dir_avoids_existing_folders() {
        let base = std::env::temp_dir().join(format!("mdmail-export-test-{}", std::process::id()));
        std::fs::create_dir_all(base.join("Inbox")).unwrap();
        std::fs::create_dir_all(base.join("Inbox (2)")).unwrap();
        assert_eq!(free_dir(&base, "Inbox"), base.join("Inbox (3)"));
        assert_eq!(free_dir(&base, "../x"), base.join("x"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn make_dir_never_reuses_an_existing_folder() {
        let base = std::env::temp_dir().join(format!("mdmail-export-mk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("Inbox")).unwrap();
        std::fs::write(base.join("Inbox").join("keep.txt"), b"x").unwrap();
        let made = make_dir(&base, "Inbox").unwrap();
        assert_eq!(made, base.join("Inbox (2)"));
        assert!(base.join("Inbox").join("keep.txt").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_running_flag_is_cleared_by_a_panicking_thread() {
        RUNNING.store(true, Ordering::Relaxed);
        let h = std::thread::spawn(|| { let _g = RunningGuard; panic!("boom"); });
        assert!(h.join().is_err());
        assert!(!running());
    }

    fn msgs() -> Vec<(MsgRef, Vec<u8>)> {
        let mk = |n: usize, kws: &[&str], raw: &[u8]| (MsgRef { blob_id: format!("b{n}"), keywords: kw(kws), received_at: Some(AT.into()), subject: format!("Subject {n}") }, raw.to_vec());
        vec![
            mk(1, &["$seen"], b"Message-ID: <1@example.test>\nDate: Tue, 05 May 2020 10:11:12 +0000\nSubject: one\n\nHello\nFrom me to you\n>From quoted\n"),
            mk(2, &["$answered", "$flagged"], b"Message-ID: <2@example.test>\r\nSubject: two\r\n\r\nBody\r\n\r\nafter blank\r\n"),
            mk(3, &[], b"Message-ID: <3@example.test>\nSubject: three\n\nFrom\n"),
        ]
    }

    #[test]
    fn mbox_round_trips_through_the_import() {
        let list = msgs();
        let refs: Vec<MsgRef> = list.iter().map(|(r, _)| r.clone()).collect();
        let mut fetch = |r: &MsgRef| list.iter().find(|(x, _)| x.blob_id == r.blob_id).map(|(_, b)| b.clone()).ok_or("gone".to_string());
        let mut out = vec![];
        let mut seen = vec![];
        let o = export_mbox(&refs, &mut fetch, &mut out, &AtomicBool::new(false), &mut |d, t| seen.push((d, t))).unwrap();
        assert_eq!(o, Outcome { exported: 3, ..Default::default() });
        assert_eq!(seen, vec![(1, 3), (2, 3), (3, 3)]);
        let items: Vec<Item> = items_of("export.mbox", &out);
        assert_eq!(items.len(), 3);
        for (it, (r, raw)) in items.iter().zip(&list) {
            // the same bytes: the import drops the state headers the export added
            assert_eq!(&it.bytes, raw, "bytes of {}", r.subject);
            let mut got = it.keywords.clone();
            got.sort();
            let mut want = r.keywords.clone();
            want.sort();
            assert_eq!(got, want, "keywords of {}", r.subject);
        }
        assert_eq!(items[0].received_at.as_deref(), Some("2020-05-05T10:11:12Z"));
        // messages 2 and 3 have no Date header: the export's own envelope date is kept
        assert_eq!(items[1].received_at.as_deref(), Some("2020-05-05T10:11:12Z"));
        assert_eq!(items[2].received_at.as_deref(), Some("2020-05-05T10:11:12Z"));
    }

    #[test]
    fn a_receivedat_that_differs_from_the_date_header_survives() {
        let r = MsgRef { blob_id: "b".into(), keywords: vec![], received_at: Some("2021-03-04T05:06:07Z".into()), subject: "s".into() };
        let raw = b"Message-ID: <d@example.test>\nDate: Tue, 05 May 2020 10:11:12 +0000\nSubject: s\n\nb\n".to_vec();
        let mut fetch = |_: &MsgRef| Ok(raw.clone());
        let mut out = vec![];
        export_mbox(&[r], &mut fetch, &mut out, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!(items_of("x.mbox", &out)[0].received_at.as_deref(), Some("2021-03-04T05:06:07Z"));
    }

    #[test]
    fn eml_files_round_trip_byte_for_byte() {
        let list = msgs();
        let refs: Vec<MsgRef> = list.iter().map(|(r, _)| r.clone()).collect();
        let dir = std::env::temp_dir().join(format!("mdmail-export-eml-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut fetch = |r: &MsgRef| list.iter().find(|(x, _)| x.blob_id == r.blob_id).map(|(_, b)| b.clone()).ok_or("gone".to_string());
        let o = export_eml(&refs, &mut fetch, &dir, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!(o.exported, 3);
        let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        names.sort();
        assert_eq!(names, vec!["00001 Subject 1.eml", "00002 Subject 2.eml", "00003 Subject 3.eml"]);
        for (n, (_, raw)) in names.iter().zip(&list) {
            let bytes = std::fs::read(dir.join(n)).unwrap();
            assert_eq!(&bytes, raw);
            let items = items_of(n, &bytes);
            assert_eq!(items.len(), 1);
            assert_eq!(&items[0].bytes, raw);
        }
        // a second run into the same folder never overwrites
        assert!(export_eml(&refs, &mut fetch, &dir, &AtomicBool::new(false), &mut |_, _| {}).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folder_archive_only_returns_saved_ids_and_leaves_existing_parts_alone() {
        let dir = std::env::temp_dir().join(format!("mdmail-folder-archive-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("messages.zip");
        let other = dir.join("messages.zip.part");
        std::fs::write(&other, b"existing").unwrap();
        let entries = || msgs().into_iter().map(|(r, _)| (r.blob_id.clone(), r)).collect();
        let mut fetch = |r: &MsgRef| if r.blob_id == "b2" { Err("Missing blob".into()) } else { Ok(b"Subject: Sample\r\n\r\nBody\r\n".to_vec()) };
        let cancel = AtomicBool::new(false);
        let (out, ids) = save_archive(entries(), &target, false, &mut fetch, &cancel, &mut |_, _| {}).unwrap();
        assert_eq!((out.exported, out.failed), (2, 1));
        assert_eq!(ids, ["b1", "b3"]);
        let saved = std::fs::read(&target).unwrap();
        let names: Vec<_> = crate::zip::tests::read_back(&saved).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["00001 Subject 1.eml", "00003 Subject 3.eml"]);
        let out = save_archive(entries(), &target, false, &mut fetch, &cancel, &mut |_, _| cancel.store(true, Ordering::Relaxed)).unwrap();
        assert!(out.0.cancelled && out.1.is_empty());
        assert_eq!(std::fs::read(target).unwrap(), saved);
        assert_eq!(std::fs::read(other).unwrap(), b"existing");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failures_are_counted_and_the_rest_exported() {
        let list = msgs();
        let refs: Vec<MsgRef> = list.iter().map(|(r, _)| r.clone()).collect();
        let mut fetch = |r: &MsgRef| if r.blob_id == "b2" { Err("Download failed (404)".to_string()) } else { Ok(b"Subject: x\n\ny\n".to_vec()) };
        let mut out = vec![];
        let o = export_mbox(&refs, &mut fetch, &mut out, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!((o.exported, o.failed, o.first_error.as_deref()), (2, 1, Some("Download failed (404)")));
        assert_eq!(items_of("a.mbox", &out).len(), 2);
        assert_eq!(summary(&o, "x.mbox"), "Exported 2 messages to x.mbox, 1 not exported: Download failed (404)");
    }

    #[test]
    fn cancel_stops_before_the_next_message() {
        let list = msgs();
        let refs: Vec<MsgRef> = list.iter().map(|(r, _)| r.clone()).collect();
        let cancel = AtomicBool::new(false);
        let mut fetched = 0;
        let mut fetch = |_: &MsgRef| { fetched += 1; Ok(b"Subject: x\n\ny\n".to_vec()) };
        let mut out = vec![];
        let o = export_mbox(&refs, &mut fetch, &mut out, &cancel, &mut |done, _| if done == 1 { cancel.store(true, Ordering::Relaxed) }).unwrap();
        assert!(o.cancelled);
        assert_eq!((o.exported, fetched), (1, 1));
        assert_eq!(summary(&o, "x"), "Export cancelled");
    }

    #[test]
    fn a_failing_writer_ends_the_export() {
        struct Full;
        impl Write for Full { fn write(&mut self, _: &[u8]) -> std::io::Result<usize> { Err(std::io::Error::other("disk full")) } fn flush(&mut self) -> std::io::Result<()> { Ok(()) } }
        let refs = vec![msgs().remove(0).0];
        let mut fetch = |_: &MsgRef| Ok(b"Subject: x\n\ny\n".to_vec());
        let e = export_mbox(&refs, &mut fetch, &mut Full, &AtomicBool::new(false), &mut |_, _| {}).unwrap_err();
        assert!(e.contains("disk full"), "{e}");
    }

    fn mb(id: &str, name: &str, parent: Option<&str>, role: Option<&str>, order: i64) -> Value {
        json!({"id": id, "name": name, "parentId": parent, "role": role, "sortOrder": order})
    }

    #[test]
    fn plan_lists_parents_first_in_role_order_and_numbers_twins() {
        let boxes = vec![
            mb("t", "Trash", None, Some("trash"), 9),
            mb("z", "Zeta", None, None, 5),
            mb("i", "Inbox", None, Some("inbox"), 1),
            mb("c", "Kids", Some("z"), None, 1),
            mb("a", "a/b", None, None, 2),
            mb("a2", "A/B", None, None, 2),
            mb("o", "Orphan", Some("gone"), None, 7),
        ];
        let plan: Vec<(String, Vec<String>)> = folder_plan(&boxes).into_iter().map(|f| (f.id, f.path)).collect();
        let paths: Vec<String> = plan.iter().map(|(_, p)| p.join("/")).collect();
        assert_eq!(paths, ["Inbox", "Trash", "a b", "A B (2)", "Zeta", "Zeta/Kids", "Orphan"]);
        assert!(folder_plan(&[]).is_empty());
    }

    #[test]
    fn plan_names_are_safe_components() {
        let p = folder_plan(&[mb("1", "CON", None, None, 0), mb("2", "..", None, None, 1), mb("3", "", None, None, 2)]);
        for f in &p { assert!(f.path.iter().all(|c| !c.contains(['/', '\\', ':']) && !c.starts_with('.') && !c.is_empty()), "{f:?}"); }
        assert_eq!(p[0].path, ["_CON"]);
    }

    #[test]
    fn plan_survives_a_parent_cycle() {
        let p = folder_plan(&[mb("a", "A", Some("b"), None, 0), mb("b", "B", Some("a"), None, 0)]);
        assert!(p.is_empty());
    }

    fn r(subject: &str) -> MsgRef { MsgRef { blob_id: subject.into(), keywords: vec![], received_at: None, subject: subject.into() } }

    #[test]
    fn tree_writes_one_mbox_per_folder_with_messages() {
        let root = std::env::temp_dir().join(format!("mdmail-export-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let f = |id: &str, p: &[&str]| PlanFolder { id: id.into(), path: p.iter().map(|s| s.to_string()).collect() };
        let plan = vec![(f("1", &["Inbox"]), vec![r("a"), r("b")]), (f("2", &["Inbox", "Kids"]), vec![r("c")]), (f("3", &["Empty"]), vec![])];
        let mut fetch = |m: &MsgRef| Ok(format!("Subject: {}

body
", m.subject).into_bytes());
        let mut seen = vec![];
        let o = export_tree(&plan, &root, true, &mut fetch, &AtomicBool::new(false), &mut |d, t| seen.push((d, t))).unwrap();
        assert_eq!((o.exported, o.failed, o.cancelled), (3, 0, false));
        assert_eq!(seen.last(), Some(&(3, 3)));
        assert_eq!(items_of("Inbox.mbox", &std::fs::read(root.join("Inbox.mbox")).unwrap()).len(), 2);
        assert_eq!(items_of("Kids.mbox", &std::fs::read(root.join("Inbox").join("Kids.mbox")).unwrap()).len(), 1);
        assert!(!root.join("Empty.mbox").exists());
        assert!(!root.join("Inbox.mbox.part").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tree_as_eml_keeps_empty_folders_and_cancel_leaves_no_part() {
        let root = std::env::temp_dir().join(format!("mdmail-export-tree-eml-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let f = |id: &str, p: &[&str]| PlanFolder { id: id.into(), path: p.iter().map(|s| s.to_string()).collect() };
        let plan = vec![(f("1", &["Inbox"]), vec![r("a")]), (f("3", &["Empty"]), vec![])];
        let mut fetch = |_: &MsgRef| Ok(b"Subject: x

y
".to_vec());
        let o = export_tree(&plan, &root, false, &mut fetch, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!(o.exported, 1);
        assert!(root.join("Inbox").join("00001 a.eml").exists());
        assert!(root.join("Empty").is_dir());
        // a cancel during the first mbox removes its .part and stops before the next folder
        let cancel = AtomicBool::new(false);
        let plan = vec![(f("1", &["One"]), vec![r("a"), r("b")]), (f("2", &["Two"]), vec![r("c")])];
        let o = export_tree(&plan, &root, true, &mut fetch, &cancel, &mut |d, _| if d == 1 { cancel.store(true, Ordering::Relaxed) }).unwrap();
        assert!(o.cancelled);
        assert!(!root.join("One.mbox").exists() && !root.join("One.mbox.part").exists() && !root.join("Two.mbox").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_named_like_another_ones_mbox_file_is_renamed() {
        let p = folder_plan(&[mb("1", "Inbox", None, None, 0), mb("2", "Inbox.mbox", None, None, 1)]);
        assert_eq!(p[0].path, ["Inbox"]);
        assert_eq!(p[1].path, ["Inbox.mbox (2)"]);
    }
}
