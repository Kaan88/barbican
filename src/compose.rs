//! Composer: new / reply / reply-all / forward / edit draft, identities, Cc/Bcc,
//! attachments (upload), drafts, the checks before sending, and undo-send via EmailSubmission
//! HOLDFOR. The composer's own state (identities, attachments, threading, draft id) lives here;
//! its form fields are handed in as `Fields`.
use crate::jmap::{Attachment, Client, Outgoing};
use crate::rte::{self, model::{Block, Doc, Kind}};
use serde_json::Value;
use std::cell::RefCell;

#[derive(Default, Clone)]
struct State {
    attachments: Vec<Attachment>,
    /// Prefix already in the opened or last confirmed draft. Only additions after it can
    /// satisfy a missing part, including when a draft has several files of the same name.
    saved_attachment_count: usize,
    draft_id: Option<String>,
    draft_account: Option<String>,
    answering: Option<String>,
    forwarding: bool,
    in_reply_to: Vec<String>,
    references: Vec<String>,
    identities: Vec<String>,
    identity_ids: Vec<String>,
    identity_names: Vec<String>,
    /// The identity a template chose; it survives the identity list being fetched again.
    template_identity: Option<String>,
    /// (text, html) signature per identity.
    signatures: Vec<(String, String)>,
    kind_new: bool,
    sig_done: bool,
    /// Inline (cid) parts of the quoted original of a reply/forward, sent again when the quote keeps them.
    quoted_inline: Vec<(String, Attachment)>,
    reopened: bool,
    /// Bulwark's sub-address tag: From goes out as `user{delimiter}tag@domain` of the identity.
    sub_tag: String,
    recovered_sub_address: Option<String>,
}

/// The composer's form fields: what the user edits around the body.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fields {
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    /// Position in the From list (`from_list`).
    pub from_index: i32,
    pub plain: bool,
    pub read_receipt: bool,
    /// Importance (G-077): 1 high, -1 low, 0 normal (no header).
    pub priority: i8,
    pub classification: Option<crate::classification::Label>,
    /// Bulwark "Edit sender…": From typed as a name and an address.
    pub from_custom: bool,
    pub from_name: String,
    pub from_email: String,
    /// The tag toggles, one per tag of `tag_ids` (the sidebar's tags, in that order).
    pub tag_on: Vec<bool>,
    pub tag_ids: Vec<String>,
    /// What is typed in To, Cc and Bcc and not a chip yet ([`check_send`] commits it).
    pub typed: [String; 3],
    /// The answered message's attachments could not be copied in (`Composer::missing`): why. Part
    /// of the content (`content_key`), so the draft and the recovered copy are written again
    /// when it comes or goes.
    pub missing_attachments: Option<String>,
    pub missing_files: Vec<(String, usize)>,
}

impl Fields {
    /// Put what is typed in To, Cc and Bcc into chips (before sending, Bulwark).
    pub fn commit_typed(&mut self) {
        for (field, typed) in [&mut self.to, &mut self.cc, &mut self.bcc].into_iter().zip(self.typed.iter_mut()) {
            *field = crate::chips::commit(field, typed);
            typed.clear();
        }
    }
}

thread_local! {
    static ST: RefCell<State> = RefCell::new(State::default());
    /// Counts failed draft saves (and saves that could not start), so a waiting quit knows at once.
    static SAVE_FAILS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub fn save_failures() -> u64 { SAVE_FAILS.with(|f| f.get()) }

/// A draft save could not even start (no account): counted like a failed one.
pub fn note_save_failed() { SAVE_FAILS.with(|f| f.set(f.get() + 1)); }

/// Nothing worth keeping: no recipients, subject or attachments, and a body that is empty
/// apart from the signature mdmail put there.
pub fn is_blank(fields: &[&str], body: &str, signatures: &[&str], attachments: usize) -> bool {
    if attachments > 0 || fields.iter().any(|f| !f.trim().is_empty()) { return false; }
    let mut rest = body.to_string();
    for s in signatures.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) { rest = rest.replace(s, ""); }
    rest.chars().all(|c| c.is_whitespace() || c == '-')
}

/// Whether the composer holds anything worth saving as a draft on quit.
pub fn composer_blank(f: &Fields) -> bool {
    ST.with(|s| {
        let s = s.borrow();
        let sigs: Vec<&str> = s.signatures.iter().map(|(t, _)| t.as_str()).collect();
        is_blank(&[&f.to, &f.cc, &f.bcc, &f.subject], &rte::to_text(), &sigs, s.attachments.len() + rte::inline_images().len())
    })
}

// The next reply quotes only this text (the body menu's "Reply quoting selection").
thread_local! {
    static QUOTE_NEXT: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// The next reply (or reply all) started quotes `text` alone, not the whole message; None takes
/// a pending one back (the reply did not start). Taken by [`start`] whatever it starts.
pub fn quote_only_next(text: Option<&str>) { QUOTE_NEXT.with(|q| *q.borrow_mut() = text.map(String::from)); }

/// Plain text as the quote's HTML: a block per line, escaped.
fn text_quote_html(text: &str) -> String {
    text.lines().map(|l| format!("<div>{}</div>", if l.is_empty() { "<br>".into() } else { rte::html::esc(l) })).collect()
}

/// The quoted original of `m` as HTML (cleaned) and text.
fn quoted_of(m: &Value) -> (String, String) {
    let (_, text) = crate::body_text(m);
    // an HTML-only message lists its HTML part as the text body too (RFC 8621 4.1.4): that
    // is markup, not text to quote
    let text = if text_is_html(m, &text) { String::new() } else { text };
    // JMAP lists a plain message's text/plain part as its htmlBody too: that is text, never markup
    let html = if is_plain_draft(m) { String::new() } else { cid_html(m) };
    if !html.trim().is_empty() {
        let h = rte::html::clean_quoted_html(&html);
        let t = if text.trim().is_empty() { rte::html::html_text_nested(&h) } else { text };
        (h, t)
    } else {
        (text_quote_html(&text), text)
    }
}

/// Bulwark formatRecipient: the bare address when there is no distinct name, otherwise
/// `Name <email>`, quoting (and escaping) the name only when it holds a special character.
pub fn format_recipient(name: &str, email: &str) -> String {
    let n = name.trim();
    if n.is_empty() || n.eq_ignore_ascii_case(email) { return email.to_string(); }
    if n.contains([',', '<', '>', '"', '@', ';', ':']) {
        format!("\"{}\" <{email}>", n.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        format!("{n} <{email}>")
    }
}

/// The subject of a reply: one "Re:", however many the original has ("Re: Re: x", "RE:", "Re[2]:",
/// "AW:", "SV:" ... all fold into one; Gmail and the others group a thread by the subject without them).
pub fn reply_subject(subj: &str) -> String { format!("Re: {}", strip_prefixes(subj, &["re", "aw", "sv", "antw", "vs", "odp", "res", "rv"])) }

/// The subject of a forward: one "Fwd:".
pub fn forward_subject(subj: &str) -> String { format!("Fwd: {}", strip_prefixes(subj, &["fwd", "fw", "wg", "tr", "rv", "enc"])) }

/// `subj` without leading "<word>:" / "<word>[n]:" prefixes of `words` (case-insensitive, any number).
fn strip_prefixes(subj: &str, words: &[&str]) -> String {
    let mut s = subj.trim();
    loop {
        let Some((head, rest)) = s.split_once(':') else { break };
        let w = head.trim().to_lowercase();
        let w = w.split('[').next().unwrap_or("");
        let counted = head.trim().contains('[') == head.trim().ends_with(']');
        if counted && words.contains(&w) { s = rest.trim_start(); } else { break; }
    }
    s.to_string()
}

/// How many ids a reply's References keeps: the thread's first and the newest ones (RFC 5322 3.6.4
/// leaves the cut to the client; an unbounded header grows with every round and mail servers refuse
/// long header lines).
const MAX_REFERENCES: usize = 12;

/// References of a reply: the parent's References (or, with none, its In-Reply-To: RFC 5322 3.6.4)
/// then its own Message-ID, each id once, the oldest cut when there are too many (the root stays).
pub fn thread_references(parent_refs: &[String], parent_in_reply_to: &[String], parent_id: Option<&str>) -> Vec<String> {
    let base = if parent_refs.is_empty() { parent_in_reply_to } else { parent_refs };
    let mut out: Vec<String> = vec![];
    for id in base.iter().map(String::as_str).chain(parent_id) {
        let id = id.trim().trim_matches(['<', '>']);
        if id.is_empty() { continue; }
        out.retain(|x| x != id);
        out.push(id.to_string());
    }
    if out.len() > MAX_REFERENCES {
        let root = out[0].clone();
        out.drain(..out.len() - (MAX_REFERENCES - 1));
        out.insert(0, root);
    }
    out
}

/// The HTML body with its original cid: image references (the reader swaps them for data: URIs).
fn cid_html(m: &Value) -> String {
    m["htmlBody"].as_array().map(|parts| parts.iter().filter_map(|p| {
        let pid = p["partId"].as_str()?;
        m["__cidBodyValues"][pid].as_str().or(m["bodyValues"][pid]["value"].as_str()).map(String::from)
    }).collect::<Vec<_>>().join("\n")).unwrap_or_default()
}

/// The cid parts of `m` that `html` references (Bulwark collectInlineImageCids).
fn inline_parts(m: &Value, html: &str) -> Vec<(String, Attachment)> {
    let cids = rte::html::cid_references(html);
    m["attachments"].as_array().map(|a| a.iter().filter_map(|a| {
        let cid = a["cid"].as_str()?.trim_matches(['<', '>']).to_string();
        cids.contains(&cid).then(|| (cid, Attachment {
            blob_id: a["blobId"].as_str().unwrap_or("").into(), name: a["name"].as_str().unwrap_or("image").into(),
            mime: a["type"].as_str().unwrap_or("application/octet-stream").into(), size: a["size"].as_u64().unwrap_or(0) as usize,
        }))
    }).collect()).unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ComposeKind { New, Reply, ReplyAll, Forward }

fn text_of(m: &Value) -> String {
    let (html, text) = crate::body_text(m);
    if text.trim().is_empty() { crate::html_to_text(&html) } else { text }
}

/// Whether the message's text body is its HTML part (no plain alternative).
fn text_is_html(m: &Value, text: &str) -> bool {
    let parts = m["textBody"].as_array().cloned().unwrap_or_default();
    if !parts.is_empty() && parts.iter().all(|p| p["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("text/html"))) { return true; }
    // parts without a type (the demo's): markup from the first character
    let t = text.trim_start().to_ascii_lowercase();
    parts.iter().all(|p| p["type"].is_null()) && (t.starts_with("<html") || t.starts_with("<!doctype") || t.starts_with("<body") || t.starts_with("<div"))
}

/// The short type badge on a composer attachment chip: the extension, upper case, at most 4 letters.
fn file_badge(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((_, e)) if !e.is_empty() && e.len() <= 4 && e.chars().all(|c| c.is_ascii_alphanumeric()) => e.to_ascii_uppercase(),
        _ => "FILE".into(),
    }
}

/// The identity a reply should come from: one of the user's own identities the message was
/// addressed to (exact address first, then the address without its sub-address tag, using
/// Bulwark's subAddressDelimiter), as Bulwark's findReplyIdentityId.
fn reply_identity(ids: &[Value], received: &[String]) -> Option<usize> {
    let delim = crate::settings::str_pref("subAddressDelimiter", "+");
    let base = |e: &str| -> String {
        let e = e.trim().to_lowercase();
        match e.split_once('@') {
            Some((local, dom)) if !delim.is_empty() => format!("{}@{dom}", local.split(delim.as_str()).next().unwrap_or(local)),
            _ => e,
        }
    };
    let emails: Vec<String> = ids.iter().map(|i| i["email"].as_str().unwrap_or("").trim().to_lowercase()).collect();
    for a in received {
        if let Some(i) = emails.iter().position(|e| *e == a.trim().to_lowercase()) { return Some(i); }
    }
    for a in received {
        let b = base(a);
        // prefer the untagged identity for a base match
        let hits: Vec<usize> = emails.iter().enumerate().filter(|(_, e)| base(e) == b).map(|(i, _)| i).collect();
        if let Some(i) = hits.iter().copied().find(|&i| base(&emails[i]) == emails[i]).or(hits.first().copied()) { return Some(i); }
    }
    None
}

/// The addresses in the topmost header `name` of `m` (a sender can add headers of their own
/// under the ones the servers on the way added; only the top one is the last server's).
fn top_header_addresses(m: &Value, name: &str) -> Vec<String> {
    let headers = m["headers"].as_array().cloned().unwrap_or_default();
    let Some(h) = headers.iter().find(|h| h["name"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(name))) else { return Vec::new() };
    let mut out: Vec<String> = vec![];
    for t in h["value"].as_str().unwrap_or("").split(|c: char| c.is_whitespace() || ",;<>\"'".contains(c)) {
        let a = t.trim().trim_end_matches('.');
        if a.contains('@') && !out.iter().any(|x| x.eq_ignore_ascii_case(a)) { out.push(a.to_string()); }
    }
    out
}

/// The address a forward reached the user from (Gmail's "forward a copy": the mail was sent to
/// the user's Gmail address, which forwarded it here). Gmail adds `X-Forwarded-To: <where it
/// went>` and `X-Forwarded-For: <the Gmail address> <where it went>`. Those headers are the
/// sender's to write as well, so a forward counts only when its destination is the user's own
/// (`own`: the login, an identity, or the topmost Delivered-To); then the X-Forwarded-For
/// addresses other than that destination are the user's too. Only the topmost header of each
/// kind is read.
fn forwarded_from(m: &Value, own: &[String]) -> Vec<String> {
    let fwd_for = top_header_addresses(m, "x-forwarded-for");
    let mut dest = top_header_addresses(m, "x-forwarded-to");
    // (a forward that names no X-Forwarded-To: its X-Forwarded-For ends with the destination)
    if dest.is_empty() && fwd_for.len() >= 2 { dest = fwd_for.last().cloned().into_iter().collect(); }
    let is_own = |a: &str| own.iter().any(|o| o.eq_ignore_ascii_case(a.trim()));
    if dest.is_empty() || !dest.iter().all(|d| is_own(d)) { return Vec::new(); }
    fwd_for.into_iter().filter(|a| !dest.iter().any(|d| d.eq_ignore_ascii_case(a))).collect()
}

/// Who Reply all to `m` goes to: (To, Cc) as (name, address). To is the Reply-To (else the
/// sender) and the original's To; Cc is its Cc. A message the user sent themselves is answered
/// to its own To and Cc (Gmail). Never back to the user: the login `me`, identities and other
/// addresses in `mine`, the alias the message was delivered to and the address a genuine forward reached
/// them from (`forwarded_from`). The composer and the reply bar's placeholder both use it.
pub fn reply_all_recipients(m: &Value, me: &str, mine: &[String]) -> (Vec<(String, String)>, Vec<(String, String)>) {
    let pair = |x: &Value| (x["name"].as_str().unwrap_or("").to_string(), x["email"].as_str().unwrap_or("").to_string());
    let own = own_in(m, me, mine);
    let mine_addr = |e: &str| own.iter().any(|o| o == &e.trim().to_lowercase());
    let seen = |list: &Vec<(String, String)>, e: &str| list.iter().any(|(_, x)| x.eq_ignore_ascii_case(e.trim()));
    let self_sent = m["from"].as_array().is_some_and(|a| a.iter().any(|x| x["email"].as_str().is_some_and(|e| !e.is_empty() && mine_addr(e))));
    let mut to: Vec<(String, String)> = vec![];
    let mut cc: Vec<(String, String)> = vec![];
    if !self_sent {
        let src = if m["replyTo"].as_array().is_some_and(|a| !a.is_empty()) { &m["replyTo"] } else { &m["from"] };
        for x in src.as_array().cloned().unwrap_or_default() {
            let e = x["email"].as_str().unwrap_or("");
            if !e.is_empty() && !mine_addr(e) && !seen(&to, e) { to.push(pair(&x)); }
        }
    }
    for x in m["to"].as_array().cloned().unwrap_or_default() {
        let e = x["email"].as_str().unwrap_or("");
        if !e.is_empty() && !mine_addr(e) && !seen(&to, e) { to.push(pair(&x)); }
    }
    for x in m["cc"].as_array().cloned().unwrap_or_default() {
        let e = x["email"].as_str().unwrap_or("");
        if !e.is_empty() && !mine_addr(e) && !seen(&to, e) && !seen(&cc, e) { cc.push(pair(&x)); }
    }
    (to, cc)
}

/// The address the receiving server delivered `m` to: the topmost header of the Delivered-To
/// family (Stalwart puts its own Delivered-To above everything the message came with, checked
/// on the local server; Postfix adds X-Original-To the same way). Lower ones, and other names
/// further down, are the sender's to write: they never make an address the user's.
fn trusted_delivery(m: &Value) -> Option<String> {
    const NAMES: [&str; 4] = ["delivered-to", "x-original-to", "x-delivered-to", "x-original-delivered-to"];
    let headers = m["headers"].as_array()?;
    let h = headers.iter().find(|h| h["name"].as_str().is_some_and(|x| NAMES.iter().any(|n| x.eq_ignore_ascii_case(n))))?;
    let v = h["value"].as_str().unwrap_or("");
    let addr = v.split_once('<').and_then(|(_, r)| r.split_once('>')).map(|(a, _)| a.to_string())
        .or_else(|| v.split(|c: char| c.is_whitespace() || ",;\"'".contains(c)).find(|t| t.contains('@')).map(String::from))?;
    let a = addr.trim().trim_end_matches('.').to_lowercase();
    a.contains('@').then_some(a)
}

/// The user's own addresses as far as answering `m` goes (Reply and Reply all alike): the login,
/// every identity, the address the receiving server delivered it to (`trusted_delivery`) and the
/// address a genuine forward reached them from (`forwarded_from`), lowercased.
fn own_in(m: &Value, me: &str, mine: &[String]) -> Vec<String> {
    let mut own: Vec<String> = std::iter::once(me.trim().to_lowercase()).chain(mine.iter().map(|a| a.trim().to_lowercase()))
        .chain(trusted_delivery(m)).filter(|a| !a.is_empty()).collect();
    let fwd = forwarded_from(m, &own);
    own.extend(fwd.into_iter().map(|a| a.to_lowercase()));
    own
}

/// Whether the user sent `m` themselves (Reply and Reply all then answer its recipients).
fn sent_by_me(m: &Value, me: &str, mine: &[String]) -> bool {
    let own = own_in(m, me, mine);
    m["from"].as_array().is_some_and(|a| a.iter().any(|x| x["email"].as_str().is_some_and(|e| !e.is_empty() && own.iter().any(|o| o.eq_ignore_ascii_case(e.trim())))))
}

/// Addresses in Delivered-To and the like (Bulwark deliveryAddresses), in header priority: they
/// choose the identity a reply is sent from (never who it goes to: `trusted_delivery`).
fn delivery_addresses(m: &Value) -> Vec<String> {
    const NAMES: [&str; 4] = ["delivered-to", "x-original-to", "x-delivered-to", "x-original-delivered-to"];
    let headers = m["headers"].as_array().cloned().unwrap_or_default();
    let mut out: Vec<String> = vec![];
    for n in NAMES {
        for h in headers.iter().filter(|h| h["name"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(n))) {
            let v = h["value"].as_str().unwrap_or("");
            let addr = v.split_once('<').and_then(|(_, r)| r.split_once('>')).map(|(a, _)| a.to_string())
                .or_else(|| v.split(|c: char| c.is_whitespace() || ",;\"'".contains(c)).find(|t| t.contains('@')).map(String::from));
            if let Some(a) = addr.map(|a| a.trim().trim_end_matches('.').to_string()).filter(|a| a.contains('@')) {
                if !out.iter().any(|x| x.eq_ignore_ascii_case(&a)) { out.push(a); }
            }
        }
    }
    out
}

/// What decides a reply's From (Bulwark email-composer + lib/reply-identity).
#[derive(Default, Clone)]
pub struct ReplyFrom {
    /// The original's sender, when the user sent it (keep sending as that identity).
    self_sent: Option<String>,
    /// To/Cc/Bcc of the original.
    recipients: Vec<String>,
    /// Delivered-To and friends.
    delivered: Vec<String>,
    /// Other addresses can match the user without becoming an inferred From override.
    other_addresses: Vec<String>,
    /// Forwards never take the catch-all match.
    forward: bool,
    /// Display names the original gave its recipients (lowercased address, name): the name a
    /// catch-all From override takes (Bulwark resolveReplyFrom overrideName).
    names: Vec<(String, String)>,
    /// A re-opened draft's From: its identity, or a From override when no identity has it.
    draft_from: Option<(String, String)>,
}

impl ReplyFrom {
    pub(crate) fn draft_sender(&self) -> Option<&str> {
        self.draft_from.as_ref().map(|(_, address)| address.as_str())
    }
}

fn domain_of(e: &str) -> String { e.rsplit_once('@').map(|(_, d)| d.to_lowercase()).unwrap_or_default() }

/// Bulwark resolveReplyFrom's catch-all step (replyIdentityMatch "domain"): an address on one
/// of the user's domains that is no identity picks the first identity on that domain (the
/// anchor it is sent through) and becomes the From override. Returns (anchor, address).
fn catch_all_identity(emails: &[String], received: &[String]) -> Option<(usize, String)> {
    let owned: Vec<String> = emails.iter().map(|e| domain_of(e)).filter(|d| !d.is_empty()).collect();
    let hit = received.iter().find(|r| {
        let r = r.trim().to_lowercase();
        !emails.contains(&r) && owned.contains(&domain_of(&r))
    })?;
    let anchor = emails.iter().position(|e| domain_of(e) == domain_of(hit)).unwrap_or(0);
    Some((anchor, hit.trim().to_string()))
}

/// Identity for a reply/forward, in Bulwark's order: the identity that sent a self-sent
/// original; one of the user's own identities in To/Cc/Bcc; with autoSelectReplyIdentity (not
/// on forwards) a catch-all address on a user's domain (replyIdentityMatch "domain"), which
/// also rewrites From to that address; then Delivered-To; else None (the default identity).
/// The second value is the From override as (name, email).
pub(crate) fn resolve_reply_identity(ids: &[Value], r: &ReplyFrom, auto: bool, match_mode: &str) -> Option<(usize, Option<(String, String)>)> {
    let emails: Vec<String> = ids.iter().map(|i| i["email"].as_str().unwrap_or("").trim().to_lowercase()).collect();
    if let Some((name, email)) = &r.draft_from {
        // a draft keeps its sender: the identity with that name and address (two identities may
        // share an address), else the one with that address, else a From override
        let want = email.trim().to_lowercase();
        let named = ids.iter().position(|i| i["email"].as_str().unwrap_or("").trim().to_lowercase() == want && i["name"].as_str().unwrap_or("").trim() == name.trim());
        if let Some(i) = named.filter(|_| !name.trim().is_empty()) { return Some((i, None)); }
        return match reply_identity(ids, std::slice::from_ref(email)).filter(|&i| emails[i] == want) {
            Some(i) => Some((i, None)),
            None if email.contains('@') => {
                let anchor = emails.iter().position(|e| domain_of(e) == domain_of(email)).unwrap_or(0);
                Some((anchor, Some((name.clone(), email.trim().to_string()))))
            }
            None => None,
        };
    }
    if let Some(s) = &r.self_sent {
        if let Some(i) = reply_identity(ids, std::slice::from_ref(s)) { return Some((i, None)); }
    }
    let eligible = |address: &String| {
        let address = address.trim().to_lowercase();
        !r.other_addresses.contains(&address) || emails.contains(&address)
    };
    let recipients: Vec<_> = r.recipients.iter().filter(|a| eligible(a)).cloned().collect();
    let delivered: Vec<_> = r.delivered.iter().filter(|a| eligible(a)).cloned().collect();
    if let Some(i) = reply_identity(ids, &recipients) { return Some((i, None)); }
    if auto && !r.forward && match_mode == "domain" {
        if let Some((i, email)) = catch_all_identity(&emails, &recipients).or_else(|| catch_all_identity(&emails, &delivered)) {
            let name = r.names.iter().find(|(e, _)| *e == email.to_lowercase()).map(|(_, n)| n.clone()).unwrap_or_default();
            return Some((i, Some((name, email))));
        }
    }
    reply_identity(ids, &delivered).map(|i| (i, None))
}

/// Take the identities just read for the composing account (`username`, `base`: the
/// signed-in login, to put its own first) and pick the one the message comes from. Returns
/// the From position and, for a catch-all match or a re-opened draft's own sender, the From
/// override as (name, email).
pub fn set_identities(username: &str, _base: &str, ids: &[Value], reply: &ReplyFrom) -> (usize, Option<(String, String)>) {
    // the user's order: the login's own first, the default sender in front (Bulwark)
    set_ordered_identities(&crate::identities::ordered(ids, username, None), reply)
}

pub fn set_ordered_identities(ids: &[Value], reply: &ReplyFrom) -> (usize, Option<(String, String)>) {
    let sigs: Vec<(String, String)> = ids.iter().map(|i| (i["textSignature"].as_str().unwrap_or("").to_string(), i["htmlSignature"].as_str().unwrap_or("").to_string())).collect();
    let list: Vec<String> = ids.iter().map(|i| {
        let (n, e) = (i["name"].as_str().unwrap_or(""), i["email"].as_str().unwrap_or(""));
        if n.is_empty() { e.to_string() } else { format!("{n} <{e}>") }
    }).collect();
    ST.with(|s| { let mut s = s.borrow_mut(); s.identities = list.clone(); s.identity_ids = ids.iter().map(|i| i["id"].as_str().unwrap_or("").to_string()).collect(); s.identity_names = ids.iter().map(|i| i["name"].as_str().unwrap_or("").to_string()).collect(); s.signatures = sigs; });
    // default to the first in the user's order (the default sender, else the signed-in
    // address's own identity), as Bulwark does
    let p = crate::settings::Settings::load();
    let resolved = resolve_reply_identity(ids, reply, p.bool("autoSelectReplyIdentity", false), &p.str("replyIdentityMatch", "domain"));
    let idx = resolved.as_ref().map(|r| r.0).unwrap_or(0);
    let idx = ST.with(|s| s.borrow().template_identity.clone()).and_then(|t| identity_position(&t)).unwrap_or(idx);
    // Bulwark: the catch-all rewrite (or a draft's own sender) turns From into a
    // name and an address to edit, sent through the anchor identity
    (idx, resolved.and_then(|r| r.1))
}

/// The From list as shown: each identity, with the sub-address tag applied when there is one
/// (Bulwark shows every option sub-addressed).
pub fn from_list() -> Vec<String> {
    let (list, tag) = ST.with(|s| { let s = s.borrow(); (s.identities.clone(), s.sub_tag.clone()) });
    let delim = crate::identities::delimiter();
    list.iter().map(|x| with_tag(x, &tag, &delim)).collect()
}

/// From as shown on the draft, including the exact subaddress recovered from a local copy.
pub fn shown_from(index: usize) -> String {
    let recovered = ST.with(|s| s.borrow().recovered_sub_address.clone());
    let label = from_list().get(index).cloned().unwrap_or_default();
    match recovered {
        Some(address) => match label.rsplit_once('<') {
            Some((name, _)) => format!("{name}<{address}>"),
            None => address,
        },
        None => label,
    }
}

/// "Name <user@x>" with the address sub-addressed by `tag`.
fn with_tag(entry: &str, tag: &str, delim: &str) -> String {
    if tag.is_empty() { return entry.to_string(); }
    match entry.rsplit_once('<') {
        Some((n, e)) => format!("{n}<{}>", crate::identities::generate_sub_address(e.trim_end_matches('>').trim(), tag, delim)),
        None => crate::identities::generate_sub_address(entry.trim(), tag, delim),
    }
}

/// The address of identity `from_index` of the From list (without a sub-address tag).
pub fn from_address(from_index: i32) -> String {
    let from = ST.with(|s| s.borrow().identities.get(from_index.max(0) as usize).cloned()).unwrap_or_default();
    from.rsplit_once('<').map(|(_, e)| e.trim_end_matches('>').trim().to_string()).unwrap_or_else(|| from.trim().to_string())
}

/// Where a From the user chose (`addr`, its address) is in a freshly read identity list: the
/// identity with that address, wherever the list now puts it; `None` when no identity has it
/// any more (then the reply's own pick applies, and the From row says so). Addresses compare
/// without case.
pub fn chosen_index(list: &[String], addr: &str) -> Option<usize> {
    let want = addr.trim().to_lowercase();
    if want.is_empty() { return None; }
    list.iter().position(|x| {
        let e = x.rsplit_once('<').map(|(_, e)| e.trim_end_matches('>').trim()).unwrap_or(x.trim());
        e.to_lowercase() == want
    })
}

/// The chosen identity in a freshly read list: by its server id (`id`, in `ids`) when it is
/// still there, which tells apart two identities that share one address; else by its address
/// (`chosen_index`); `None` when neither is found.
pub fn chosen_identity(list: &[String], ids: &[String], id: &str, addr: &str) -> Option<usize> {
    (!id.is_empty()).then(|| ids.iter().position(|x| x == id)).flatten().filter(|i| *i < list.len()).or_else(|| chosen_index(list, addr))
}

/// `chosen_identity` over the identities read now.
pub fn identity_by(id: &str, addr: &str) -> Option<usize> {
    let (list, ids) = ST.with(|s| { let s = s.borrow(); (s.identities.clone(), s.identity_ids.clone()) });
    chosen_identity(&list, &ids, id, addr)
}

/// The server id of identity `i` of the list read now ("" when unknown).
pub fn identity_id_at(i: usize) -> String { ST.with(|s| s.borrow().identity_ids.get(i).cloned().unwrap_or_default()) }

/// Set (or with "" remove) the sub-address tag of the message being written.
pub fn set_sub_tag(tag: &str) {
    ST.with(|s| {
        let mut state = s.borrow_mut();
        state.sub_tag = tag.to_owned();
        state.recovered_sub_address = None;
    });
}

/// The full From address kept with a recovered draft. It does not depend on whether identities
/// have loaded yet or the delimiter changed since the draft was written.
pub fn restore_sub_address(address: Option<String>) {
    ST.with(|s| s.borrow_mut().recovered_sub_address = address);
}

/// The sub-address tag of the message being written.
pub fn sub_tag() -> String { ST.with(|s| s.borrow().sub_tag.clone()) }

/// Insert the signature of identity `from_index` once (as rich blocks), following Bulwark's
/// signature settings. True when it was inserted (the signature a message starts with is no
/// edit: the caller rebases autosave).
pub fn apply_signature(from_index: i32) -> bool {
    let prefs = crate::settings::Settings::load();
    let ((text, html), new, done) = ST.with(|s| {
        let s = s.borrow();
        // a typed sender (index -1) has no identity, so no signature
        (usize::try_from(from_index).ok().and_then(|i| s.signatures.get(i)).cloned().unwrap_or_default(), s.kind_new, s.sig_done)
    });
    if done || (text.trim().is_empty() && rte::html::html_text(&html).trim().is_empty()) { return false; }
    let enabled = if new { prefs.bool("signatureNewMailEnabled", true) } else { prefs.bool("signatureReplyForwardEnabled", true) };
    if !enabled { return false; }
    let mut sig: Vec<Block> = vec![];
    if prefs.bool("signatureSeparatorEnabled", true) { sig.push(Block::para("-- ")); }
    if !rte::html::html_text(&html).trim().is_empty() { sig.extend(rte::html::import(&html)); }
    else { sig.extend(rte::html::import_text(text.trim_end())); }
    for block in &mut sig { block.signature = true; }
    let above = prefs.str("signaturePosition", "below_quote") == "above_quote";
    rte::with(|e| {
        let blocks = &mut e.doc.blocks;
        // the reply header line before the quoted block, if any
        let q = blocks.iter().position(|b| matches!(b.kind, Kind::Quoted { .. }));
        let at = match q {
            Some(qi) if above => { let h = if qi > 0 && !blocks[qi - 1].is_empty() { qi - 1 } else { qi }; sig.push(Block::para("")); h }
            _ => { sig.insert(0, Block::para("")); blocks.len() }
        };
        let at = at.min(blocks.len());
        for (k, b) in sig.into_iter().enumerate() { blocks.insert(at + k, b); }
        e.doc.fix();
    });
    for b in rte::doc().blocks { if let Kind::Image(img) = &b.kind { rte::register_image(img); } }
    ST.with(|s| s.borrow_mut().sig_done = true);
    true
}

/// The text of identity `i`'s signature (its HTML one as text when it has no text one).
pub fn signature_text(i: usize) -> String {
    let (text, html) = identity_signature(i).unwrap_or_default();
    if text.trim().is_empty() { rte::html::html_text(&html) } else { text }
}

/// The two forms of the signature, when the sender's identity is available.
pub(crate) fn identity_signature(i: usize) -> Option<(String, String)> {
    ST.with(|s| s.borrow().signatures.get(i).cloned())
}

/// Bulwark "Edit sender…": From becomes a name and an address to type, starting from identity
/// `from_index`'s: (name, email).
pub fn from_override_start(from_index: i32) -> (String, String) {
    let cur = ST.with(|s| s.borrow().identities.get(from_index.max(0) as usize).cloned()).unwrap_or_default();
    match cur.rsplit_once('<') {
        Some((n, e)) => (n.trim().to_string(), e.trim_end_matches('>').trim().to_string()),
        None => (String::new(), cur.trim().to_string()),
    }
}

/// A new composer: forget the previous one's state (the identity list stays: its addresses, ids,
/// names and signatures together, so an identity is found again by its id) and its confirmed
/// send warnings. Autosave is reset by the caller (`autosave::reset_leftover` when a save is
/// still in flight).
pub fn reset() {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        let keep = (std::mem::take(&mut s.identities), std::mem::take(&mut s.identity_ids), std::mem::take(&mut s.identity_names), std::mem::take(&mut s.signatures));
        *s = State::default();
        (s.identities, s.identity_ids, s.identity_names, s.signatures) = keep;
    });
    clear_acks();
    rte::set_doc(Doc::default());
}

/// Bulwark replyUnderMessage (default on): a reply or forward docks under the message it
/// answers, which stays readable above it; a new message, a re-opened draft, or a reply with
/// no message open (or to a draft) takes the whole pane.
pub fn should_dock(setting: bool, is_new: bool, message_open: bool, is_draft: bool) -> bool {
    setting && !is_new && message_open && !is_draft
}

/// What a composer opens with: the fields to show (the body is already in the editor) and what
/// decides its From (for `set_identities`).
#[derive(Clone, Default)]
pub struct Opening {
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub reply: ReplyFrom,
}

/// Start a new message, a reply, reply-all or forward of `m`: resets the composer, puts the
/// quote into the editor and keeps the threading and carried attachments. `me`: the signed-in
/// login; `mine`: the login's sending identities.
pub fn start(kind: ComposeKind, m: Option<&Value>, me: &str, mine: &[String]) -> Opening {
    start_with_other_addresses(kind, m, me, mine, Vec::new())
}

pub fn start_for_login(kind: ComposeKind, m: Option<&Value>, me: &str, mine: &[String], login: &str) -> Opening {
    start_with_other_addresses(kind, m, me, mine, crate::other_addresses::for_login(login))
}

fn start_with_other_addresses(kind: ComposeKind, m: Option<&Value>, me: &str, mine: &[String], other_addresses: Vec<String>) -> Opening {
    let only = QUOTE_NEXT.with(|q| q.borrow_mut().take()).filter(|t| !t.trim().is_empty());
    reset();
    ST.with(|s| { let mut s = s.borrow_mut(); s.kind_new = matches!(kind, ComposeKind::New); s.template_identity = None; });
    let mut o = Opening::default();
    // replies and forwards come from the identity the message reached (Bulwark)
    o.reply = match (&kind, m) {
        (ComposeKind::Reply | ComposeKind::ReplyAll | ComposeKind::Forward, Some(m)) => {
            let sender = m["from"][0]["email"].as_str().unwrap_or("").to_string();
            let all: Vec<Value> = ["to", "cc", "bcc"].iter().flat_map(|k| m[*k].as_array().cloned().unwrap_or_default()).collect();
            ReplyFrom {
                self_sent: mine.iter().any(|a| a.eq_ignore_ascii_case(&sender)).then_some(sender),
                recipients: all.iter().filter_map(|x| x["email"].as_str().map(String::from)).collect(),
                delivered: delivery_addresses(m),
                other_addresses,
                forward: matches!(kind, ComposeKind::Forward),
                names: all.iter().filter_map(|x| Some((x["email"].as_str()?.trim().to_lowercase(), x["name"].as_str().unwrap_or("").trim().to_string()))).collect(),
                draft_from: None,
            }
        }
        _ => ReplyFrom::default(),
    };
    if let Some(m) = m {
        let me = me.to_lowercase();
        let subj = m["subject"].as_str().unwrap_or("").to_string();
        let who = { let (n, e) = (crate::mail::sender(m), m["from"][0]["email"].as_str().unwrap_or("")); if n.eq_ignore_ascii_case(e) || e.is_empty() { n } else { format!("{n} <{e}>") } };
        let date = crate::mail::parse_time(&m["receivedAt"]).map(|t| t.format("%a %d %b %Y, %H:%M").to_string()).unwrap_or_default();
        // the body menu's "Reply quoting selection": the selected text alone, shown open
        let only = only.filter(|_| matches!(kind, ComposeKind::Reply | ComposeKind::ReplyAll)).map(|t| t.trim_matches(['\r', '\n']).to_string());
        let (qhtml, qtext) = match &only { Some(t) => (text_quote_html(t), t.clone()), None => quoted_of(m) };
        let msgid = m["messageId"][0].as_str().map(String::from);
        let strs = |k: &str| -> Vec<String> { m[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default() };
        let refs = thread_references(&strs("references"), &strs("inReplyTo"), msgid.as_deref());
        let addr = |x: &Value| -> String {
            let (n, e) = (x["name"].as_str().unwrap_or(""), x["email"].as_str().unwrap_or(""));
            format_recipient(n, e)
        };
        match kind {
            ComposeKind::Forward => {
                let inline = inline_parts(m, &qhtml);
                o.subject = forward_subject(&subj);
                let blocks = vec![Block::para(""), Block::para("---------- Forwarded message ----------"),
                    Block::para(&format!("From: {who}\nDate: {date}\nSubject: {subj}")),
                    Block::new(Kind::Quoted { html: qhtml, text: qtext, open: true, cite: false })];
                rte::set_doc(Doc { blocks });
                // carry the original attachments
                let atts: Vec<Attachment> = m["attachments"].as_array().cloned().unwrap_or_default().iter()
                    .filter(|a| !inline.iter().any(|(_, i)| a["blobId"].as_str() == Some(i.blob_id.as_str()))).map(|a| Attachment {
                    blob_id: a["blobId"].as_str().unwrap_or("").into(), name: a["name"].as_str().unwrap_or("attachment").into(),
                    mime: a["type"].as_str().unwrap_or("application/octet-stream").into(), size: a["size"].as_u64().unwrap_or(0) as usize,
                }).collect();
                ST.with(|s| { let mut s = s.borrow_mut(); s.attachments = atts; s.saved_attachment_count = 0; s.quoted_inline = inline; s.forwarding = true; s.answering = m["id"].as_str().filter(|_| m["__jmap"].is_null()).map(String::from); });
            }
            ComposeKind::Reply | ComposeKind::ReplyAll => {
                let own: Vec<_> = mine.iter().chain(&o.reply.other_addresses).cloned().collect();
                let fmt = |v: Vec<(String, String)>| -> Vec<String> { v.iter().map(|(n, e)| format_recipient(n, e)).collect() };
                let (to, cc) = match kind {
                    ComposeKind::ReplyAll => { let (t, c) = reply_all_recipients(m, &me, &own); (fmt(t), fmt(c)) }
                    // Reply to the user's own message goes to the people it went to (Gmail)
                    _ if sent_by_me(m, &me, &own) => {
                        (fmt(reply_all_recipients(m, &me, &own).0), Vec::new())
                    }
                    _ => {
                        let src = if m["replyTo"].as_array().is_some_and(|a| !a.is_empty()) { &m["replyTo"] } else { &m["from"] };
                        (src.as_array().map(|a| a.iter().map(addr).collect::<Vec<String>>()).unwrap_or_default(), Vec::new())
                    }
                };
                o.to = to.join(", ");
                o.cc = cc.join(", ");
                o.subject = reply_subject(&subj);
                let inline = inline_parts(m, &qhtml);
                let blocks = vec![Block::para(""), Block::para(&format!("On {date}, {who} wrote:")),
                    Block::new(Kind::Quoted { html: qhtml, text: qtext, open: only.is_some(), cite: true })];
                rte::set_doc(Doc { blocks });
                ST.with(|s| {
                    let mut s = s.borrow_mut();
                    s.answering = m["id"].as_str().filter(|_| m["__jmap"].is_null()).map(String::from);
                    s.in_reply_to = msgid.into_iter().collect();
                    s.references = refs;
                    s.quoted_inline = inline;
                });
            }
            ComposeKind::New => {}
        }
    }
    o
}

/// Forward `m` as a message/rfc822 attachment (Bulwark lib/forward-as-attachment.ts), after
/// `start(ComposeKind::Forward, ..)`: the message's own blob is attached by blobId (no download
/// or upload), the body starts empty. False when the message has no blob to attach.
pub fn attach_original(m: &Value, name: &str) -> bool {
    let Some(blob) = m["blobId"].as_str().filter(|b| !b.is_empty()).map(String::from) else { return false };
    rte::set_doc(Doc { blocks: vec![Block::para("")] });
    let att = Attachment { blob_id: blob, name: name.into(), mime: "message/rfc822".into(), size: m["size"].as_u64().unwrap_or(0) as usize };
    ST.with(|s| { let mut s = s.borrow_mut(); s.attachments = vec![att]; s.saved_attachment_count = 0; s.quoted_inline.clear(); });
    true
}

/// What a saved draft is made of when it is re-opened: the body HTML with its original
/// `cid:` image references, the inline parts those references name, and the other attachments.
struct DraftBody {
    html: String,
    inline: Vec<(String, Attachment)>,
    attachments: Vec<Attachment>,
}

/// Split a saved draft into body, inline images and attachments. The body keeps its `cid:`
/// references (the reader's data: copy of it is not used), so every image is bound to its part
/// by Content-ID, never by position (Bulwark email-composer.tsx:1245 keeps inline parts, cid and
/// all, and tests them by `cid:` reference, not by order).
/// Whether message `m` has no HTML body (JMAP then lists its text/plain part as htmlBody).
/// A draft with no body at all (an empty or missing htmlBody) counts as plain.
pub fn is_plain_draft(m: &Value) -> bool {
    m["htmlBody"].as_array().is_none_or(|parts|
        parts.iter().all(|p| p["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("text/plain"))))
}

/// Whether the composer can open draft `m`: a plain one, or an HTML one the composer itself made
/// from a reply (its quote is the blockquote `rte::html::export` writes: the composer takes it
/// out of the text, and the text it shows is the rest).
pub fn composer_draft(m: &Value) -> bool {
    if crate::reader::displayed_truncated(m) { return false; }
    if is_plain_draft(m) { return true; }
    let html = cid_html(m);
    let cids = rte::html::image_cids(&html);
    let parts = inline_parts(m, &html);
    if cids.iter().any(|cid| !parts.iter().any(|(id, a)| id == cid && !a.blob_id.is_empty()
        && (a.mime.starts_with("image/") || (a.mime.eq_ignore_ascii_case("application/octet-stream")
            && (m["__cidImageMime"][cid].is_string() || raster_filename(&a.name)))))) {
        return false;
    }
    let blocks = rte::html::import_with_quotes(&rte::html::clean_draft_html(&html));
    let plain = |b: &Block| b.kind == Kind::Para && b.align == rte::model::Align::Left
        && b.runs.iter().all(|run| run.marks.is_plain());
    // Historical mdmail reply drafts keep their original quote island intact. The exact
    // exporter wrapper and plain text around it are required, including when the quote has CIDs.
    if rte::html::plain_quote_draft(&html)
        && blocks.iter().any(|b| matches!(b.kind, Kind::Quoted { .. }))
        && blocks.iter().all(|b| plain(b) || matches!(b.kind, Kind::Quoted { .. })) {
        return true;
    }
    if parts.is_empty() || !rte::html::plain_image_draft(&html) { return false; }
    blocks.iter().all(|b| plain(b) || matches!(&b.kind, Kind::Image(i)
        if i.cid.as_ref().is_some_and(|cid| parts.iter().any(|(id, _)| id == cid))))
        && cids.iter().all(|cid| blocks.iter().any(|b| matches!(&b.kind, Kind::Image(i) if i.cid.as_ref() == Some(cid))))
}

fn draft_body(m: &Value) -> DraftBody {
    // a plain-text draft: JMAP lists its text/plain part as the HTML body too; read as HTML its
    // line breaks would be lost
    let plain_only = is_plain_draft(m);
    let html = if plain_only { String::new() } else { cid_html(m) };
    let html = if html.trim().is_empty() && !plain_only { crate::body_text(m).0 } else { html };
    let inline = inline_parts(m, &html);
    let attachments = m["attachments"].as_array().map(|all| all.iter().filter(|a| {
        !a["cid"].as_str().is_some_and(|c| inline.iter().any(|(id, _)| id == c.trim_matches(['<', '>'])))
    }).map(|a| Attachment {
        blob_id: a["blobId"].as_str().unwrap_or("").into(), name: a["name"].as_str().unwrap_or("attachment").into(),
        mime: a["type"].as_str().unwrap_or("application/octet-stream").into(), size: a["size"].as_u64().unwrap_or(0) as usize,
    }).collect()).unwrap_or_default();
    DraftBody { html, inline, attachments }
}

/// The inline parts of a re-opened draft that are not editor images: those only a quoted original
/// (reply or forward) refers to. The editor never holds them, so they are kept for the next save
/// or send (Bulwark email-composer.tsx:1245 keeps every cid part of a re-opened draft, #849).
fn quoted_inline_of(doc: &Doc, inline: &[(String, Attachment)]) -> Vec<(String, Attachment)> {
    let is_image = |cid: &str| doc.blocks.iter().any(|b| matches!(&b.kind, Kind::Image(i) if i.cid.as_deref() == Some(cid)));
    inline.iter().filter(|(cid, _)| !is_image(cid) && doc.blocks.iter().any(|b| matches!(&b.kind,
        Kind::Quoted { html, .. } if rte::html::cid_references(html).contains(cid)))).cloned().collect()
}

/// The inline images a message goes out with: those of the editor that have an uploaded blob, then
/// the kept inline parts of a quoted original. Images still uploading have no blob and are left out.
fn outgoing_inline(images: Vec<(String, Option<String>, String, String, usize)>, quoted: &[(String, Attachment)]) -> Vec<(String, Attachment)> {
    let uploaded = images.into_iter().filter_map(|(cid, blob, mime, name, size)|
        Some((cid, Attachment { blob_id: blob?, name, mime, size })));
    crate::jmap::unique_inline(uploaded.chain(quoted.iter().cloned()))
}

/// Importance takes precedence when a producer sets both headers (Outlook and mdmail).
pub fn draft_priority(m: &Value) -> i8 {
    let headers = m["headers"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    match crate::reader::header(headers, "Importance").as_deref().map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("high") => return 1,
        Some("low") => return -1,
        Some("normal") => return 0,
        _ => {}
    }
    let p = crate::reader::header(headers, "X-Priority");
    match p.as_deref().map(str::trim).and_then(|v| v.as_bytes().first()) {
        Some(b'1' | b'2') => 1,
        Some(b'4' | b'5') => -1,
        _ => 0,
    }
}

/// Re-open a saved draft for editing: resets the composer and puts the draft into it. Returns the
/// fields and the inline images whose bytes are still to be downloaded for display
/// (`rte::set_image_bytes`).
pub fn start_draft(m: &Value) -> (Opening, Vec<(String, Attachment)>) {
    reset();
    ST.with(|s| s.borrow_mut().sig_done = true);
    let from = &m["from"][0];
    let draft_from = from["email"].as_str().map(|e| (from["name"].as_str().unwrap_or("").to_string(), e.to_string()));
    let join = |k: &str| m[k].as_array().map(|a| a.iter().map(|x| {
        let (n, e) = (x["name"].as_str().unwrap_or(""), x["email"].as_str().unwrap_or(""));
        format_recipient(n, e)
    }).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let o = Opening {
        to: join("to"), cc: join("cc"), bcc: join("bcc"),
        subject: m["subject"].as_str().unwrap_or("").to_string(),
        reply: ReplyFrom { draft_from, ..Default::default() },
    };
    let plan = draft_body(m);
    let blocks = if plan.html.trim().is_empty() { rte::html::import_text(&text_of(m)) } else { rte::html::import_with_quotes(&rte::html::clean_draft_html(&plan.html)) };
    let mut doc = Doc { blocks };
    let header = crate::jmap::SIGNATURE_HEADER;
    let direct = m[format!("header:{header}:asText")].as_str().map(str::to_owned);
    let value = direct.or_else(|| crate::reader::header(m["headers"].as_array()?, header));
    if let Some((start, end)) = value.as_deref().and_then(|v| v.trim().split_once('-')) {
        if let (Ok(start), Ok(end)) = (start.parse(), end.parse()) {
            rte::html::restore_signature_lines(&mut doc, (start, end));
        }
    }
    let quoted = bind_inline(&mut doc, &plan.inline);
    // Parts only the quoted original refers to stay in the original, with their own blobs.
    rte::set_doc(doc);
    // inline images stay in the body under their own cid (Bulwark email-composer.tsx:1245 keeps the
    // cid parts of a re-opened draft, cid and all); the bytes are fetched for display
    let mut fetch = vec![];
    for (cid, a) in plan.inline.into_iter().filter(|(c, _)| !quoted.iter().any(|(q, _)| q == c)) {
        fetch.push((cid, a));
    }
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.attachments = plan.attachments;
        s.saved_attachment_count = s.attachments.len();
        s.quoted_inline = quoted;
        s.reopened = true;
        s.draft_id = m["id"].as_str().map(String::from);
        s.draft_account = m["__draftAccount"].as_str().map(String::from);
        s.in_reply_to = m["inReplyTo"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        s.references = m["references"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    });
    (o, fetch)
}

/// The composer opened a saved or recovered draft.
pub fn reopened() -> bool { ST.with(|s| s.borrow().reopened) }

pub fn quote_has_inline_images(quote: Option<&str>) -> bool {
    let Some(html) = quote else { return false };
    ST.with(|s| {
        let s = s.borrow();
        !s.quoted_inline.is_empty()
            && rte::html::cid_references(html).iter().any(|cid| s.quoted_inline.iter().any(|(id, _)| id == cid))
    })
}

/// Bind the image blocks in an imported draft or recovery entry to its stored MIME parts.
pub fn bind_inline(doc: &mut Doc, inline: &[(String, Attachment)]) -> Vec<(String, Attachment)> {
    for block in &mut doc.blocks {
        let Kind::Image(image) = &mut block.kind else { continue };
        let Some((_, part)) = inline.iter().find(|(cid, _)| image.cid.as_ref() == Some(cid)) else { continue };
        image.blob_id = Some(part.blob_id.clone());
        image.mime = part.mime.clone();
        image.name = part.name.clone();
        image.size = part.size;
    }
    quoted_inline_of(doc, inline)
}

/// The message the composer would send (or save) now.
pub fn outgoing(f: &Fields) -> Outgoing {
    ST.with(|s| {
        let s = s.borrow();
        let from = usize::try_from(f.from_index).ok().and_then(|i| s.identities.get(i)).cloned().unwrap_or_default();
        let from_email = from.rsplit_once('<').map(|(_, e)| e.trim_end_matches('>').to_string()).unwrap_or(from);
        let (missing_attachments, missing_files) = crate::recovery::draft_missing(
            f.missing_attachments.as_deref(), &f.missing_files, &s.attachments[s.saved_attachment_count..],
        );
        Outgoing {
            operation_scope: None,
            mail_account: s.draft_account.clone(),
            from: from_email,
            // contact groups go out as their members, IDN domains in ASCII form
            to: crate::recipients::expand_for_send(&f.to),
            cc: crate::recipients::expand_for_send(&f.cc),
            bcc: crate::recipients::expand_for_send(&f.bcc),
            subject: f.subject.clone(),
            text: rte::to_text(),
            html: (!f.plain).then(rte::to_html),
            // the quote's own images go with it only while the quote is in the message
            inline: if f.plain { vec![] } else { outgoing_inline(rte::inline_images(), &quoted_inline_of(&rte::doc(), &s.quoted_inline)) },
            attachments: s.attachments.clone(),
            in_reply_to: s.in_reply_to.clone(),
            references: s.references.clone(),
            answering: s.answering.clone(),
            forwarding: s.forwarding,
            replaces_draft: s.draft_id.clone(),
            identity_id: usize::try_from(f.from_index).ok().and_then(|i| s.identity_ids.get(i)).cloned().filter(|x| !x.is_empty()),
            missing_attachments,
            missing_files,
            draft_signature: rte::html::signature_lines(&rte::doc()),
            hold_seconds: 0,
            send_at: None,
            read_receipt: f.read_receipt,
            priority: f.priority.clamp(-1, 1),
            classification: f.classification,
            // the composer's tag menu lists the sidebar's tags, in that order
            keywords: f.tag_ids.iter().zip(&f.tag_on).filter(|(_, on)| **on).map(|(id, _)| format!("$label:{id}")).collect(),
            from_override: (f.from_custom && f.from_email.contains('@'))
                .then(|| (f.from_name.trim().to_string(), f.from_email.trim().to_string())),
            // a typed sender replaces the tag (Bulwark: the helper is hidden with the override)
            sub_address: if f.from_custom { None } else {
                s.recovered_sub_address.clone().or_else(|| {
                    if s.sub_tag.is_empty() { return None; }
                    let base = s.identities.get(f.from_index as usize).cloned().unwrap_or_default();
                    let base = base.rsplit_once('<').map(|(_, e)| e.trim_end_matches('>').trim().to_string()).unwrap_or(base);
                    Some(crate::identities::generate_sub_address(&base, &s.sub_tag, &crate::identities::delimiter()))
                }).filter(|a| a.contains('@'))
            },
        }
    })
}

/// A cheap fingerprint of the composer (editor version and the fields), to notice changes.
pub fn cheap_key(f: &Fields) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    rte::with(|e| e.version).hash(&mut h);
    (&f.to, &f.cc, &f.bcc, &f.subject).hash(&mut h);
    (f.from_index, f.plain, f.read_receipt, f.priority, f.classification).hash(&mut h);
    (f.from_custom, &f.from_name, &f.from_email).hash(&mut h);
    ST.with(|s| { let s = s.borrow(); (&s.sub_tag, &s.recovered_sub_address).hash(&mut h); });
    (&f.tag_on, &f.missing_attachments, &f.missing_files).hash(&mut h);
    ST.with(|s| {
        let s = s.borrow();
        for attachment in &s.attachments { (&attachment.name, &attachment.mime, attachment.size, &attachment.blob_id).hash(&mut h); }
        for (cid, attachment) in &s.quoted_inline { (cid, &attachment.blob_id).hash(&mut h); }
    });
    h.finish()
}

/// What a draft would hold, hashed (Bulwark compares this before each autosave).
/// Part blob IDs distinguish different bytes with the same attachment metadata.
pub fn content_key(f: &Fields) -> u64 {
    use std::hash::{Hash, Hasher};
    let o = outgoing(f);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&o.from, &o.to, &o.cc, &o.bcc, &o.subject, o.html.as_ref().unwrap_or(&o.text)).hash(&mut h);
    (&o.from_override, &o.sub_address, &o.identity_id).hash(&mut h);
    for attachment in &o.attachments { (&attachment.name, &attachment.mime, attachment.size, &attachment.blob_id).hash(&mut h); }
    for (cid, attachment) in &o.inline { (cid, &attachment.blob_id).hash(&mut h); }
    (&o.keywords, o.read_receipt, o.priority, o.classification, &o.missing_attachments, &o.missing_files, o.draft_signature).hash(&mut h);
    h.finish()
}

/// What a draft opened again says when its answered message's attachments were not copied in.
pub const MISSING_AGAIN: &str = "the attachments of the message this answers were not copied into this account when it was written";

fn missing_header(m: &Value) -> Option<&str> {
    m[format!("header:{}:asText", crate::jmap::MISSING_HEADER)].as_str()
        .or_else(|| m["headers"].as_array()?.iter()
            .find(|h| h["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(crate::jmap::MISSING_HEADER)))?["value"].as_str())
        .map(str::trim).filter(|value| !value.is_empty())
}

pub fn missing_files(m: &Value) -> Vec<(String, usize)> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    let Some(encoded) = missing_header(m).and_then(|header| header.strip_prefix("v1:")) else { return Vec::new(); };
    let encoded: String = encoded.split_ascii_whitespace().collect();
    URL_SAFE_NO_PAD.decode(encoded).ok()
        .and_then(|json| serde_json::from_slice(&json).ok()).unwrap_or_default()
}

/// The draft's missing-file warning. Older markers carry only a generic warning.
pub fn missing_mark(m: &Value) -> Option<String> {
    missing_header(m)?;
    Some(crate::recovery::attachment_warning(&missing_files(m)).unwrap_or_else(|| MISSING_AGAIN.into()))
}

/// Upload files to attach (picked or dropped): the attachments made, and the error that stopped
/// the run (the files before it are kept). Add them with `add_attachments`.
pub fn upload_files(c: &Client, files: Vec<std::path::PathBuf>) -> (Vec<Attachment>, Option<String>) {
    let mut added = vec![];
    for f in files {
        let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
        let mime = mime_for(&name);
        match std::fs::read(&f).map_err(|e| e.to_string()).and_then(|b| c.upload(b, mime)) {
            Ok((blob_id, size)) => added.push(Attachment { blob_id, name, mime: mime.into(), size }),
            Err(e) => return (added, Some(e)),
        }
    }
    (added, None)
}

pub fn add_attachments(v: Vec<Attachment>) { ST.with(|s| s.borrow_mut().attachments.extend(v)); }

pub fn confirm_saved_attachments() {
    ST.with(|s| { let mut s = s.borrow_mut(); s.saved_attachment_count = s.attachments.len(); });
}

/// The answered message's parts that are blobs of its own account: the attachments a forward
/// carries and the inline pictures of the quote. Taken out of the composer (they are put back by
/// [`put_carried`] once they are blobs of the account that sends).
pub fn take_carried() -> (Vec<Attachment>, Vec<(String, Attachment)>) {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.saved_attachment_count = 0;
        (std::mem::take(&mut s.attachments), std::mem::take(&mut s.quoted_inline))
    })
}

/// Parts of [`take_carried`] back in the composer, as blobs of the account that sends.
pub fn put_carried(atts: Vec<Attachment>, inline: Vec<(String, Attachment)>) {
    ST.with(|s| { let mut s = s.borrow_mut(); s.attachments.extend(atts); s.quoted_inline.extend(inline); })
}

/// The answered message is another account's (a unified row of another login or a shared
/// account): sending marks nothing here as answered or forwarded (its id here is another message).
pub fn not_answering() { ST.with(|s| s.borrow_mut().answering = None); }

/// The composer's attachments as (name, size as shown, type badge).
pub fn attachment_rows() -> Vec<(String, String, String)> {
    ST.with(|s| s.borrow().attachments.iter().map(|a| (a.name.clone(), crate::human_size(a.size as u64), file_badge(&a.name))).collect())
}

/// The name of composer attachment `i`.
pub fn attachment_name(i: usize) -> Option<String> {
    ST.with(|s| s.borrow().attachments.get(i).map(|a| a.name.clone()))
}

/// Rename composer attachment `i` (Bulwark renameAttachment): the new name goes out with the
/// message and into the draft; the content and its type stay as they are.
pub fn rename_attachment(i: usize, name: &str) {
    ST.with(|s| { if let Some(a) = s.borrow_mut().attachments.get_mut(i) { a.name = name.to_string(); } });
}

pub fn remove_attachment(i: usize) {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        if i < s.attachments.len() {
            s.attachments.remove(i);
            if i < s.saved_attachment_count { s.saved_attachment_count -= 1; }
        }
    });
}

fn raster_filename(name: &str) -> bool {
    matches!(mime_for(name), "image/png" | "image/jpeg" | "image/gif" | "image/webp")
}

pub fn raster_mime(bytes: &[u8]) -> Option<&'static str> {
    match image::guess_format(bytes).ok()? {
        image::ImageFormat::Png => Some("image/png"),
        image::ImageFormat::Jpeg => Some("image/jpeg"),
        image::ImageFormat::Gif => Some("image/gif"),
        image::ImageFormat::WebP => Some("image/webp"),
        _ => None,
    }
}

pub fn mime_for(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("").to_lowercase().as_str() {
        "pdf" => "application/pdf", "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif",
        "webp" => "image/webp", "svg" => "image/svg+xml", "txt" => "text/plain", "csv" => "text/csv", "html" | "htm" => "text/html",
        "zip" => "application/zip", "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel", "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint", "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "ics" => "text/calendar", "eml" => "message/rfc822", "mp3" => "audio/mpeg", "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
}

/// Bulwark lib/placeholder-check findUnfilledPlaceholders (English words): template fields
/// ({{name}}), bracketed fill-ins ([TIME], [Your Name], [insert date]), TODO-style markers
/// and circle stand-ins (〇〇). The subject is only checked for template fields.
pub fn find_placeholders(subject: &str, body: &str) -> Vec<String> {
    let mut found: Vec<String> = vec![];
    let mut add = |s: &str| { if !found.iter().any(|f| f == s) { found.push(s.to_string()); } };
    fn templates(t: &str, add: &mut dyn FnMut(&str)) {
        let mut rest = t;
        while let Some(i) = rest.find("{{") {
            let after = &rest[i + 2..];
            let Some(j) = after.find("}}") else { break };
            let inner = &after[..j];
            let name = inner.split(':').next().unwrap_or("").trim();
            if !inner.contains('\n') && !inner.contains('{') && !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || "_.-".contains(c)) {
                add(&rest[i..i + 2 + j + 2]);
            }
            rest = &after[j + 2..];
        }
    }
    templates(subject, &mut add);
    templates(body, &mut add);
    // brackets: plain, full-width and lenticular
    let chars: Vec<(usize, char)> = body.char_indices().collect();
    let mut k = 0;
    while k < chars.len() {
        let (start, c) = chars[k];
        if matches!(c, '[' | '［' | '【') {
            if let Some(e) = (k + 1..chars.len().min(k + 45)).find(|&e| matches!(chars[e].1, ']' | '］' | '】' | '[' | '［' | '【' | '\n')) {
                if matches!(chars[e].1, ']' | '］' | '】') {
                    let end = chars[e].0 + chars[e].1.len_utf8();
                    let inner: String = chars[k + 1..e].iter().map(|x| x.1).collect();
                    let link = body[end..].starts_with('(');
                    if !link && is_fill_in(&inner, c == '[') { add(&body[start..end]); k = e + 1; continue; }
                }
            }
        }
        k += 1;
    }
    for w in body.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        if ["TODO", "TBD", "TBA", "TBC", "FIXME", "XXX"].contains(&w) { add(w); }
    }
    let circles: String = body.chars().filter(|c| matches!(c, '〇' | '○' | '◯')).collect();
    if circles.chars().count() >= 2 {
        // only runs of two or more
        let mut run = String::new();
        for ch in body.chars().chain(std::iter::once(' ')) {
            if matches!(ch, '〇' | '○' | '◯') { run.push(ch); } else { if run.chars().count() >= 2 { add(&run.clone()); } run.clear(); }
        }
    }
    found
}

/// [CAPS], [Title Words] (1-3 capitalised words) or a prompt like [your name] / [insert date].
fn is_fill_in(inner: &str, ascii_bracket: bool) -> bool {
    let n = inner.chars().count();
    let caps = ascii_bracket && (2..=30).contains(&n)
        && inner.chars().next().is_some_and(|c| c.is_uppercase() || c.is_ascii_digit())
        && inner.chars().last().is_some_and(|c| c.is_uppercase() || c.is_ascii_digit())
        && inner.chars().all(|c| c.is_uppercase() || c.is_ascii_digit() || " _./-".contains(c))
        && inner.chars().filter(|c| c.is_uppercase()).count() >= 2;
    let words: Vec<&str> = inner.split(' ').collect();
    let title = ascii_bracket && (1..=3).contains(&words.len()) && words.iter().all(|w| {
        let mut cs = w.chars();
        cs.next().is_some_and(|c| c.is_uppercase()) && cs.clone().count() >= 1 && cs.all(|c| c.is_lowercase() || "'’-".contains(c))
    });
    let lower = inner.to_lowercase();
    let prompt = n <= 46 && ["your ", "insert ", "enter ", "add "].iter().any(|p| lower.starts_with(p) && lower.len() > p.len());
    caps || title || prompt
}

/// What the user asked for when the warning was raised: send now, or schedule at that time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Intent { Send, Schedule(i64) }

/// How to confirm a held warning for this action. The plain Send button sends immediately, so a warning
/// raised for a scheduled send must point at the Schedule send control instead.
fn retry_advice(intent: Intent) -> &'static str {
    match intent {
        Intent::Send => "Press Send again to send anyway.",
        Intent::Schedule(_) => "Choose Schedule send again for the same time to schedule anyway.",
    }
}

/// Composer checks Bulwark runs before sending (attachment reminder, empty subject, placeholders).
fn pre_send_warning(o: &Outgoing, prefs: &crate::settings::Settings, intent: Intent) -> Option<String> {
    if prefs.bool("emptySubjectWarningEnabled", true) && o.subject.trim().is_empty() {
        return Some(format!("The subject is empty. {}", retry_advice(intent)));
    }
    if prefs.bool("placeholderWarningEnabled", true) {
        // only what the user wrote: not the quoted original
        let body: String = o.text.lines().filter(|l| !l.starts_with('>')).collect::<Vec<_>>().join("\n");
        let found = find_placeholders(&o.subject, &body);
        if !found.is_empty() {
            return Some(format!("Still to fill in: {}. {}", found.join(", "), retry_advice(intent)));
        }
    }
    if prefs.bool("attachmentReminderEnabled", true) && o.attachments.is_empty() {
        let body: String = o.text.lines().filter(|l| !l.starts_with('>')).collect::<Vec<_>>().join(" ").to_lowercase();
        if ["attached", "attachment", "enclosed", "anbei", "ekte", "ek'te", "pièce jointe", "adjunto"].iter().any(|k| body.contains(k)) {
            return Some(format!("You mention an attachment but none is attached. {}", retry_advice(intent)));
        }
    }
    None
}

/// Bulwark external-recipient-confirm.tsx: its own stage after the composer's own checks (ORDER 40),
/// so another warning confirmed first never hides the list of outside recipients. Off unless the
/// setting is on (decisions.md D-262). `mine`: the user's own addresses.
fn external_warning(o: &Outgoing, prefs: &crate::settings::Settings, intent: Intent, mine: &[String]) -> Option<String> {
    crate::trust::recipient_warning(prefs.bool(crate::trust::RECIPIENT_CONFIRM_KEY, false), &o.to, &o.cc, &o.bcc, &crate::trust::own_domains(mine), retry_advice(intent))
}

/// Which check raised the warning the user has just seen.
/// In the order they run: a confirmed stage also covers the ones before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Stage { Builtin, External }

thread_local! {
    /// The last pre-send warning, the draft (fingerprint) and the action it was raised for. Pressing Send
    /// again for the same draft AND the same action acknowledges that stage; any change to either makes the
    /// check run again, so a hold from a scheduling attempt never authorises a plain Send (or another time).
    static HELD: std::cell::Cell<Option<(u64, Intent, Stage)>> = const { std::cell::Cell::new(None) };
    /// The draft (fingerprint) "Send this message now?" was asked for: the next Send of it goes on,
    /// whatever the status line says by then (an autosave rewrites it).
    static CONFIRM_ASKED: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Forget every confirmed send warning (a new or reset composer, and "Back to editing" in the
/// send warnings dialog: the next Send asks again).
pub fn clear_acks() {
    HELD.with(|h| h.set(None));
    CONFIRM_ASKED.with(|c| c.set(None));
}

fn draft_fingerprint(o: &Outgoing) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&o.to, &o.cc, &o.bcc, &o.subject, &o.text).hash(&mut h);
    for a in &o.attachments { a.name.hash(&mut h); }
    h.finish()
}

/// The staged send gate: built-in warnings first, then the outside-recipient list. A stage the user already
/// confirmed for this exact draft is skipped, later stages still run (a confirmed empty-subject warning
/// does not skip the outside list).
fn gate(held: Option<(u64, Intent, Stage)>, fp: u64, intent: Intent, builtin: impl FnOnce() -> Option<String>, external: impl FnOnce() -> Option<String>) -> Result<(), (Stage, String)> {
    let acked = held.filter(|(f, a, _)| *f == fp && *a == intent).map(|(_, _, s)| s);
    let pending = |s: Stage| acked.is_none_or(|a| a < s);
    if pending(Stage::Builtin) {
        if let Some(w) = builtin() { return Err((Stage::Builtin, w)); }
    }
    if pending(Stage::External) {
        if let Some(w) = external() { return Err((Stage::External, w)); }
    }
    Ok(())
}

/// The user has seen a warning for exactly this draft and this action.
fn acknowledged(fp: u64, intent: Intent) -> bool {
    HELD.with(|h| h.get()).is_some_and(|(f, a, _)| f == fp && a == intent)
}

/// What a press of Send (or a scheduled time) leads to.
#[derive(Clone)]
pub enum SendCheck {
    /// A draft save is on its way: the send is queued behind it (it replaces that draft).
    Queued,
    /// Not sent: the status line to show (a warning to confirm, or what is wrong).
    Stop(String),
    /// Send this message now (`send_at` set for a scheduled one), held for `delay` seconds of undo.
    Go(Outgoing, u64),
}

/// Bulwark's checks before a message goes out, staged: recipients, sendConfirmation, the
/// composer's warnings, then outside recipients. `at`: the scheduled time (Unix ms) or None to
/// send now; `status`: the status line shown now (a second press after "Press Send again to send."
/// confirms). What is typed in the recipient fields is committed to chips first (`f` changes:
/// show its fields again).
pub fn check_send(f: &mut Fields, prefs: &crate::settings::Settings, at: Option<i64>, _status: &str) -> SendCheck {
    let intent = at.map_or(Intent::Send, Intent::Schedule);
    if crate::autosave::in_flight() {
        // the draft is being saved: send once it is, so the send replaces that draft
        crate::autosave::queue(match at { Some(t) => crate::autosave::Queued::Schedule(t), None => crate::autosave::Queued::Send });
        return SendCheck::Queued;
    }
    if !f.plain && rte::inline_images().iter().any(|i| i.1.is_none()) {
        return SendCheck::Stop("Wait for the images to finish uploading.".into());
    }
    f.commit_typed();
    let all = crate::recipients::parse_list(&format!("{}, {}, {}", f.to, f.cc, f.bcc));
    let bad = crate::recipients::invalid_addresses(&all);
    if !bad.is_empty() {
        // Bulwark validation.invalid_recipients: never send a malformed mailbox
        return SendCheck::Stop(format!("Not a valid address: {}", bad.join(", ")));
    }
    let mut o = outgoing(f);
    if crate::jmap::parse_addresses(&format!("{},{},{}", o.to, o.cc, o.bcc)).is_empty() {
        return SendCheck::Stop("Add at least one recipient.".into());
    }
    let fp = draft_fingerprint(&o);
    let warned = acknowledged(fp, intent);
    // picking a time is the confirmation for a scheduled send
    if at.is_none() && prefs.bool("sendConfirmation", false) && !warned && CONFIRM_ASKED.with(|c| c.get()) != Some(fp) {
        CONFIRM_ASKED.with(|c| c.set(Some(fp)));
        return SendCheck::Stop("Press Send again to send.".into());
    }
    o.read_receipt = o.read_receipt || prefs.bool("requestReadReceiptDefault", false);
    if let Some(h) = o.html.as_mut() { *h = rte::html::without_marks(h); }
    let held = HELD.with(|h| h.get());
    let verdict = gate(held, fp, intent, || pre_send_warning(&o, prefs, intent), || external_warning(&o, prefs, intent, &crate::identity_addresses()));
    if let Err((stage, w)) = verdict {
        HELD.with(|h| h.set(Some((fp, intent, stage))));
        return SendCheck::Stop(w);
    }
    let delay = prefs.prefs.get("sendDelaySeconds").and_then(|v| v.as_u64()).unwrap_or(5);
    clear_acks();
    o.send_at = at;
    // undo send holds a message sent now; a scheduled one is held until its time instead
    if at.is_none() { o.hold_seconds = delay; }
    SendCheck::Go(o, delay)
}

/// The toast after a scheduled send was accepted.
pub fn scheduled_toast(at: i64) -> String {
    let when = chrono::DateTime::from_timestamp_millis(at).map(|d| d.with_timezone(&chrono::Local))
        .map(|d| crate::schedule::label(d, crate::settings::str_pref("timeFormat", "24h") == "12h", chrono::Local::now()))
        .unwrap_or_default();
    format!("Scheduled to send at {when}")
}

/// What an explicit save (or Close, `close`) does with content `key`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveStep {
    /// A save is on its way: this one is queued behind it.
    Queued,
    /// Closed before anything was typed: nothing is kept (Bulwark).
    Nothing,
    /// Autosave already stored all of it.
    AlreadySaved,
    /// Save now.
    Save,
}

pub fn save_step(close: bool, key: u64) -> SaveStep {
    if crate::autosave::in_flight() {
        crate::autosave::queue(crate::autosave::Queued::Save(close));
        return SaveStep::Queued;
    }
    let has_draft = ST.with(|s| s.borrow().draft_id.is_some());
    if close && !has_draft && crate::autosave::unedited(key) { return SaveStep::Nothing; }
    if has_draft && crate::autosave::is_saved(key) { return SaveStep::AlreadySaved; }
    SaveStep::Save
}

/// Whether the debounced save may run now: no image is still uploading and the composer holds
/// something (a recipient, a subject, text or an attachment).
pub fn worth_autosaving(f: &Fields) -> bool {
    if !f.plain && rte::inline_images().iter().any(|i| i.1.is_none()) { return false; }
    !(crate::recipients::parse_list(&format!("{},{},{}", f.to, f.cc, f.bcc)).is_empty()
        && f.subject.trim().is_empty() && rte::to_text().trim().is_empty() && ST.with(|s| s.borrow().attachments.is_empty()))
}

/// What settling the identity (the list just read) does to the autosave's view of a composer
/// nothing was typed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settle {
    /// The server's copy (if any) already has this From: the new content counts as unedited and
    /// as saved.
    Rebase,
    /// The last save went out with no From (the server chose the identity): leave the baseline
    /// and the saved content as they are, so the new From is a change the next save writes.
    SaveAgain,
}

pub fn settle_after_identities(saved_without_from: bool) -> Settle {
    if saved_without_from { Settle::SaveAgain } else { Settle::Rebase }
}

/// Whether the composer holds anything worth keeping on this machine (`recovery`): a recipient,
/// a subject, text or an attachment. Unlike `worth_autosaving` it does not wait for inline images
/// still uploading: the words are kept meanwhile.
pub fn worth_keeping(f: &Fields) -> bool {
    !(crate::recipients::parse_list(&format!("{},{},{}", f.to, f.cc, f.bcc)).is_empty()
        && f.subject.trim().is_empty() && rte::to_text().trim().is_empty() && ST.with(|s| s.borrow().attachments.is_empty()))
}

/// A save of this composer stored draft `id` (the next save replaces it). `gen`: the autosave
/// generation the save began in (`autosave::begin_save`); a save of a composer that was replaced
/// meanwhile is not this composer's draft (false: ignored).
pub fn set_draft_id(id: &str, gen: u64) -> bool {
    if crate::autosave::gen() != gen { return false; }
    ST.with(|s| s.borrow_mut().draft_id = Some(id.to_string()));
    true
}

/// Discard: the draft to destroy on the server, forgotten here.
pub fn take_draft_id() -> Option<String> {
    ST.with(|s| {
        let mut state = s.borrow_mut();
        state.draft_account = None;
        state.draft_id.take()
    })
}

pub(crate) fn draft_account() -> Option<String> { ST.with(|s| s.borrow().draft_account.clone()) }

pub(crate) fn set_draft_location(draft: &crate::jmap::DraftLocation, gen: u64) {
    if set_draft_id(&draft.id, gen) {
        ST.with(|s| s.borrow_mut().draft_account = Some(draft.account.clone()));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_plain_equivalent_cid_drafts_enter_the_plain_composer() {
        let mut message = serde_json::json!({
            "htmlBody": [{"partId":"h","type":"text/html"}],
            "attachments": [{"cid":"logo@example.test","blobId":"b1","type":"image/png"}]
        });
        let logo = "<img src=\"cid:logo@example.test\" alt=\"Logo\">";
        for (body, allowed) in [
            (format!("<p>Welcome</p><p>{logo}</p>"), true),
            (format!("<p><strong>Welcome</strong></p><p>{logo}</p>"), false),
            (format!("<p style=\"padding-left:24px\">Welcome</p>{logo}"), false),
            (format!("<p><a href=\"https://example.test\">Welcome</a></p>{logo}"), false),
            (format!("<table><tr><td>Welcome {logo}</td></tr></table>"), false),
            (format!("<h2>Welcome</h2><ul><li>One</li></ul>{logo}"), false),
            (format!("<blockquote type=\"cite\">Welcome</blockquote>{logo}"), false),
        ] {
            message["bodyValues"]["h"]["value"] = serde_json::json!(body);
            assert_eq!(composer_draft(&message), allowed, "{body}");
        }
        message["bodyValues"]["h"]["value"] = serde_json::json!(logo);
        message["attachments"] = serde_json::json!([]);
        assert!(!composer_draft(&message), "the missing image cannot round-trip");
    }

    #[test]
    fn a_plain_text_draft_keeps_its_lines() {
        let m = serde_json::json!({
            "id": "d1", "subject": "Hi", "to": [{"name": "", "email": "a@example.org"}],
            "textBody": [{"partId": "1", "type": "text/plain"}], "htmlBody": [{"partId": "1", "type": "text/plain"}],
            "bodyValues": {"1": {"value": "line one
line two

> quoted"}},
        });
        let (o, _) = start_draft(&m);
        assert_eq!(o.to, "a@example.org");
        let t = crate::rte::to_text();
        assert!(t.contains("line one
line two"), "{t:?}");
        assert_eq!(take_draft_id().as_deref(), Some("d1"));
    }

    #[test]
    fn a_draft_with_no_body_is_plain() {
        assert!(super::is_plain_draft(&serde_json::json!({"htmlBody": []})));
        assert!(super::is_plain_draft(&serde_json::json!({"subject": "x"})));
        assert!(!super::is_plain_draft(&serde_json::json!({"htmlBody": [{"partId": "1", "type": "text/html"}]})));
    }

    #[test]
    fn an_html_only_message_is_quoted_as_text_not_markup() {
        let m = serde_json::json!({
            "textBody": [{"partId": "1", "type": "text/html"}],
            "htmlBody": [{"partId": "1", "type": "text/html"}],
            "bodyValues": {"1": {"value": "<html><body><p>Hello <b>there</b></p></body></html>"}},
        });
        let (_, text) = super::quoted_of(&m);
        assert!(!text.contains('<'), "{text}");
        assert!(text.contains("Hello"), "{text}");
        // a real plain alternative is kept as it is
        let m = serde_json::json!({
            "textBody": [{"partId": "1", "type": "text/plain"}],
            "htmlBody": [{"partId": "2", "type": "text/html"}],
            "bodyValues": {"1": {"value": "Plain <words> here"}, "2": {"value": "<p>Plain</p>"}},
        });
        assert_eq!(super::quoted_of(&m).1, "Plain <words> here");
    }

    #[test]
    fn blank_drafts() {
        use super::is_blank;
        assert!(is_blank(&["", " ", "", ""], "", &[], 0));
        // only the signature mdmail inserted
        assert!(is_blank(&["", "", "", ""], "\n\n-- \nAda Lovelace\nExample Ltd\n", &["Ada Lovelace\nExample Ltd"], 0));
        assert!(!is_blank(&["ada@example.org", "", "", ""], "", &[], 0));
        assert!(!is_blank(&["", "", "", "Hi"], "", &[], 0));
        assert!(!is_blank(&["", "", "", ""], "Hello\n-- \nAda", &["Ada"], 0));
        assert!(!is_blank(&["", "", "", ""], "", &[], 1));
    }
    use super::*;
    use serde_json::json;

    #[test]
    fn recipients_round_trip() {
        assert_eq!(format_recipient("", "a@b.c"), "a@b.c");
        assert_eq!(format_recipient("a@b.c", "a@b.c"), "a@b.c");
        assert_eq!(format_recipient("Jane Doe", "j@d.o"), "Jane Doe <j@d.o>");
        let odd = format_recipient("Doe, \"J\"", "j@d.o");
        assert_eq!(odd, "\"Doe, \\\"J\\\"\" <j@d.o>");
        let back = crate::jmap::parse_addresses(&format!("{odd}, x@y.z"));
        assert_eq!(back.len(), 2);
        assert_eq!(back[0]["name"], "Doe, \"J\"");
        assert_eq!(back[0]["email"], "j@d.o");
    }

    #[test]
    fn quoted_inline_parts_use_cid_html() {
        let m = json!({"htmlBody": [{"partId": "1"}], "bodyValues": {"1": {"value": "<img src=\"data:image/png;base64,AA\">"}},
            "__cidBodyValues": {"1": "<img src=\"cid:i1@x\">"},
            "attachments": [{"cid": "<i1@x>", "blobId": "B1", "type": "image/png", "name": "a.png", "size": 3}, {"blobId": "B2", "name": "doc.pdf"}]});
        let h = cid_html(&m);
        assert!(h.contains("cid:i1@x"));
        let p = inline_parts(&m, &h);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].0, "i1@x");
        assert_eq!(p[0].1.blob_id, "B1");
    }

    /// A saved draft as the reader hands it over: the body shows data: copies of the images,
    /// `__cidBodyValues` keeps the cid: original. The parts are listed in another order than the
    /// body mentions them, so a match by position would swap the two images.
    fn saved_draft() -> Value {
        json!({"id": "D1", "htmlBody": [{"partId": "1"}],
            "bodyValues": {"1": {"value": "<p>Hi</p><img src=\"data:image/png;base64,QkJC\"><img src=\"data:image/png;base64,QUFB\">"}},
            "__cidBodyValues": {"1": "<p>Hi</p><img src=\"cid:b-2@example.test\"><img src=\"cid:a-1@example.test\">"},
            "attachments": [
                {"cid": "<a-1@example.test>", "blobId": "BLOB-A", "type": "image/png", "name": "a.png", "size": 3, "disposition": "inline"},
                {"cid": "<b-2@example.test>", "blobId": "BLOB-B", "type": "image/png", "name": "b.png", "size": 3, "disposition": "inline"},
                {"blobId": "BLOB-PDF", "type": "application/pdf", "name": "doc.pdf", "size": 10, "disposition": "attachment"}]})
    }

    /// The steps of `start_draft`, in the same order and through the same functions; the third
    /// item is what `start_draft` keeps as `quoted_inline`.
    fn reopen(m: &Value) -> (DraftBody, Doc, Vec<(String, Attachment)>) {
        let plan = draft_body(m);
        let doc = Doc { blocks: rte::html::import_with_quotes(&rte::html::clean_draft_html(&plan.html)) };
        let quoted = quoted_inline_of(&doc, &plan.inline);
        rte::with(|e| e.load(doc.clone()));
        for (cid, a) in &plan.inline { rte::set_image_info(cid, &a.blob_id, &a.mime, &a.name); }
        (plan, doc, quoted)
    }

    #[test]
    fn reopened_draft_restores_inline_images_by_cid() {
        let (plan, _, quoted) = reopen(&saved_draft());
        assert!(quoted.is_empty());
        // the cid: references stay in the body, the inline parts are not listed as attachments
        assert!(plan.html.contains("cid:a-1@example.test") && plan.html.contains("cid:b-2@example.test"));
        assert!(!plan.html.contains("data:image"), "the data: copy is not what gets edited");
        assert_eq!(plan.attachments.len(), 1);
        assert_eq!(plan.attachments[0].blob_id, "BLOB-PDF");
        // the editor holds both images, each bound to its own part, in body order
        let imgs = rte::inline_images();
        let got: Vec<(&str, Option<&str>, &str)> = imgs.iter().map(|(c, b, _, n, _)| (c.as_str(), b.as_deref(), n.as_str())).collect();
        assert_eq!(got, vec![
            ("b-2@example.test", Some("BLOB-B"), "b.png"),
            ("a-1@example.test", Some("BLOB-A"), "a.png"),
        ]);
    }

    #[test]
    fn editing_a_recovered_draft_keeps_the_saved_sub_address_without_identities() {
        reset();
        restore_sub_address(Some("ann+budget@example.test".into()));
        let mut fields = Fields { subject: "Original".into(), ..Fields::default() };
        assert_eq!(outgoing(&fields).sub_address.as_deref(), Some("ann+budget@example.test"));
        fields.subject = "Edited".into();
        assert_eq!(shown_from(0), "ann+budget@example.test");
        assert_eq!(outgoing(&fields).sub_address.as_deref(), Some("ann+budget@example.test"));
        fields.from_custom = true;
        assert!(outgoing(&fields).sub_address.is_none());
    }

    #[test]
    fn the_from_list_shows_the_sub_address() {
        assert_eq!(with_tag("Ann <ann@example.test>", "shop", "+"), "Ann <ann+shop@example.test>");
        assert_eq!(with_tag("ann@example.test", "shop", "-"), "ann-shop@example.test");
        assert_eq!(with_tag("Ann <ann@example.test>", "", "+"), "Ann <ann@example.test>");
    }

    #[test]
    fn resending_a_reopened_draft_keeps_cid_and_attachment() {
        let (plan, _, quoted) = reopen(&saved_draft());
        assert!(quoted.is_empty());
        let o = Outgoing {
            from: "ann@example.test".into(), to: "bob@example.test".into(), subject: "Pics".into(), text: rte::to_text(),
            html: Some(rte::to_html()), inline: outgoing_inline(rte::inline_images(), &[]), attachments: plan.attachments.clone(),
            ..Default::default()
        };
        let html = o.html.clone().unwrap();
        assert!(html.contains("src=\"cid:a-1@example.test\"") && html.contains("src=\"cid:b-2@example.test\""), "{html}");
        let e = crate::jmap::build_email_object(&o, &json!({"id": "i1", "email": "ann@example.test"}), "MB", true, "ann@example.test").unwrap();
        let related = &e["bodyStructure"]["subParts"][0]["subParts"][1];
        assert_eq!(related["type"], "multipart/related");
        let parts = related["subParts"].as_array().unwrap();
        assert_eq!(parts.len(), 3, "the html part and both images");
        let find = |cid: &str| parts.iter().find(|p| p["cid"] == cid).unwrap_or_else(|| panic!("part {cid} missing"));
        assert_eq!((find("a-1@example.test")["blobId"].as_str(), find("a-1@example.test")["disposition"].as_str()), (Some("BLOB-A"), Some("inline")));
        assert_eq!((find("b-2@example.test")["blobId"].as_str(), find("b-2@example.test")["name"].as_str()), (Some("BLOB-B"), Some("b.png")));
        // the real attachment stays an attachment
        assert_eq!(e["bodyStructure"]["type"], "multipart/mixed");
        assert_eq!(e["bodyStructure"]["subParts"][1]["blobId"], "BLOB-PDF");
        assert_eq!(e["bodyStructure"]["subParts"][1]["disposition"], "attachment");
    }

    #[test]
    fn reopened_reply_draft_keeps_its_quoted_inline_image() {
        // a saved reply: the quote holds a cid image, the part sits in multipart/related
        let m = json!({"id": "D2", "htmlBody": [{"partId": "1"}],
            "bodyValues": {"1": {"value": "<p>Thanks</p><blockquote type=\"cite\"><img src=\"data:image/png;base64,QUFB\"></blockquote>"}},
            "__cidBodyValues": {"1": "<p>Thanks</p><blockquote type=\"cite\"><img src=\"cid:q@example.test\"></blockquote>"},
            "attachments": [{"cid": "<q@example.test>", "blobId": "BLOB-Q", "type": "image/png", "name": "q.png", "size": 3, "disposition": "inline"}]});
        let (plan, _, quoted) = reopen(&m);
        assert!(plan.attachments.is_empty(), "the quoted image is not an attachment");
        assert_eq!(quoted.len(), 1);
        assert_eq!((quoted[0].0.as_str(), quoted[0].1.blob_id.as_str()), ("q@example.test", "BLOB-Q"));
        // the editor itself holds no image, so the part reaches the message only through quoted_inline
        assert!(rte::inline_images().is_empty());
        let inline = outgoing_inline(rte::inline_images(), &quoted);
        let o = Outgoing {
            from: "ann@example.test".into(), to: "bob@example.test".into(), subject: "Re: Pics".into(), text: rte::to_text(),
            html: Some(rte::to_html()), inline, attachments: plan.attachments.clone(), ..Default::default()
        };
        assert!(o.html.as_deref().unwrap().contains("cid:q@example.test"));
        let e = crate::jmap::build_email_object(&o, &json!({"id": "i1", "email": "ann@example.test"}), "MB", true, "ann@example.test").unwrap();
        let dump = e["bodyStructure"].to_string();
        assert!(dump.contains("multipart/related") && dump.contains("BLOB-Q") && dump.contains("q@example.test"), "{dump}");
        assert!(!dump.contains("\"disposition\":\"attachment\""), "{dump}");
    }

    #[test]
    fn draft_with_raw_cid_body_and_plain_data_image() {
        // a draft opened without the reader's rewrite (a cancelled send): cid: is already in the body
        let m = json!({"htmlBody": [{"partId": "1"}],
            "bodyValues": {"1": {"value": "<img src=\"cid:x@example.test\"><img src=\"data:image/png;base64,QUFB\">"}},
            "attachments": [{"cid": "<x@example.test>", "blobId": "BX", "type": "image/png", "name": "x.png", "size": 1},
                            {"cid": "<unused@example.test>", "blobId": "BU", "type": "image/png", "name": "u.png", "size": 1, "disposition": "inline"}]});
        let (plan, doc, _) = reopen(&m);
        assert_eq!(plan.inline.len(), 1);
        assert_eq!(plan.inline[0].0, "x@example.test");
        // a part the body no longer mentions stays an attachment; a pasted data: image is never given a stranger's cid
        assert_eq!(plan.attachments.len(), 1);
        assert_eq!(plan.attachments[0].blob_id, "BU");
        let imgs: Vec<_> = doc.blocks.iter().filter_map(|b| match &b.kind { Kind::Image(i) => Some(i.clone()), _ => None }).collect();
        assert_eq!(imgs.len(), 2);
        assert_eq!(imgs[0].cid.as_deref(), Some("x@example.test"));
        assert!(imgs[1].cid.is_none() && imgs[1].bytes.is_some());
    }

    fn ids() -> Vec<Value> {
        vec![json!({"email": "me@a.com"}), json!({"email": "info@b.org"}), json!({"email": "me+news@a.com"})]
    }

    #[test]
    fn other_addresses_match_the_sender_and_recipients_without_changing_from() {
        let me = "me@server.test";
        let other = "personal@example.com";
        let identities = vec![json!({"id": "default", "email": me}), json!({"id": "work", "email": "alias@example.com"})];
        let sending = vec![me.into(), "alias@example.com".into()];
        set_ordered_identities(&identities, &ReplyFrom::default());
        let original_from_list = from_list();
        let mut m = json!({"from":[{"email":"sender@else.test"}],
            "to":[{"email":"someone@else.test"},{"email":"PERSONAL@example.com"}],
            "replyTo":[{"email":"redirect@else.test"}]});
        let reply = start_with_other_addresses(ComposeKind::ReplyAll, Some(&m), me, &sending, vec![other.into()]);
        assert_eq!(reply.to, "redirect@else.test, someone@else.test");
        // The other address shares an identity's domain, but must not become a catch-all From.
        assert_eq!(resolve_reply_identity(&identities, &reply.reply, true, "domain"), None);
        let mut delivery = m.clone();
        delivery["to"] = json!([{"email":"someone@else.test"}]);
        delivery["headers"] = json!([{"name":"Delivered-To","value":other}]);
        let delivered = start_with_other_addresses(ComposeKind::ReplyAll, Some(&delivery), me, &sending, vec![other.into()]);
        assert_eq!(resolve_reply_identity(&identities, &delivered.reply, true, "domain"), None);
        assert_eq!(set_ordered_identities(&identities, &reply.reply), (0, None));
        assert_eq!(from_list(), original_from_list);

        m["from"] = json!([{"email":other}]);
        let mine = vec![other.into()];
        assert!(sent_by_me(&m, me, &mine));
        assert_eq!(start_with_other_addresses(ComposeKind::Reply, Some(&m), me, &sending, mine.clone()).to, "someone@else.test");
        assert_eq!(start_with_other_addresses(ComposeKind::ReplyAll, Some(&m), me, &sending, mine).to, "someone@else.test");
    }

    #[test]
    fn reply_identity_order() {
        let r = |rec: &[&str], del: &[&str], fwd: bool| ReplyFrom {
            self_sent: None, recipients: rec.iter().map(|s| s.to_string()).collect(),
            delivered: del.iter().map(|s| s.to_string()).collect(), forward: fwd, ..Default::default()
        };
        let idx = |x: Option<(usize, Option<(String, String)>)>| x.map(|v| v.0);
        // own identity in the recipients, always
        assert_eq!(resolve_reply_identity(&ids(), &r(&["x@y.z", "INFO@b.org"], &[], false), false, "exact"), Some((1, None)));
        // sub-address tag: the untagged identity wins
        assert_eq!(idx(resolve_reply_identity(&ids(), &r(&["me+shop@a.com"], &[], false), false, "exact")), Some(0));
        // catch-all on a user's domain only with the setting and domain matching; it rewrites From
        assert_eq!(resolve_reply_identity(&ids(), &r(&["Sales@b.org"], &[], false), true, "domain"), Some((1, Some(("".into(), "Sales@b.org".into())))));
        assert_eq!(resolve_reply_identity(&ids(), &r(&["sales@b.org"], &[], false), true, "exact"), None);
        assert_eq!(resolve_reply_identity(&ids(), &r(&["sales@b.org"], &[], false), false, "domain"), None);
        // the name the sender gave the alias comes along
        let mut named = r(&["sales@b.org"], &[], false);
        named.names = vec![("sales@b.org".into(), "B Sales".into())];
        assert_eq!(resolve_reply_identity(&ids(), &named, true, "domain"), Some((1, Some(("B Sales".into(), "sales@b.org".into())))));
        // a catch-all address only in Delivered-To also becomes the override
        assert_eq!(resolve_reply_identity(&ids(), &r(&["list@x.net"], &["help@a.com"], false), true, "domain"), Some((0, Some(("".into(), "help@a.com".into())))));
        // never on a forward
        assert_eq!(resolve_reply_identity(&ids(), &r(&["sales@b.org"], &[], true), true, "domain"), None);
        // Delivered-To after the headers
        assert_eq!(resolve_reply_identity(&ids(), &r(&["list@x.net"], &["info@b.org"], false), false, "exact"), Some((1, None)));
        // self-sent: keep the sending identity
        let s = ReplyFrom { self_sent: Some("info@b.org".into()), recipients: vec!["me@a.com".into()], ..Default::default() };
        assert_eq!(idx(resolve_reply_identity(&ids(), &s, false, "exact")), Some(1));
        // a draft keeps its identity, or its own sender as the override
        let d = |e: &str| ReplyFrom { draft_from: Some(("Name".into(), e.into())), ..Default::default() };
        assert_eq!(resolve_reply_identity(&ids(), &d("info@b.org"), false, "exact"), Some((1, None)));
        assert_eq!(resolve_reply_identity(&ids(), &d("alias@b.org"), false, "exact"), Some((1, Some(("Name".into(), "alias@b.org".into())))));
    }

    #[test]
    fn reply_dock_choice() {
        assert!(should_dock(true, false, true, false));
        assert!(!should_dock(false, false, true, false));
        assert!(!should_dock(true, true, true, false));
        assert!(!should_dock(true, false, false, false));
        assert!(!should_dock(true, false, true, true));
    }

    #[test]
    fn placeholders() {
        let f = |s: &str, b: &str| find_placeholders(s, b);
        assert_eq!(f("Hi {{ name }}", "Meet at [TIME] with [Your Name], TODO: agenda"), vec!["{{ name }}", "[TIME]", "[Your Name]", "TODO"]);
        assert_eq!(f("", "see [insert date here] and 〇〇様"), vec!["[insert date here]", "〇〇"]);
        // ordinary brackets, links and lowercase words are text
        assert!(f("", "[Yours truly] [Anlage 2] [link](http://x) [A] todo xxxl").is_empty());
        assert!(f("{{bad name}}", "").is_empty());
    }

    #[test]
    fn scheduled_warnings_name_the_schedule_control() {
        let prefs = crate::settings::Settings::with_prefs(serde_json::Map::new());
        let mut o = Outgoing::default();
        o.to = "a@b.c".into();
        o.text = "Hello".into();
        let sending = pre_send_warning(&o, &prefs, Intent::Send).unwrap();
        assert!(sending.contains("Press Send again to send"), "{sending}");
        let scheduled = pre_send_warning(&o, &prefs, Intent::Schedule(1_000)).unwrap();
        assert!(!scheduled.contains("Press Send"), "the Send button would send now: {scheduled}");
        assert!(scheduled.contains("Schedule send again") && scheduled.contains("same time"), "{scheduled}");
    }

    #[test]
    fn external_recipients_are_confirmed_through_the_same_gate() {
        let on = crate::settings::Settings::with_prefs(serde_json::json!({"externalRecipientConfirm": true, "attachmentReminderEnabled": false}).as_object().unwrap().clone());
        let off = crate::settings::Settings::with_prefs(serde_json::json!({"attachmentReminderEnabled": false}).as_object().unwrap().clone());
        let mine = vec!["me@example.test".to_string()];
        let mut o = Outgoing::default();
        o.to = "ann@example.test, Bob <bob@other.test>".into();
        o.subject = "Hi".into();
        o.text = "Hello".into();
        assert!(external_warning(&o, &off, Intent::Send, &mine).is_none(), "off by default");
        let sending = external_warning(&o, &on, Intent::Send, &mine).unwrap();
        assert!(sending.contains("bob@other.test (To)") && !sending.contains("ann@example.test") && sending.contains("Press Send again"), "{sending}");
        let scheduled = external_warning(&o, &on, Intent::Schedule(5), &mine).unwrap();
        assert!(!scheduled.contains("Press Send") && scheduled.contains("Schedule send again"), "{scheduled}");
        // an empty subject plus an outside recipient: the subject warning first, then the list
        o.subject = String::new();
        let fp = draft_fingerprint(&o);
        let run = |held: Option<(u64, Intent, Stage)>| gate(held, fp, Intent::Send,
            || pre_send_warning(&o, &off, Intent::Send), || external_warning(&o, &on, Intent::Send, &mine));
        assert_eq!(run(None).unwrap_err().0, Stage::Builtin);
        let e = run(Some((fp, Intent::Send, Stage::Builtin))).unwrap_err();
        assert_eq!(e.0, Stage::External, "confirming the empty subject must not skip the outside list");
        assert!(e.1.contains("bob@other.test"), "{}", e.1);
        assert_eq!(run(Some((fp, Intent::Send, Stage::External))), Ok(()));
        // with the empty subject allowed, the list is the first and only stop
        assert_eq!(gate(None, fp, Intent::Send, || None, || external_warning(&o, &on, Intent::Send, &mine)).unwrap_err().0, Stage::External);
        // a different recipient list is a different draft: asked again
        let mut o2 = Outgoing::default();
        o2.to = "carol@third.test".into();
        assert_ne!(draft_fingerprint(&o2), fp);
    }

    #[test]
    fn delivered_to_headers() {
        let m = json!({"headers": [
            {"name": "X-Original-To", "value": " a@b.c"},
            {"name": "Delivered-To", "value": "Someone <d@e.f>"},
            {"name": "delivered-to", "value": "a@b.c"},
        ]});
        assert_eq!(delivery_addresses(&m), vec!["d@e.f".to_string(), "a@b.c".to_string()]);
    }

    /// The owner's case: their Gmail forwards to an alias on the server, so the Gmail address is
    /// in To and the alias in X-Forwarded-To; neither is answered (nothing is hard-coded: the
    /// headers say which addresses are the user's).
    fn forwarded_mail() -> Value {
        json!({
            "from": [{"name": "Krish Sender", "email": "krish@vendor.test"}],
            "to": [{"name": "", "email": "owner@gmail.test"}],
            "cc": [{"name": "DL-OPS", "email": "dl-ops@vendor.test"}, {"name": "", "email": "OWNER@gmail.test"}],
            "headers": [
                {"name": "X-Forwarded-For", "value": " owner@gmail.test gmail-owner@alias.test"},
                {"name": "X-Forwarded-To", "value": " gmail-owner@alias.test"},
                {"name": "Delivered-To", "value": "gmail-owner@alias.test"},
            ],
            "subject": "Task", "receivedAt": "2026-12-01T10:00:00Z",
        })
    }

    #[test]
    fn forwarded_headers_are_read() {
        let own = vec!["gmail-owner@alias.test".to_string()];
        assert_eq!(forwarded_from(&forwarded_mail(), &own), vec!["owner@gmail.test".to_string()]);
        assert_eq!(top_header_addresses(&json!({"headers": [{"name": "x-forwarded-to", "value": "<a@b.c>, d@e.f."}]}), "X-Forwarded-To"), vec!["a@b.c".to_string(), "d@e.f".to_string()]);
        assert!(forwarded_from(&json!({}), &own).is_empty());
        // no X-Forwarded-To: the X-Forwarded-For's last address is where it went
        let m = json!({"headers": [{"name": "X-Forwarded-For", "value": "owner@gmail.test gmail-owner@alias.test"}]});
        assert_eq!(forwarded_from(&m, &own), vec!["owner@gmail.test".to_string()]);
    }

    /// The headers are the sender's to write too: a forward whose destination is not the user's
    /// counts for nothing, and only the topmost header of each kind is read.
    #[test]
    fn a_forged_forward_cannot_drop_a_recipient() {
        let me = "me@server.test";
        let mine = vec![me.to_string()];
        let boss = |headers: Value| json!({
            "from": [{"name": "Mallory", "email": "mallory@evil.test"}],
            "to": [{"name": "Me", "email": me}],
            "cc": [{"name": "Boss", "email": "boss@corp.test"}],
            "headers": headers,
        });
        let cc_of = |m: &Value| reply_all_recipients(m, me, &mine).1.into_iter().map(|(_, e)| e).collect::<Vec<_>>();
        // "forwarded to the boss": not the user's address, nothing is dropped
        assert_eq!(cc_of(&boss(json!([{"name": "X-Forwarded-To", "value": "boss@corp.test"}]))), ["boss@corp.test"]);
        assert_eq!(cc_of(&boss(json!([{"name": "X-Forwarded-For", "value": "boss@corp.test someone@else.test"}]))), ["boss@corp.test"]);
        // a forged pair under the real (topmost) headers is not read
        let m = boss(json!([
            {"name": "Delivered-To", "value": me},
            {"name": "X-Forwarded-To", "value": "nobody@else.test"},
            {"name": "X-Forwarded-For", "value": "x@else.test nobody@else.test"},
            {"name": "X-Forwarded-To", "value": me},
            {"name": "X-Forwarded-For", "value": "boss@corp.test me@server.test"},
        ]));
        assert_eq!(cc_of(&m), ["boss@corp.test"]);
    }

    /// Delivery headers are trusted only at the top (the receiving server's): a sender's own
    /// X-Original-To or a lower Delivered-To naming someone else drops nobody.
    #[test]
    fn a_forged_delivery_header_cannot_drop_a_recipient() {
        let me = "me@server.test";
        let msg = |headers: Value| json!({
            "from": [{"name": "Mallory", "email": "mallory@evil.test"}],
            "to": [{"name": "Me", "email": me}],
            "cc": [{"name": "Boss", "email": "boss@corp.test"}],
            "headers": headers,
        });
        let cc_of = |m: &Value| reply_all_recipients(m, me, &[]).1.into_iter().map(|(_, e)| e).collect::<Vec<_>>();
        // as Stalwart delivers it: its own Delivered-To on top, the sender's forgeries under it
        assert_eq!(cc_of(&msg(json!([{"name": "Delivered-To", "value": me}, {"name": "X-Original-To", "value": "boss@corp.test"}]))), ["boss@corp.test"]);
        assert_eq!(cc_of(&msg(json!([{"name": "Delivered-To", "value": me}, {"name": "Delivered-To", "value": "boss@corp.test"}]))), ["boss@corp.test"]);
        assert_eq!(cc_of(&msg(json!([{"name": "Return-Path", "value": "<x@evil.test>"}, {"name": "Delivered-To", "value": me}, {"name": "X-Delivered-To", "value": "boss@corp.test"}]))), ["boss@corp.test"]);
        // the alias the server delivered to is the user's: it is left out (the owner's case)
        let m = json!({"from": [{"email": "a@x.test"}], "to": [{"email": "alias@server.test"}], "cc": [{"email": "c@x.test"}],
            "headers": [{"name": "Delivered-To", "value": "alias@server.test"}]});
        let (to, cc) = reply_all_recipients(&m, me, &[]);
        assert_eq!(to.iter().map(|(_, e)| e.as_str()).collect::<Vec<_>>(), ["a@x.test"]);
        assert_eq!(cc.iter().map(|(_, e)| e.as_str()).collect::<Vec<_>>(), ["c@x.test"]);
    }

    /// The owner's chain, as the local Stalwart writes it (checked: mail to an account's alias gets
    /// `Delivered-To: <the alias>` on top, and the alias is one of the account's identities):
    /// Gmail forwards the owner's Gmail mail to their alias here. Reply all leaves the Gmail
    /// address out whether the top Delivered-To names the alias or the primary address.
    #[test]
    fn the_owners_gmail_forward_chain() {
        let (alias, primary, gmail) = ("gmail-owner@kweb.test", "owner@kweb.test", "owner@gmail.test");
        let chain = |top: &str| json!({
            "from": [{"name": "Krish", "email": "krish@vendor.test"}],
            "to": [{"name": "", "email": gmail}],
            "cc": [{"name": "DL-OPS", "email": "dl-ops@vendor.test"}],
            "headers": [
                {"name": "Return-Path", "value": "<krish@vendor.test>"},
                {"name": "Delivered-To", "value": top},
                {"name": "X-Forwarded-To", "value": alias},
                {"name": "X-Forwarded-For", "value": format!("{gmail} {alias}")},
                {"name": "Delivered-To", "value": gmail},
            ],
        });
        let all = |m: &Value, mine: &[String]| { let (t, c) = reply_all_recipients(m, primary, mine); t.into_iter().chain(c).map(|(_, e)| e).collect::<Vec<_>>() };
        // Stalwart names the alias it was sent to
        assert_eq!(all(&chain(alias), &[primary.to_string()]), ["krish@vendor.test", "dl-ops@vendor.test"]);
        // a server that names the primary address: the alias is an identity of the account
        assert_eq!(all(&chain(primary), &[primary.to_string(), alias.to_string()]), ["krish@vendor.test", "dl-ops@vendor.test"]);
        // neither the top Delivered-To nor an identity is the forward's destination: not trusted
        assert_eq!(all(&chain(primary), &[primary.to_string()]), ["krish@vendor.test", gmail, "dl-ops@vendor.test"]);
    }

    /// Reply knows the user's own message the way Reply all does: from an alias the server
    /// delivered to as well, not only the login and the identities.
    #[test]
    fn reply_and_reply_all_agree_on_what_is_mine() {
        let m = json!({
            "from": [{"name": "Me", "email": "alias@server.test"}],
            "to": [{"name": "Ann", "email": "ann@x.test"}],
            "headers": [{"name": "Delivered-To", "value": "alias@server.test"}],
            "subject": "s", "receivedAt": "2026-12-01T10:00:00Z",
        });
        assert!(sent_by_me(&m, "me@server.test", &[]));
        let o = start(ComposeKind::Reply, Some(&m), "me@server.test", &[]);
        assert_eq!(o.to, "Ann <ann@x.test>");
        let o = start(ComposeKind::ReplyAll, Some(&m), "me@server.test", &[]);
        assert_eq!(o.to, "Ann <ann@x.test>");
    }

    /// Reply all to the user's own message goes to the people it went to (Gmail), never to the user.
    #[test]
    fn reply_all_to_my_own_message_goes_to_its_recipients() {
        let m = json!({
            "from": [{"name": "Me", "email": "me@server.test"}],
            "to": [{"name": "Ann", "email": "ann@x.test"}, {"name": "Me", "email": "ME@server.test"}],
            "cc": [{"name": "Bo", "email": "bo@x.test"}],
        });
        let (to, cc) = reply_all_recipients(&m, "me@server.test", &[]);
        assert_eq!(to.iter().map(|(_, e)| e.as_str()).collect::<Vec<_>>(), ["ann@x.test"]);
        assert_eq!(cc.iter().map(|(_, e)| e.as_str()).collect::<Vec<_>>(), ["bo@x.test"]);
    }

    #[test]
    fn reply_all_leaves_out_the_address_the_mail_was_forwarded_from() {
        let m = forwarded_mail();
        // signed in as the alias's account, which has no identity for the Gmail address
        let (to, cc) = reply_all_recipients(&m, "me@server.test", &["me@server.test".to_string()]);
        let to: Vec<&str> = to.iter().map(|(_, e)| e.as_str()).collect();
        let cc: Vec<&str> = cc.iter().map(|(_, e)| e.as_str()).collect();
        assert_eq!(to, ["krish@vendor.test"]);
        assert_eq!(cc, ["dl-ops@vendor.test"]);
        // the composer gets the same people
        let o = start(ComposeKind::ReplyAll, Some(&m), "me@server.test", &["me@server.test".to_string()]);
        assert_eq!(o.to, "Krish Sender <krish@vendor.test>");
        assert_eq!(o.cc, "DL-OPS <dl-ops@vendor.test>");
        // without the headers the Gmail address would have been answered
        let mut plain = m.clone();
        plain["headers"] = json!([]);
        let (to, _) = reply_all_recipients(&plain, "me@server.test", &[]);
        assert!(to.iter().any(|(_, e)| e == "owner@gmail.test"));
    }

    #[test]
    fn reply_all_keeps_reply_to_and_drops_duplicates() {
        let m = json!({
            "from": [{"name": "A", "email": "a@x.test"}],
            "replyTo": [{"name": "List", "email": "list@x.test"}],
            "to": [{"name": "List", "email": "LIST@x.test"}, {"name": "B", "email": "b@x.test"}, {"name": "Me", "email": "me@x.test"}],
            "cc": [{"name": "B", "email": "b@x.test"}, {"name": "C", "email": "c@x.test"}],
        });
        let (to, cc) = reply_all_recipients(&m, "me@x.test", &[]);
        assert_eq!(to.iter().map(|(_, e)| e.as_str()).collect::<Vec<_>>(), ["list@x.test", "b@x.test"]);
        assert_eq!(cc.iter().map(|(_, e)| e.as_str()).collect::<Vec<_>>(), ["c@x.test"]);
    }
}

#[cfg(test)]
mod gate_tests {
    use super::*;

    #[test]
    fn send_commits_typed_recipients_and_holds_for_undo() {
        let mut f = Fields { subject: "Hi".into(), plain: true, from_index: -1, typed: ["bob@example.org".into(), String::new(), String::new()], ..Default::default() };
        let prefs = crate::settings::Settings::with_prefs(serde_json::Map::new());
        match check_send(&mut f, &prefs, None, "") {
            SendCheck::Go(o, delay) => {
                assert_eq!(o.hold_seconds, delay, "undo send holds it");
                assert!(o.to.contains("bob@example.org"), "{}", o.to);
            }
            SendCheck::Stop(s) => panic!("stopped: {s}"),
            SendCheck::Queued => panic!("queued"),
        }
        assert!(f.typed[0].is_empty() && f.to.contains("bob@example.org"), "the typed address became a chip");
        // a scheduled send is held until its time, not for undo
        f.subject = "Hi again".into();
        if let SendCheck::Go(o, _) = check_send(&mut f, &prefs, Some(4_000_000_000_000), "") { assert_eq!(o.hold_seconds, 0); assert!(o.send_at.is_some()); }
    }

    #[test]
    fn the_send_confirmation_survives_a_status_line_an_autosave_rewrote() {
        let mut f = Fields { subject: "Hi".into(), plain: true, from_index: -1, typed: ["bob@example.org".into(), String::new(), String::new()], ..Default::default() };
        let mut p = serde_json::Map::new();
        p.insert("sendConfirmation".into(), serde_json::json!(true));
        let prefs = crate::settings::Settings::with_prefs(p);
        clear_acks();
        assert!(matches!(check_send(&mut f, &prefs, None, ""), SendCheck::Stop(_)), "the first Send asks");
        // the note says "Draft saved" by now: the second Send still goes on
        assert!(matches!(check_send(&mut f, &prefs, None, "Draft saved 10:44"), SendCheck::Go(..)));
    }

    #[test]
    fn a_draft_id_from_a_replaced_composer_is_ignored() {
        let gen = crate::autosave::gen();
        assert!(set_draft_id("d1", gen));
        assert!(!set_draft_id("d2", gen + 1));
        assert_eq!(take_draft_id().as_deref(), Some("d1"));
    }
    fn w(s: &str) -> Option<String> { Some(s.to_string()) }

    #[test]
    fn builtin_warning_does_not_skip_the_outside_list() {
        // first Send: the built-in warning
        assert_eq!(gate(None, 1, Intent::Send, || w("empty subject"), || panic!("the outside list runs after the built-in stage")), Err((Stage::Builtin, "empty subject".into())));
        // second Send on the same draft: built-in confirmed, the outside list still runs and holds
        assert_eq!(gate(Some((1, Intent::Send, Stage::Builtin)), 1, Intent::Send, || w("empty subject"), || w("outside")), Err((Stage::External, "outside".into())));
        // third Send: both confirmed
        assert_eq!(gate(Some((1, Intent::Send, Stage::External)), 1, Intent::Send, || w("empty subject"), || w("outside")), Ok(()));
    }

    #[test]
    fn editing_the_draft_after_a_hold_runs_every_check_again() {
        assert_eq!(gate(Some((1, Intent::Send, Stage::External)), 2, Intent::Send, || None, || w("outside")), Err((Stage::External, "outside".into())));
        assert_eq!(gate(Some((1, Intent::Send, Stage::Builtin)), 2, Intent::Send, || w("empty subject"), || None), Err((Stage::Builtin, "empty subject".into())));
    }

    #[test]
    fn changing_the_action_after_a_hold_runs_every_check_again() {
        let scheduled = Intent::Schedule(1_000);
        let held = Some((1u64, scheduled, Stage::External));
        // a plain Send is a different action: the scheduling hold does not authorise it
        assert_eq!(gate(held, 1, Intent::Send, || None, || w("outside")), Err((Stage::External, "outside".into())));
        // another time is a different action too
        assert_eq!(gate(held, 1, Intent::Schedule(2_000), || None, || w("outside")), Err((Stage::External, "outside".into())));
        // pressing Schedule again for the same draft and time confirms it
        assert_eq!(gate(held, 1, scheduled, || None, || w("outside")), Ok(()));
    }

    #[test]
    fn clean_draft_passes() {
        assert_eq!(gate(None, 1, Intent::Send, || None, || None), Ok(()));
    }

    #[test]
    fn same_name_type_and_size_attachment_replacement_changes_both_keys() {
        reset();
        let f = Fields::default();
        let attachment = |blob_id: &str| Attachment {
            blob_id: blob_id.into(), name: "report.txt".into(), mime: "text/plain".into(), size: 12,
        };
        add_attachments(vec![attachment("original-bytes")]);
        let original = (cheap_key(&f), content_key(&f));
        ST.with(|s| s.borrow_mut().attachments = vec![attachment("different-bytes")]);
        assert_ne!(cheap_key(&f), original.0);
        assert_ne!(content_key(&f), original.1);
        reset();
    }

    #[test]
    fn fingerprint_follows_every_part_of_the_draft() {
        let base = Outgoing::default();
        let f = |m: &dyn Fn(&mut Outgoing)| { let mut o = Outgoing::default(); m(&mut o); draft_fingerprint(&o) };
        let b = draft_fingerprint(&base);
        assert_ne!(b, f(&|o| o.to = "a@b.c".into()));
        assert_ne!(b, f(&|o| o.cc = "a@b.c".into()));
        assert_ne!(b, f(&|o| o.bcc = "a@b.c".into()));
        assert_ne!(b, f(&|o| o.subject = "x".into()));
        assert_ne!(b, f(&|o| o.text = "x".into()));
        assert_eq!(b, f(&|_| {}));
    }
}

/// The open composer is a new message (not a reply or forward).
/// The composer's own state (threading, attachments, draft id, identities), kept aside: undo
/// send reopens the message with the state it was sent with.
#[derive(Clone, Default)]
pub struct Snapshot(State);

pub fn snapshot() -> Snapshot { ST.with(|s| Snapshot(s.borrow().clone())) }

pub fn restore(snap: Snapshot) { ST.with(|s| *s.borrow_mut() = snap.0); }

impl Snapshot {
    /// The server draft this state saves over (a parked draft's, `parked`).
    pub fn draft_id(&self) -> Option<&str> { self.0.draft_id.as_deref() }
    /// A save of the parked draft stored it as `id`: the next save replaces that one.
    pub fn set_draft_id(&mut self, id: &str) { self.0.draft_id = Some(id.to_string()); }

    pub(crate) fn clear_draft_id(&mut self) { self.0.draft_id = None; }

    pub(crate) fn draft_account(&self) -> Option<&str> { self.0.draft_account.as_deref() }
    /// Files that finished uploading after the composer was parked go into its state.
    pub fn add_attachments(&mut self, v: Vec<Attachment>) { self.0.attachments.extend(v); }
    pub fn attachment_count(&self) -> usize { self.0.attachments.len() }
    pub fn added_attachments(&self) -> &[Attachment] { &self.0.attachments[self.0.saved_attachment_count..] }
    pub fn confirm_saved_attachments(&mut self) { self.0.saved_attachment_count = self.0.attachments.len(); }
}

/// What a recovered draft (`recovery`) brings back of `compose`'s state: its threading, its
/// uploaded attachments and the server draft it saves over. Everything else starts as a new
/// composer's would; the identities are read again when it opens.
pub struct Recovered {
    pub in_reply_to: Vec<String>,
    pub references: Vec<String>,
    pub answering: Option<String>,
    pub forwarding: bool,
    pub attachments: Vec<Attachment>,
    pub draft_id: Option<String>,
    pub draft_account: Option<String>,
    pub quoted_inline: Vec<(String, Attachment)>,
}

/// Sets `compose`'s state to a recovered draft's (the open composer's, if any, must be put
/// aside with `snapshot` first and given back with `restore`).
pub fn set_recovered(r: Recovered) {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        let ids = (s.identities.clone(), s.identity_ids.clone(), s.identity_names.clone(), s.signatures.clone());
        *s = State::default();
        (s.identities, s.identity_ids, s.identity_names, s.signatures) = ids;
        s.kind_new = r.answering.is_none() && !r.forwarding;
        s.in_reply_to = r.in_reply_to;
        s.references = r.references;
        s.answering = r.answering;
        s.forwarding = r.forwarding;
        s.attachments = r.attachments;
        s.saved_attachment_count = s.attachments.len();
        s.draft_id = r.draft_id;
        s.draft_account = r.draft_account;
        s.quoted_inline = r.quoted_inline;
        s.reopened = true;
        // the text already holds its signature
        s.sig_done = true;
    });
}

/// Forget the identity list (another account's, or one about to be read again).
pub fn clear_identities() {
    ST.with(|s| { let mut s = s.borrow_mut(); s.identities.clear(); s.identity_ids.clear(); s.identity_names.clear(); s.signatures.clear(); });
}

pub fn is_new_message() -> bool { ST.with(|s| s.borrow().kind_new) }

/// The sender's name for {{sender_name}}: the custom sender's, else the selected identity's.
pub fn sender_name(f: &Fields) -> String {
    if f.from_custom { return f.from_name.trim().to_string(); }
    ST.with(|s| s.borrow().identity_names.get(f.from_index.max(0) as usize).cloned()).unwrap_or_default().trim().to_string()
}

/// A template picked this identity: kept when the identities are fetched again. Returns its
/// From position when the identities are known already.
pub fn choose_identity(id: &str) -> Option<usize> {
    // remembered even when the identities are not fetched yet: set_identities applies it then
    ST.with(|s| s.borrow_mut().template_identity = Some(id.to_string()));
    identity_position(id)
}

/// Position of identity `id` in the composing account's From list.
pub fn identity_position(id: &str) -> Option<usize> { ST.with(|s| s.borrow().identity_ids.iter().position(|x| x == id)) }

// ---------------- @mentions (G-075, Bulwark lib/recipient-mentions.ts) ----------------

/// A person an "@" in the body can name. `adds` is set for a contact who is not on the message
/// yet: picking them adds them to To (or Cc, per `mentionAddsRecipientTo`).
#[derive(Clone, Debug, PartialEq)]
pub struct Mention {
    /// What goes after the "@" in the body.
    pub label: String,
    pub name: String,
    pub email: String,
    pub adds: bool,
}

fn letter_count(s: &str) -> usize { s.chars().filter(|c| c.is_alphabetic()).count() }

/// The mailbox part of an address, without a +subaddress tag.
fn local_part(email: &str) -> String {
    let local = email.rsplit_once('@').map(|(l, _)| l).unwrap_or(email);
    let base = local.split('+').next().unwrap_or(local);
    (if base.is_empty() { local } else { base }).to_string()
}

/// "Mustermann, Max" is "Max Mustermann"; any other name as it is.
fn natural_order(name: &str) -> String {
    let parts: Vec<&str> = name.split(',').collect();
    if parts.len() != 2 || parts[1].trim().is_empty() { return name.to_string(); }
    format!("{} {}", parts[1].trim(), parts[0].trim())
}

/// "max.mustermann" is "Max", "anna-lena.schmidt" is "Anna-Lena"; none when the first part is a
/// bare initial.
fn given_from_local(local: &str) -> Option<String> {
    let first = local.split(['.', '_']).next().unwrap_or("");
    if letter_count(first) <= 1 { return None; }
    let mut out = String::new();
    let mut start = true;
    for c in first.chars() {
        if start && c.is_lowercase() { out.extend(c.to_uppercase()); } else { out.push(c); }
        start = c == '-';
    }
    Some(out)
}

fn name_words(name: &str) -> Vec<String> {
    natural_order(name).split_whitespace()
        .map(|w| w.trim_start_matches(|c: char| !c.is_alphanumeric()).trim_end_matches(|c: char| !c.is_alphanumeric() && c != '.').to_string())
        .filter(|w| !w.is_empty()).collect()
}

/// The given name in a display name ("Max Mustermann", "Mustermann, Max", "Dr. Max Mustermann");
/// none when the name opens with a bare initial.
fn given_from_display(name: &str) -> Option<String> {
    let dotted = name.chars().collect::<Vec<_>>().windows(3).any(|w| w[0].is_alphabetic() && matches!(w[1], '.' | '_') && w[2].is_alphabetic());
    if !name.contains(char::is_whitespace) && dotted { return given_from_local(name); }
    for w in name_words(name) {
        if letter_count(&w) <= 1 { return None; }
        if w.ends_with('.') { continue; }
        return Some(w);
    }
    None
}

/// Case and accents ignored, so "jue" finds juergen.mueller@ and "jü" finds Jürgen.
fn fold(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        match c {
            'ä' => out.push_str("ae"), 'ö' => out.push_str("oe"), 'ü' => out.push_str("ue"), 'ß' => out.push_str("ss"),
            'à' | 'á' | 'â' | 'ã' | 'å' => out.push('a'), 'ç' => out.push('c'),
            'è' | 'é' | 'ê' | 'ë' => out.push('e'), 'ì' | 'í' | 'î' | 'ï' => out.push('i'), 'ñ' => out.push('n'),
            'ò' | 'ó' | 'ô' | 'õ' => out.push('o'), 'ù' | 'ú' | 'û' => out.push('u'), 'ý' | 'ÿ' => out.push('y'),
            c => out.push(c),
        }
    }
    out
}

/// A display name worth a label: not empty, not an address (capped: a reply all takes it from
/// the incoming message).
fn usable_name(name: &str) -> String {
    let t: String = name.trim().chars().take(200).collect();
    let t = match (t.chars().next(), t.chars().last()) {
        (Some(a @ ('"' | '\'')), Some(b)) if a == b && t.chars().count() >= 2 => t[1..t.len() - 1].trim().to_string(),
        _ => t,
    };
    if t.contains('@') { String::new() } else { t }
}

/// The first name to put after the "@". A firstname.lastname@ address tells which word of the
/// display name is the first name, whatever its order; otherwise the display name's first word,
/// or the address's first part when no name is known.
pub fn mention_label(name: &str, email: &str) -> String {
    let local = local_part(email);
    let from_addr = given_from_local(&local);
    let usable = usable_name(name);
    if !usable.is_empty() {
        let confirmed = match &from_addr {
            Some(a) if local.contains(['.', '_']) => name_words(&usable).into_iter().find(|w| fold(w) == fold(a)),
            _ => None,
        };
        if let Some(g) = confirmed.or_else(|| given_from_display(&usable)) { return g; }
    }
    from_addr.unwrap_or(local)
}

/// Two candidates who would both be "@Max" are told apart by full name, or by mailbox name where
/// no name is known (and by mailbox name when even the full names match).
fn distinguish(list: &mut [Mention]) {
    let clashes = |list: &[Mention]| -> std::collections::HashSet<String> {
        let mut seen = std::collections::HashSet::new();
        let mut c = std::collections::HashSet::new();
        for m in list { let k = m.label.to_lowercase(); if !seen.insert(k.clone()) { c.insert(k); } }
        c
    };
    let c = clashes(list);
    for m in list.iter_mut() {
        if c.contains(&m.label.to_lowercase()) { m.label = if m.name.is_empty() { local_part(&m.email) } else { natural_order(&m.name) }; }
    }
    let c = clashes(list);
    for m in list.iter_mut() { if c.contains(&m.label.to_lowercase()) { m.label = local_part(&m.email); } }
}

/// The recipients an "@" can name: To and Cc, groups expanded into their members, each address
/// once. Bcc stays out on purpose: naming a blind-copied person in the body would show them to
/// everyone.
pub fn mention_recipients(to: &str, cc: &str) -> Vec<Mention> {
    use crate::recipients as r;
    let mut all = r::parse_list(to);
    all.extend(r::parse_list(cc));
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<Mention> = r::expand(&all).into_iter()
        .filter(|x| x.email.rfind('@').is_some_and(|i| i > 0) && seen.insert(x.email.to_lowercase()))
        .map(|x| { let name = usable_name(&x.name); Mention { label: mention_label(&name, &x.email), name, email: x.email, adds: false } })
        .collect();
    distinguish(&mut out);
    out
}

/// Whether a label, a word of the name, the address or a part of its mailbox starts with `query`.
fn mention_matches(m: &Mention, query: &str) -> bool {
    let q = fold(query);
    if q.is_empty() { return true; }
    let local = local_part(&m.email);
    std::iter::once(m.label.as_str()).chain(std::iter::once(m.email.as_str()))
        .chain(m.name.split_whitespace())
        .chain(local.split(['.', '_', '-']))
        .any(|t| fold(t).starts_with(&q))
}

/// What an "@" followed by `query` offers: the matching recipients, then up to 8 matching
/// contacts (name, address) who are not on the message (`on`: every address of To, Cc and Bcc).
pub fn mention_suggestions(recips: &[Mention], contacts: &[(String, String)], on: &[String], query: &str) -> Vec<Mention> {
    let mut out: Vec<Mention> = recips.iter().filter(|m| mention_matches(m, query)).cloned().collect();
    let mut seen: std::collections::HashSet<String> = recips.iter().map(|m| m.email.to_lowercase()).chain(on.iter().map(|e| e.to_lowercase())).collect();
    let mut extra: Vec<Mention> = vec![];
    for (name, email) in contacts {
        if extra.len() >= 8 { break; }
        if !email.rfind('@').is_some_and(|i| i > 0) || !seen.insert(email.to_lowercase()) { continue; }
        let name = usable_name(name);
        let m = Mention { label: mention_label(&name, email), name, email: email.clone(), adds: true };
        if mention_matches(&m, query) { extra.push(m); }
    }
    // a contact who would also be "@Max" next to a recipient Max goes by full name or mailbox
    // name; the recipient keeps "@Max"
    let taken: std::collections::HashSet<String> = recips.iter().map(|m| m.label.to_lowercase()).collect();
    distinguish(&mut extra);
    for m in extra.iter_mut().filter(|m| taken.contains(&m.label.to_lowercase())) {
        let full = natural_order(&m.name);
        m.label = if !m.name.is_empty() && !taken.contains(&full.to_lowercase()) { full } else { local_part(&m.email) };
    }
    out.extend(extra);
    out
}

/// The "@query" being typed at `caret` (a byte offset): where its "@" is and what follows it. The
/// "@" must start a word, so info@example.com never triggers; a space ends the query.
pub fn mention_query(text: &str, caret: usize) -> Option<(usize, String)> {
    let caret = caret.min(text.len());
    if !text.is_char_boundary(caret) { return None; }
    let head = &text[..caret];
    let at = head.rfind(|c: char| c == '@' || c.is_whitespace())?;
    if !head[at..].starts_with('@') { return None; }
    let before_ok = head[..at].chars().next_back().is_none_or(|c| c.is_whitespace());
    let q = &head[at + 1..];
    (before_ok && !q.contains('@')).then(|| (at, q.to_string()))
}

/// The body with "@query" (bytes `start..caret`) replaced by "@label " (no extra space when one
/// follows), and where the caret goes.
pub fn mention_apply(text: &str, start: usize, caret: usize, label: &str) -> (String, usize) {
    let tail = &text[caret.min(text.len())..];
    let space = !tail.starts_with(char::is_whitespace);
    let ins = format!("@{label}{}", if space { " " } else { "" });
    // the caret goes past the space, one just added or the one that follows
    let skip = if space { 0 } else { tail.chars().next().map_or(0, char::len_utf8) };
    (format!("{}{}{}", &text[..start], ins, tail), start + ins.len() + skip)
}

#[cfg(test)]
mod mention_tests {
    use super::*;

    #[test]
    fn labels_are_first_names_whatever_the_order() {
        assert_eq!(mention_label("Max Mustermann", "max.mustermann@example.org"), "Max");
        assert_eq!(mention_label("Mustermann, Max", "m@example.org"), "Max");
        assert_eq!(mention_label("Dr. Max Mustermann", "x@example.org"), "Max");
        assert_eq!(mention_label("Mustermann Max", "max.mustermann@example.org"), "Max");
        assert_eq!(mention_label("", "anna-lena.schmidt+shop@example.org"), "Anna-Lena");
        assert_eq!(mention_label("", "m.mustermann@example.org"), "m.mustermann");
        assert_eq!(mention_label("ada@example.org", "ada@example.org"), "Ada", "an address is no name");
    }

    #[test]
    fn recipients_are_to_and_cc_once_and_clashing_first_names_get_full_names() {
        let list = mention_recipients("Max Mustermann <max@example.org>, Ada Fernwood <ada@example.org>", "Max Muster <max2@example.org>, \"Ada Fernwood\" <ada@example.org>");
        assert_eq!(list.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(), ["Max Mustermann", "Ada", "Max Muster"]);
        assert!(list.iter().all(|m| !m.adds));
    }

    #[test]
    fn suggestions_filter_by_prefix_and_offer_contacts_off_the_message() {
        let recips = mention_recipients("Ada Fernwood <ada@example.org>, Basil Quarry <basil@example.org>", "");
        let contacts = vec![("Adam West".to_string(), "adam@example.org".to_string()), ("Ada Fernwood".to_string(), "ada@example.org".to_string()), ("Bcc Person".to_string(), "hidden@example.org".to_string())];
        let on = vec!["hidden@example.org".to_string()];
        let s = mention_suggestions(&recips, &contacts, &on, "ad");
        assert_eq!(s.iter().map(|m| (m.label.as_str(), m.adds)).collect::<Vec<_>>(), [("Ada", false), ("Adam", true)]);
        assert!(mention_suggestions(&recips, &contacts, &on, "hid").is_empty(), "a blind copy is never offered");
        assert_eq!(mention_suggestions(&recips, &[], &[], "").len(), 2);
        assert_eq!(mention_suggestions(&recips, &[], &[], "QUA")[0].email, "basil@example.org");
    }

    #[test]
    fn the_query_is_an_at_that_starts_a_word_up_to_the_caret() {
        assert_eq!(mention_query("Hi @ad", 6), Some((3, "ad".into())));
        assert_eq!(mention_query("@", 1), Some((0, String::new())));
        assert_eq!(mention_query("mail info@example.org", 21), None, "an address is no mention");
        assert_eq!(mention_query("Hi @ad and", 10), None, "a space ends the query");
        assert_eq!(mention_query("one\n@bo", 7), Some((4, "bo".into())));
        assert_eq!(mention_query("Hi @ad", 3), None, "the caret before the at");
    }

    #[test]
    fn a_pick_replaces_the_query_and_keeps_the_text_after_it() {
        assert_eq!(mention_apply("Hi @ad", 3, 6, "Ada"), ("Hi @Ada ".to_string(), 8));
        assert_eq!(mention_apply("Hi @ad, ok", 3, 6, "Ada"), ("Hi @Ada , ok".to_string(), 8));
        assert_eq!(mention_apply("Hi @ad ok", 3, 6, "Ada"), ("Hi @Ada ok".to_string(), 8));
    }
}

#[cfg(test)]
mod parked_state_tests {
    use super::*;

    /// A file that finished uploading after its composer was parked goes into the parked
    /// state, and a save of that state (after a resume) carries it.
    #[test]
    fn a_late_attachment_reaches_the_parked_state_and_its_next_save() {
        reset();
        add_attachments(vec![Attachment { blob_id: "b1".into(), name: "one.pdf".into(), mime: "application/pdf".into(), size: 3 }]);
        let mut snap = snapshot();
        reset();
        assert!(attachment_rows().is_empty(), "the next composer starts clean");
        snap.add_attachments(vec![Attachment { blob_id: "b2".into(), name: "two.png".into(), mime: "image/png".into(), size: 4 }]);
        assert_eq!(snap.attachment_count(), 2);
        restore(snap);
        let o = outgoing(&Fields::default());
        assert_eq!(o.attachments.iter().map(|a| a.blob_id.as_str()).collect::<Vec<_>>(), vec!["b1", "b2"]);
        reset();
    }

    /// A From chosen by address keeps its identity when the list is read again in another order,
    /// and is let go when that identity is gone.
    #[test]
    fn a_chosen_from_follows_its_address_through_a_reload() {
        let before = vec!["Robin <robin@example.com>".to_string(), "Work <robin@work.example>".to_string()];
        assert_eq!(chosen_index(&before, "robin@work.example"), Some(1));
        // an identity inserted before it: the index moves with it
        let inserted = vec!["New <new@example.com>".to_string(), before[0].clone(), before[1].clone()];
        assert_eq!(chosen_index(&inserted, "Robin@Work.Example"), Some(2));
        // the identity removed: nothing matches (the window falls back and says so)
        let removed = vec![before[0].clone()];
        assert_eq!(chosen_index(&removed, "robin@work.example"), None);
        assert_eq!(chosen_index(&before, ""), None);
        assert_eq!(chosen_index(&["bare@example.com".to_string()], "bare@example.com"), Some(0));
        // two identities on one address (Alice Test, Alice Sales): the id tells them apart
        let shared = vec!["Alice Test <alice@x>".to_string(), "Alice Sales <alice@x>".to_string()];
        let ids = vec!["a".to_string(), "b".to_string()];
        assert_eq!(chosen_identity(&shared, &ids, "b", "alice@x"), Some(1));
        let swapped = vec![shared[1].clone(), shared[0].clone()];
        assert_eq!(chosen_identity(&swapped, &["b".to_string(), "a".to_string()], "b", "alice@x"), Some(0));
        // the id gone, the address still served: that identity
        assert_eq!(chosen_identity(&shared[..1], &ids[..1], "b", "alice@x"), Some(0));
        assert_eq!(chosen_identity(&shared[..1], &ids[..1], "z", "other@x"), None);
    }

    /// Typing in the body alone changes the autosave's quick fingerprint: the body reaches the
    /// editor through `rte::set_doc`, which used to reset the version, so body-only edits went
    /// unsaved (and unrecovered) until another field changed.
    #[test]
    fn a_body_only_edit_moves_the_quick_fingerprint() {
        let f = Fields { to: "a@b.c".into(), ..Default::default() };
        rte::set_doc(rte::model::Doc::from_text("first"));
        let a = cheap_key(&f);
        rte::set_doc(rte::model::Doc::from_text("first and more"));
        let b = cheap_key(&f);
        assert_ne!(a, b);
        rte::set_doc(rte::model::Doc::default());
    }

    /// A composer opened and closed earlier this session leaves the identity list read; a
    /// recovered draft restored then finds its identity by id (not by its old place): `reset`
    /// kept the ids with the addresses.
    #[test]
    fn a_restore_after_an_earlier_composer_finds_the_identity_by_id() {
        let ids = vec![
            serde_json::json!({"id": "n", "name": "New", "email": "alice@x.test"}),
            serde_json::json!({"id": "b", "name": "Alice Test", "email": "alice@x.test"}),
            serde_json::json!({"id": "c", "name": "Alice Sales", "email": "alice@x.test"}),
        ];
        set_identities("nobody@login.test", "", &ids, &ReplyFrom::default());
        reset();
        assert_eq!(ST.with(|s| s.borrow().identity_ids.len()), 3, "reset keeps the ids with the list");
        set_recovered(Recovered { in_reply_to: vec![], references: vec![], answering: None, forwarding: false, attachments: vec![], draft_id: None, draft_account: None, quoted_inline: vec![] });
        let i = identity_by("c", "alice@x.test").unwrap();
        assert_eq!(identity_id_at(i), "c");
        assert_eq!(from_list()[i], "Alice Sales <alice@x.test>");
        reset();
        clear_identities();
    }

    /// Switching between two identities that share an address is an edit (autosave, Close and
    /// parking see it), and a reopened draft takes the identity named in its From.
    #[test]
    fn two_identities_on_one_address_are_told_apart() {
        let ids = vec![
            serde_json::json!({"id": "b", "name": "Alice Test", "email": "alice@x.test"}),
            serde_json::json!({"id": "c", "name": "Alice Sales", "email": "alice@x.test"}),
        ];
        reset();
        set_identities("nobody@login.test", "", &ids, &ReplyFrom::default());
        let test = identity_by("b", "").unwrap();
        let sales = identity_by("c", "").unwrap();
        let f = |i: usize| Fields { to: "bob@x.test".into(), from_index: i as i32, ..Default::default() };
        assert_ne!(content_key(&f(test)), content_key(&f(sales)), "the identity is part of the content");
        // reopening a draft written as Alice Sales: that identity, not the first on the address
        let reply = ReplyFrom { draft_from: Some(("Alice Sales".into(), "alice@x.test".into())), ..Default::default() };
        let (idx, over) = set_identities("nobody@login.test", "", &ids, &reply);
        assert_eq!(identity_id_at(idx), "c");
        assert!(over.is_none());
        let reply = ReplyFrom { draft_from: Some(("Alice Test".into(), "alice@x.test".into())), ..Default::default() };
        assert_eq!(identity_id_at(set_identities("nobody@login.test", "", &ids, &reply).0), "b");
        // a name no identity has: the first with the address, as before
        let reply = ReplyFrom { draft_from: Some(("Someone".into(), "alice@x.test".into())), ..Default::default() };
        assert!(set_identities("nobody@login.test", "", &ids, &reply).1.is_none());
        reset();
        clear_identities();
    }

    /// A reply parked (or autosaved) before the identities came was saved with no From, so the
    /// server put its first identity on it. When the list arrives and picks the alias the mail
    /// was sent to, that From must still be saved: the autosave stays due and Close saves, where
    /// a draft whose saved copy already had its From is not saved again.
    #[test]
    fn a_from_settled_after_a_from_less_save_is_still_saved() {
        let (before, after) = (11u64, 12u64);
        // the copy on the server was saved before the identities: content `before`
        crate::autosave::reset();
        crate::autosave::start(before, 1, true);
        assert_eq!(settle_after_identities(true), Settle::SaveAgain);
        // nothing moves: the settled From (`after`) is due and not "already saved"
        assert!(crate::autosave::due(after, Some(before), Some(before), crate::autosave::QUIET, false));
        assert!(!crate::autosave::is_saved(after));
        // a draft reopened with its own From: rebased, nothing to save
        crate::autosave::reset();
        crate::autosave::start(before, 1, true);
        assert_eq!(settle_after_identities(false), Settle::Rebase);
        crate::autosave::rebase(after);
        assert!(crate::autosave::is_saved(after));
        assert!(crate::autosave::unedited(after));
        crate::autosave::reset();
    }

    /// A recovered draft's state: its threading, files and draft id, the identities kept.
    #[test]
    fn a_recovered_draft_gets_its_threading_and_keeps_the_identities() {
        reset();
        ST.with(|s| s.borrow_mut().identities = vec!["Robin <robin@example.com>".into()]);
        set_recovered(Recovered {
            in_reply_to: vec!["<m1@x>".into()], references: vec!["<m0@x>".into(), "<m1@x>".into()], answering: Some("e1".into()),
            forwarding: false, attachments: vec![Attachment { blob_id: "b9".into(), ..Default::default() }], draft_id: Some("d3".into()), draft_account: None, quoted_inline: vec![],
        });
        let o = outgoing(&Fields::default());
        assert_eq!(o.in_reply_to, vec!["<m1@x>".to_string()]);
        assert_eq!(o.answering.as_deref(), Some("e1"));
        assert_eq!(o.replaces_draft.as_deref(), Some("d3"));
        assert_eq!(o.attachments.len(), 1);
        assert_eq!(o.from, "robin@example.com");
        assert!(!is_new_message());
        reset();
        ST.with(|s| s.borrow_mut().identities.clear());
    }

    /// The reader shows the files inside a winmail.dat, but a forward, a reply's draft and a
    /// reopened draft carry the winmail.dat itself, by its real blob id (the stand-ins have none).
    #[test]
    fn forwarding_a_winmail_dat_message_carries_the_original_winmail_dat_blob() {
        reset();
        let mut m = serde_json::json!({"id": "M1", "blobId": "BMSG", "subject": "Notes", "sentAt": "2026-12-01T10:00:00Z",
            "from": [{"name": "Ann", "email": "ann@barbican.test"}], "to": [{"email": "me@barbican.test"}]});
        crate::tnef::demo_message(&mut m);
        assert_eq!(crate::tnef::shown_attachments(&m)[0]["name"], "Notes.txt", "the reader lists the file inside");
        assert!(crate::tnef::shown_attachments(&m)[0]["blobId"].is_null());
        assert_eq!(m["attachments"][0]["blobId"], "demo-tnef", "the server's list is kept");
        start(ComposeKind::Forward, Some(&m), "me@barbican.test", &[]);
        let atts = ST.with(|s| s.borrow().attachments.clone());
        assert_eq!(atts.len(), 1);
        assert_eq!((atts[0].blob_id.as_str(), atts[0].name.as_str()), ("demo-tnef", "winmail.dat"));
        assert_eq!(draft_body(&m).attachments.iter().map(|a| a.blob_id.as_str()).collect::<Vec<_>>(), ["demo-tnef"]);
        reset();
    }

    /// v31-xacct: a forward of another account's message carries the original's attachments as
    /// blobs of that account; the window takes them out, carries them and puts them back as blobs
    /// of the sending account, and nothing is marked forwarded here (its id is another message).
    #[test]
    fn a_missing_attachments_mark_is_part_of_the_content() {
        let f = Fields { to: "a@b.c".into(), subject: "Re: x".into(), ..Default::default() };
        let marked = Fields { missing_attachments: Some("plan.pdf".into()), ..f.clone() };
        assert_ne!(content_key(&f), content_key(&marked), "the draft and its recovered copy are written again");
        assert_eq!(outgoing(&marked).missing_attachments.as_deref(), Some("plan.pdf"));
    }

    #[test]
    fn another_accounts_forward_takes_its_blobs_out_and_back() {
        reset();
        let m = serde_json::json!({"id": "b7", "subject": "Plan", "sentAt": "2026-12-01T10:00:00Z",
            "from": [{"email": "carol@barbican.test"}], "to": [{"email": "bob@barbican.test"}],
            "attachments": [{"blobId": "BOB-BLOB", "name": "plan.pdf", "type": "application/pdf", "size": 10}]});
        start(ComposeKind::Forward, Some(&m), "alice@barbican.test", &[]);
        assert_eq!(ST.with(|s| s.borrow().answering.clone()).as_deref(), Some("b7"));
        not_answering();
        let (atts, inline) = take_carried();
        assert_eq!(atts.iter().map(|a| a.blob_id.as_str()).collect::<Vec<_>>(), ["BOB-BLOB"]);
        assert!(inline.is_empty());
        assert_eq!(snapshot().attachment_count(), 0, "nothing of the other account's is sent while it is carried");
        let carried: Vec<Attachment> = atts.into_iter().map(|mut a| { a.blob_id = "ALICE-BLOB".into(); a }).collect();
        put_carried(carried, inline);
        let st = ST.with(|s| s.borrow().clone());
        assert_eq!(st.attachments.iter().map(|a| a.blob_id.as_str()).collect::<Vec<_>>(), ["ALICE-BLOB"]);
        assert_eq!(st.answering, None);
        reset();
    }
}
