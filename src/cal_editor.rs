//! The event editor (Bulwark components/calendar/event-modal.tsx and its parts): title, start
//! and end with an end date, all day, time zone, repeat with the custom recurrence editor
//! (recurrence-editor.tsx), calendar, show as (free/busy), visibility, location, guests with
//! suggestions from contacts (participant-input.tsx), reminders (alert-list-editor.tsx),
//! description. Saving an occurrence of a series writes the part of it the user picked
//! (recurrence-scope-dialog.tsx, lib/recurrence-scope-edit.ts). Also the quick create popover
//! (quick-create-popover.tsx). This is the editor's logic: what a save writes, not the form.
use crate::calendar::{self, server_ref};
use crate::jmap::Client;
use crate::recurrence::{self, duration_secs, duration_string, fmt_local, parse_local, Rule};
use crate::reminders::{self, EdRow};
use chrono::{Duration, Local, NaiveDate, NaiveDateTime, Timelike};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Person { pub name: String, pub email: String }

const EMAIL_OK: fn(&str) -> bool = |s: &str| {
    let s = s.trim();
    let Some((a, d)) = s.split_once('@') else { return false };
    !a.is_empty() && d.contains('.') && !d.starts_with('.') && !d.ends_with('.') && !s.contains(char::is_whitespace) && s.matches('@').count() == 1
};

pub fn initials(name: &str, email: &str) -> String {
    let src = if name.trim().is_empty() { email.split('@').next().unwrap_or("") } else { name };
    let parts: Vec<&str> = src.split(|c: char| c.is_whitespace() || c == '.' || c == '_' || c == '-').filter(|p| !p.is_empty()).collect();
    let s: String = match parts.len() { 0 => "?".into(), 1 => parts[0].chars().take(2).collect(), _ => parts.iter().take(2).filter_map(|p| p.chars().next()).collect() };
    s.to_uppercase()
}

/// The user's addresses: the login first (the organizer of new invitations), then identities.
pub fn me(c: &Client) -> Vec<String> {
    let mut v = vec![];
    if c.username.contains('@') { v.push(c.username.clone()); }
    for a in crate::my_addrs_cached() { if !v.iter().any(|x: &String| x.eq_ignore_ascii_case(&a)) { v.push(a); } }
    if v.is_empty() { v.push(c.username.clone()); }
    v
}

fn is_me(email: &str, me: &[String]) -> bool { me.iter().any(|m| m.eq_ignore_ascii_case(email.trim())) }

// ---------------- participants (Bulwark lib/calendar-participants.ts) ----------------

/// The event's own organizer: the owner participant, else organizerCalendarAddress / replyTo.
pub fn event_organizer(e: &Value) -> Option<Person> {
    if let Some(ps) = e["participants"].as_object() {
        let org_addr = e["organizerCalendarAddress"].as_str().map(|a| a.trim_start_matches("mailto:").to_lowercase());
        for p in ps.values() {
            let email = calendar::participant_email(p);
            if email.is_empty() { continue; }
            if p["roles"]["owner"] == true || org_addr.as_deref() == Some(email.to_lowercase().as_str()) {
                return Some(Person { name: p["name"].as_str().unwrap_or("").to_string(), email });
            }
        }
    }
    let addr = e["organizerCalendarAddress"].as_str().or(e["replyTo"]["imip"].as_str())?;
    let email = addr.trim().trim_start_matches("mailto:").to_string();
    (!email.is_empty()).then_some(Person { name: String::new(), email })
}

/// Whether the user writes the event as its organizer (Bulwark userOrganizes).
pub fn user_organizes(e: &Value, me: &[String]) -> bool {
    match event_organizer(e) { None => true, Some(o) => is_me(&o.email, me) || e["isOrigin"] == true }
}

/// The attendees as the editor lists them: each address once, without the organizer.
pub fn attendees_of(e: &Value) -> Vec<Person> {
    let org = event_organizer(e).map(|o| o.email.to_lowercase());
    let mut seen: Vec<String> = org.iter().cloned().collect();
    let mut out = vec![];
    if let Some(ps) = e["participants"].as_object() {
        for p in ps.values() {
            let email = calendar::participant_email(p);
            let key = email.to_lowercase();
            if key.is_empty() || seen.contains(&key) || p["roles"]["owner"] == true { continue; }
            seen.push(key);
            out.push(Person { name: p["name"].as_str().unwrap_or("").to_string(), email });
        }
    }
    out
}

/// The participants a save writes (Bulwark buildParticipantMap): the organizer, then each
/// attendee once. Known addresses keep their participant id and answer, unless the user as the
/// organizer moved the event (`ask_again`): then attendees answer anew, but the user's own stays.
pub fn build_participant_map(organizer: &Person, attendees: &[Person], existing: Option<&Value>, ask_again: bool, me: &[String]) -> Map<String, Value> {
    let mut known: HashMap<String, (String, Option<String>)> = HashMap::new();
    if let Some(ps) = existing.and_then(|v| v.as_object()) {
        for (id, p) in ps {
            let key = calendar::participant_email(p).to_lowercase();
            if key.is_empty() { continue; }
            let st = p["participationStatus"].as_str().map(String::from);
            match known.get_mut(&key) {
                None => { known.insert(key, (id.clone(), st)); }
                Some(seen) => if seen.1.as_deref().is_none_or(|s| s == "needs-action") && st.is_some() { seen.1 = st; },
            }
        }
    }
    let mut out = Map::new();
    let id_for = |key: &str, out: &Map<String, Value>| -> String {
        match known.get(key).map(|k| k.0.clone()) { Some(id) if !out.contains_key(&id) => id, _ => calendar::new_uid() }
    };
    let named = |p: &mut Value, n: &str| if !n.trim().is_empty() { p["name"] = json!(n.trim()); };
    let ok = organizer.email.trim().to_lowercase();
    let ostatus = known.get(&ok).and_then(|k| k.1.clone()).filter(|s| s != "needs-action").unwrap_or_else(|| "accepted".into());
    let oid = id_for(&ok, &out);
    let mut o = json!({"@type": "Participant", "email": organizer.email.trim(), "calendarAddress": format!("mailto:{}", organizer.email.trim()),
        "roles": {"owner": true}, "participationStatus": ostatus, "scheduleAgent": "server", "expectReply": false, "kind": "individual"});
    named(&mut o, &organizer.name);
    out.insert(oid, o);
    let mut seen = vec![ok];
    for a in attendees {
        let email = a.email.trim();
        let key = email.to_lowercase();
        if key.is_empty() || seen.contains(&key) { continue; }
        seen.push(key.clone());
        let status = if ask_again && !is_me(email, me) { None } else { known.get(&key).and_then(|k| k.1.clone()) }.unwrap_or_else(|| "needs-action".into());
        let id = id_for(&key, &out);
        let mut p = json!({"@type": "Participant", "email": email, "calendarAddress": format!("mailto:{email}"), "roles": {"attendee": true},
            "participationStatus": status, "scheduleAgent": "server", "expectReply": true, "kind": "individual"});
        named(&mut p, &a.name);
        out.insert(id, p);
    }
    out
}

/// The participant fields of a save (Bulwark participantFieldsToSave).
pub fn participant_fields(event: Option<&Value>, attendees: &[Person], me: &[String], rescheduled: bool) -> Map<String, Value> {
    let mut f = Map::new();
    if !attendees.is_empty() && !me.is_empty() {
        let organizer = event.and_then(event_organizer).unwrap_or(Person { name: String::new(), email: me[0].clone() });
        let ask = rescheduled && event.is_none_or(|e| user_organizes(e, me));
        f.insert("participants".into(), Value::Object(build_participant_map(&organizer, attendees, event.map(|e| &e["participants"]), ask, me)));
        if event.is_none_or(|e| !e["organizerCalendarAddress"].is_string()) {
            f.insert("organizerCalendarAddress".into(), json!(format!("mailto:{}", organizer.email)));
        }
    } else if attendees.is_empty() && event.is_some_and(|e| e["participants"].as_object().is_some_and(|p| !p.is_empty())) {
        let e = event.unwrap();
        f.insert("participants".into(), Value::Null);
        if !e["replyTo"].is_null() && e.get("replyTo").is_some() { f.insert("replyTo".into(), Value::Null); }
        if e["organizerCalendarAddress"].is_string() { f.insert("organizerCalendarAddress".into(), Value::Null); }
    }
    f
}

/// Participants with every attendee asked to answer again (Bulwark participantsAskedAgain).
pub fn asked_again(participants: &Value, me: &[String]) -> Value {
    let Some(ps) = participants.as_object() else { return participants.clone() };
    let mut out = Map::new();
    for (id, p) in ps {
        let mut p = p.clone();
        let email = calendar::participant_email(&p);
        if p["roles"]["owner"] != true && !is_me(&email, me) && p["participationStatus"].as_str().is_some_and(|s| s != "needs-action") {
            p["participationStatus"] = json!("needs-action");
        }
        out.insert(id.clone(), p);
    }
    Value::Object(out)
}

// ---------------- the form ----------------

/// What the editor holds, as plain values (for building the save).
#[derive(Clone, Debug)]
pub struct Form {
    pub title: String,
    pub description: String,
    pub location: String,
    pub start: NaiveDateTime,
    /// all day: the last day; timed: the end, both on the form's clock
    pub end: NaiveDateTime,
    pub all_day: bool,
    pub tz: Option<String>,
    pub calendar: String,
    pub repeat: i32,
    pub custom: Option<Rule>,
    pub use_default_alerts: bool,
    pub default_alerts: Option<Value>,
    pub rows: Vec<EdRow>,
    pub kept: Map<String, Value>,
    pub reserved_alert_ids: Vec<String>,
    pub attendees: Vec<Person>,
    pub send: bool,
    pub organizer: bool,
    pub freebusy: i32,
    pub privacy: Option<i32>,
    pub me: Vec<String>,
}

const PRIVACY: [&str; 3] = ["public", "private", "secret"];

/// The repeat rules the form gives.
pub fn form_rules(f: &Form) -> Value {
    match f.repeat {
        1 => json!([Rule::simple("daily").to_json()]),
        2 => json!([Rule::simple("weekly").to_json()]),
        3 => json!([Rule::simple("monthly").to_json()]),
        4 => json!([Rule::simple("yearly").to_json()]),
        5 => f.custom.as_ref().map(|r| json!([r.to_json()])).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

const RULE_KEYS: [&str; 2] = ["recurrenceRules", "recurrenceRule"];

fn rule_key(event: &Value) -> &'static str {
    if event.get(RULE_KEYS[1]).is_some() && event[RULE_KEYS[0]].as_array().is_none_or(Vec::is_empty) {
        RULE_KEYS[1]
    } else {
        RULE_KEYS[0]
    }
}

fn rule_value(key: &str, rules: Value) -> Value {
    if key == RULE_KEYS[1] && rules.is_array() { rules[0].clone() }
    else if key == RULE_KEYS[0] && rules.is_object() { json!([rules]) }
    else { rules }
}

fn rule_edit<'a>(data: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    data.get(key).or_else(|| RULE_KEYS.iter().find_map(|other| data.get(*other)))
}

/// The event data a save writes (Bulwark EventModal handleSave): every field the editor shows,
/// and only the status fields the user changed on an existing event. Returns the data and
/// whether scheduling messages go out.
pub fn build_data(f: &Form, event: Option<&Value>, occ: Option<(NaiveDateTime, NaiveDateTime)>) -> (Map<String, Value>, bool) {
    let mut d = Map::new();
    d.insert("title".into(), json!(f.title.trim()));
    let start = if f.all_day { f.start.date().and_hms_opt(0, 0, 0).unwrap() } else { f.start };
    d.insert("start".into(), json!(fmt_local(start)));
    let duration = if f.all_day {
        let last = if f.end.date() < f.start.date() { f.start.date() } else { f.end.date() };
        format!("P{}D", (last - f.start.date()).num_days() + 1)
    } else {
        let lasted_no_time = event.is_some_and(|e| e["showWithoutTime"] != true && duration_secs(e["duration"].as_str().unwrap_or("PT1H")) == Some(0));
        let mut end = f.end;
        if end < start || (end == start && !lasted_no_time) { end = start + Duration::hours(1); }
        let ms = recurrence::zone_to_utc_ms(end, f.tz.as_deref()) - recurrence::zone_to_utc_ms(start, f.tz.as_deref());
        duration_string(ms.max(0) / 1000)
    };
    d.insert("duration".into(), json!(duration));
    d.insert("timeZone".into(), if f.all_day { Value::Null } else { f.tz.as_ref().map(|t| json!(t)).unwrap_or(Value::Null) });
    d.insert("showWithoutTime".into(), json!(f.all_day));
    if let Some(e) = event {
        d.extend(calendar_move_patch(&calendar::first_calendar(e), &f.calendar));
    } else {
        d.insert("calendarIds".into(), json!({ f.calendar.clone(): true }));
    }
    // status, free/busy, privacy (Bulwark savedStatusFields)
    let fb = if f.freebusy == 1 { "free" } else { "busy" };
    match event {
        None => {
            d.insert("status".into(), json!("confirmed"));
            d.insert("freeBusyStatus".into(), json!(fb));
            d.insert("privacy".into(), json!(f.privacy.map(|p| PRIVACY[p.clamp(0, 2) as usize]).unwrap_or("public")));
            d.insert("uid".into(), json!(calendar::new_uid()));
        }
        Some(e) => {
            if fb != e["freeBusyStatus"].as_str().unwrap_or("busy") { d.insert("freeBusyStatus".into(), json!(fb)); }
            if let Some(p) = f.privacy.map(|p| PRIVACY[p.clamp(0, 2) as usize]) {
                if p != e["privacy"].as_str().unwrap_or("public") { d.insert("privacy".into(), json!(p)); }
            }
        }
    }
    let desc = f.description.trim();
    match event {
        None if !desc.is_empty() => { d.insert("description".into(), json!(desc)); }
        Some(e) if desc != description_text(e).trim() => {
            d.insert("description".into(), json!(desc));
            if e["descriptionContentType"].is_string() { d.insert("descriptionContentType".into(), json!("text/plain")); }
        }
        _ => {}
    }
    // where: a link is a virtual location
    let loc = f.location.trim();
    let had_loc = event.is_some_and(|e| e["locations"].as_object().is_some_and(|o| !o.is_empty()));
    let had_virtual = event.is_some_and(|e| e["virtualLocations"].as_object().is_some_and(|o| !o.is_empty()));
    let unchanged = event.is_some_and(|e| calendar::location_of(e) == loc);
    if !unchanged {
        if loc.starts_with("http://") || loc.starts_with("https://") {
            d.insert("virtualLocations".into(), json!({"vl1": {"@type": "VirtualLocation", "uri": loc}}));
            if had_loc { d.insert("locations".into(), Value::Null); }
        } else if !loc.is_empty() {
            // the place keeps its id (and any coordinates) when it had one
            let (lid, mut l) = event.and_then(|e| e["locations"].as_object()).and_then(|o| o.iter().next().map(|(k, v)| (k.clone(), v.clone())))
                .unwrap_or_else(|| ("l1".into(), json!({"@type": "Location"})));
            l["name"] = json!(loc);
            d.insert("locations".into(), json!({ lid: l }));
            if had_virtual { d.insert("virtualLocations".into(), Value::Null); }
        } else {
            if had_loc { d.insert("locations".into(), Value::Null); }
            if had_virtual { d.insert("virtualLocations".into(), Value::Null); }
        }
    }
    // repeat
    let rules = form_rules(f);
    let key = event.map_or(RULE_KEYS[0], rule_key);
    if !rules.is_null() {
        d.insert(key.into(), rule_value(key, rules.clone()));
    } else if let Some(e) = event.filter(|e| !recurrence::rules(e).is_empty()) {
        d.insert(key.into(), Value::Null);
        if e["recurrenceOverrides"].is_object() { d.insert("recurrenceOverrides".into(), Value::Null); }
        if e["excludedRecurrenceRules"].is_array() { d.insert("excludedRecurrenceRules".into(), Value::Null); }
    }
    // reminders
    if f.use_default_alerts {
        d.insert("useDefaultAlerts".into(), json!(true));
        if event.is_some() { d.insert("alerts".into(), f.default_alerts.clone().unwrap_or(Value::Null)); }
    } else {
        d.extend(reminders::build_alerts_patch(event, &f.rows, &f.kept, &f.reserved_alert_ids));
    }
    // guests: only the organizer invites
    let rule_changed = event.is_some_and(|e| !recurrence::same_rules(&e[key], &rules));
    let moved = match (event, occ) {
        (Some(e), Some((os, oe))) => {
            let new_dur = duration_secs(&duration).unwrap_or(0);
            os != start || (oe - os).num_seconds() != new_dur || (e["showWithoutTime"] == true) != f.all_day
        }
        (Some(e), None) => e["start"].as_str().and_then(parse_local) != Some(start) || e["duration"].as_str() != Some(duration.as_str()) || (e["showWithoutTime"] == true) != f.all_day,
        _ => false,
    };
    let tz_changed = event.is_some_and(|e| !f.all_day && e["timeZone"].as_str() != f.tz.as_deref());
    if f.organizer {
        d.extend(participant_fields(event, &f.attendees, &f.me, moved || tz_changed || rule_changed));
    }
    let send = f.organizer && !f.attendees.is_empty() && f.send;
    (d, send)
}

const CALENDAR_PATH: &str = "calendarIds/";

pub(crate) fn calendar_membership_path(id: &str) -> String {
    format!("{CALENDAR_PATH}{}", id.replace('~', "~0").replace('/', "~1"))
}

/// Move the selected membership and preserve every other calendar link.
pub(crate) fn calendar_move_patch(from: &str, to: &str) -> Map<String, Value> {
    let mut patch = Map::new();
    if !to.is_empty() && to != from {
        if !from.is_empty() { patch.insert(calendar_membership_path(from), Value::Null); }
        patch.insert(calendar_membership_path(to), json!(true));
    }
    patch
}

/// An event's description as the editor shows it (HTML as its text).
pub fn description_text(e: &Value) -> String {
    let d = e["description"].as_str().unwrap_or("");
    if e["descriptionContentType"].as_str().is_some_and(|t| t.contains("html")) || (d.contains("</") && d.contains('>')) {
        let mut out = String::new();
        let mut tag = false;
        for ch in d.replace("<br>", "\n").replace("<br/>", "\n").replace("</p>", "\n").chars() {
            match ch { '<' => tag = true, '>' => tag = false, c if !tag => out.push(c), _ => {} }
        }
        out.replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").trim().to_string()
    } else { d.to_string() }
}

// ---------------- series edits (Bulwark lib/recurrence-scope-edit.ts) ----------------

const OVERRIDE_KEYS: [&str; 7] = ["title", "description", "locations", "virtualLocations", "freeBusyStatus", "participants", "alerts"];

/// The override one occurrence gets: what the editor changed against the series, its new start
/// and length on the series' clock, merged into an override it already had.
pub fn occurrence_override(master: &Value, rid: &str, data: &Map<String, Value>, new_start: NaiveDateTime) -> Value {
    let mut o = master["recurrenceOverrides"][rid].as_object().cloned().unwrap_or_default();
    for k in OVERRIDE_KEYS {
        if let Some(v) = data.get(k) {
            if master.get(k) != Some(v) && !(v.is_null() && master.get(k).is_none_or(|x| x.is_null())) { o.insert(k.into(), v.clone()); }
        }
    }
    let rid_t = parse_local(rid);
    if Some(new_start) != rid_t { o.insert("start".into(), json!(fmt_local(new_start))); } else { o.remove("start"); }
    if let Some(dur) = data.get("duration") {
        if master.get("duration") != Some(dur) { o.insert("duration".into(), dur.clone()); } else { o.remove("duration"); }
    }
    if let Some(sw) = data.get("showWithoutTime") {
        if (master["showWithoutTime"] == true) != (*sw == true) { o.insert("showWithoutTime".into(), sw.clone()); }
    }
    o.remove("excluded");
    Value::Object(o)
}

/// The update that writes one override (a pointer into the map, or the whole map when the
/// series has none: a pointer into a missing map fails).
pub fn override_patch(master: &Value, rid: &str, value: Value) -> Map<String, Value> {
    let mut p = Map::new();
    if master["recurrenceOverrides"].as_object().is_some_and(|m| !m.is_empty()) {
        p.insert(format!("recurrenceOverrides/{rid}"), value);
    } else {
        p.insert("recurrenceOverrides".into(), json!({ rid: value }));
    }
    p
}

/// End the series just before `rid` (Bulwark truncateSeries): its rules get an UNTIL a second
/// before, and the overrides from `rid` on go.
pub fn truncate_patch(master: &Value, rid: &str) -> Map<String, Value> {
    let split = parse_local(rid).unwrap_or_default();
    let until = fmt_local(split.checked_sub_signed(Duration::seconds(1)).unwrap_or(split));
    let key = rule_key(master);
    let start = master["start"].as_str().and_then(parse_local).unwrap_or_default();
    let rules: Vec<Value> = recurrence::rules(master).iter().filter_map(|r| {
        let mut rule = r.as_object()?.clone();
        if rule.get("until").and_then(Value::as_str).and_then(parse_local).is_some_and(|end| end < split)
            || rule.get("count").and_then(Value::as_i64).is_some_and(|count| recurrence::occurrences_before(start, &Rule::parse(r), split) >= count) {
            return Some(Value::Object(rule));
        }
        rule.insert("until".into(), json!(until));
        rule.remove("count");
        Some(Value::Object(rule))
    }).collect();
    let mut patch = Map::new();
    if !rules.is_empty() { patch.insert(key.into(), rule_value(key, Value::Array(rules))); }
    if let Some(m) = master["recurrenceOverrides"].as_object() {
        for k in m.keys() {
            if parse_local(k).is_some_and(|t| t >= split) { patch.insert(format!("recurrenceOverrides/{k}"), Value::Null); }
        }
    }
    patch
}

/// The new series "this and following" becomes (Bulwark followingSeriesData): the old one's
/// details with the editor's changes, from the occurrence on, with what is left of its COUNT
/// (or the editor's new rule), a UID of its own and every attendee asked again. Also returns
/// the number of future exceptions left out of the successor.
pub fn following_series(master: &Value, rid: &str, data: &Map<String, Value>, me: &[String]) -> (Map<String, Value>, usize) {
    const KEEP: [&str; 18] = ["title", "description", "descriptionContentType", "locations", "virtualLocations", "links", "keywords", "categories", "color",
        "locale", "status", "freeBusyStatus", "privacy", "calendarIds", "useDefaultAlerts", "duration", "timeZone", "showWithoutTime"];
    let mut n = Map::new();
    for k in KEEP { if let Some(v) = master.get(k).filter(|v| !v.is_null()) { n.insert(k.into(), v.clone()); } }
    if master["useDefaultAlerts"] != true && master["alerts"].is_object() { n.insert("alerts".into(), master["alerts"].clone()); }
    if master["participants"].is_object() { n.insert("participants".into(), master["participants"].clone()); }
    if master["organizerCalendarAddress"].is_string() { n.insert("organizerCalendarAddress".into(), master["organizerCalendarAddress"].clone()); }
    let key = rule_key(master);
    let changed_rule = rule_edit(data, key).filter(|r| !recurrence::same_rules(r, &master[key]));
    for (k, v) in data {
        if let Some(id) = k.strip_prefix(CALENDAR_PATH) {
            let calendars = n.entry("calendarIds").or_insert_with(|| json!({})).as_object_mut().expect("calendar IDs map");
            let id = id.replace("~1", "/").replace("~0", "~");
            if v.is_null() { calendars.remove(&id); } else { calendars.insert(id, v.clone()); }
            continue;
        }
        if RULE_KEYS.contains(&k.as_str()) || k == "recurrenceOverrides" || k == "excludedRecurrenceRules" { continue; }
        if v.is_null() { n.remove(k); } else { n.insert(k.clone(), v.clone()); }
    }
    let split = parse_local(rid).unwrap_or_default();
    let next_start = n.get("start").and_then(Value::as_str).and_then(parse_local).unwrap_or(split);
    let start = master["start"].as_str().and_then(parse_local).unwrap_or_default();
    let same_schedule = changed_rule.is_none() && next_start == split
        && n.get("timeZone").and_then(Value::as_str) == master["timeZone"].as_str()
        && n.get("showWithoutTime").is_some_and(|v| *v == true) == (master["showWithoutTime"] == true);
    if same_schedule {
        if let Some(exclusions) = master["excludedRecurrenceRules"].as_array() {
            let remaining: Vec<_> = exclusions.iter().filter_map(|rule| {
                let mut rule = rule.clone();
                if let Some(count) = rule["count"].as_i64() {
                    let left = count - recurrence::exclusions_before(start, &Rule::parse(&rule), split);
                    if left <= 0 { return None; }
                    rule["count"] = json!(left);
                }
                Some(rule)
            }).collect();
            if !remaining.is_empty() { n.insert("excludedRecurrenceRules".into(), json!(remaining)); }
        }
    }
    let rules = if let Some(rule) = changed_rule { rule.clone() } else {
        Value::Array(recurrence::rules(master).iter().cloned().map(|mut r| {
            if let Some(c) = r["count"].as_i64() {
                r["count"] = json!((c - recurrence::occurrences_before(start, &Rule::parse(&r), split)).max(1));
            }
            r
        }).collect())
    };
    let rules = rule_value(key, rules);
    let mut dropped = 0;
    if let Some(overrides) = master["recurrenceOverrides"].as_object() {
        let rule_values = if rules.is_object() { std::slice::from_ref(&rules) } else { rules.as_array().map(Vec::as_slice).unwrap_or_default() };
        let rules: Vec<_> = rule_values.iter().take(recurrence::MAX_RULES).map(Rule::parse).collect();
        let clock_shift = next_start.time() - split.time();
        let mut future = Map::new();
        for (key, value) in overrides {
            let Some(original) = parse_local(key).filter(|date| *date > split) else { continue };
            // Keep the original date, even when the new DTSTART is on a different weekday.
            let candidate = original.date().and_time(original.time().overflowing_add_signed(clock_shift).0);
            if same_schedule || (changed_rule.is_none() && rules.iter().any(|rule| recurrence::has_rule_start(next_start, rule, candidate))) {
                future.insert(if candidate == original { key.clone() } else { fmt_local(candidate) }, value.clone());
            } else { dropped += 1; }
        }
        if !future.is_empty() { n.insert("recurrenceOverrides".into(), Value::Object(future)); }
    }
    if !rules.is_null() { n.insert(key.into(), rules); }
    if !n.contains_key("start") { n.insert("start".into(), json!(rid)); }
    n.insert("uid".into(), json!(calendar::new_uid()));
    n.insert("@type".into(), json!("Event"));
    if let Some(p) = n.get("participants").cloned() { n.insert("participants".into(), asked_again(&p, me)); }
    (n, dropped)
}

/// The series update of "all events" (Bulwark seriesUpdatesFromOccurrence): the series moves by
/// as much as the occurrence did; a repeat the user left alone stays as it is.
pub fn series_update(master: &Value, occ_start: NaiveDateTime, data: &Map<String, Value>) -> Map<String, Value> {
    let mut d = data.clone();
    let new_start = d.get("start").and_then(|v| v.as_str()).and_then(parse_local);
    let mstart = master["start"].as_str().and_then(parse_local);
    match (new_start, mstart) {
        (Some(ns), Some(ms)) if ns != occ_start => { d.insert("start".into(), json!(fmt_local(ms + (ns - occ_start)))); }
        _ => { d.remove("start"); }
    }
    let key = rule_key(master);
    let change = rule_edit(&d, key).filter(|r| !recurrence::same_rules(r, &master[key])).cloned();
    for k in RULE_KEYS { d.remove(k); }
    if let Some(change) = change { d.insert(key.into(), rule_value(key, change)); }
    d
}

// ---------------- opening ----------------

/// Whether the user can write events into a calendar (`subscription`: it is a webcal
/// subscription, whose events come from its address).
pub fn writable(cal: &Value, subscription: bool) -> bool {
    if subscription { return false; }
    let r = &cal["myRights"];
    !r.is_object() || r["mayWriteAll"] == true || r["mayWriteOwn"] == true || r["mayAddItems"] == true
}

/// How a calendar is named in the editor's list: "Team (Bob)" for one shared by Bob.
pub fn calendar_label(c: &Value) -> String {
    let n = c["name"].as_str().unwrap_or("Calendar");
    match c["_owner"].as_str() { Some(o) if !o.is_empty() => format!("{n} ({o})"), _ => n.to_string() }
}

/// A new event's start: `date` at `hour:minute`, the next full hour when `hour` < 0; it lasts an hour.
pub fn new_event_times(date: NaiveDate, hour: i32, minute: i32) -> (NaiveDateTime, NaiveDateTime) {
    let h = if hour >= 0 { hour } else { (Local::now().hour() as i32 + 1).min(23) };
    let start = date.and_hms_opt(h as u32, minute.clamp(0, 59) as u32, 0).unwrap();
    (start, start + Duration::hours(1))
}

/// The occurrence an id ("id|recurrenceId", or the event's own id) opens: its start and end on the
/// event's own clock, and the override patch it carries.
pub fn occurrence_of(e: &Value, rid: Option<&str>) -> (NaiveDateTime, NaiveDateTime, Option<Value>) {
    let dur = recurrence::event_duration(e);
    let s = e["start"].as_str().and_then(parse_local).unwrap_or_else(|| Local::now().naive_local());
    let (mut start, mut end) = (s, s + dur);
    let mut patch = None;
    if let Some(r) = rid.and_then(parse_local) {
        if let Some(o) = recurrence::occurrences(e, r - Duration::days(1), r + Duration::days(2)).into_iter().find(|o| o.rid.as_deref() == rid) {
            start = o.start;
            end = o.end;
            patch = o.patch;
        } else { start = r; end = r + dur; }
    }
    (start, end, patch)
}

/// The editor's repeat choice for an event's first rule: 0 none, 1 daily, 2 weekly, 3 monthly,
/// 4 yearly, 5 custom (with the rule).
pub fn repeat_choice(e: &Value) -> (i32, Option<Rule>) {
    match recurrence::rules(e).first().map(Rule::parse) {
        None => (0, None),
        Some(r) if r.is_simple() => (match r.freq.as_str() { "daily" => 1, "weekly" => 2, "monthly" => 3, _ => 4 }, None),
        Some(r) => (5, Some(r)),
    }
}

/// How the organizer is named in the editor: empty when the user organizes it themselves.
pub fn organizer_label(organizer: Option<&Person>, is_org: bool, me: &[String]) -> String {
    match organizer {
        Some(o) if !is_org || !is_me(&o.email, me) => if o.name.is_empty() { o.email.clone() } else { format!("{} <{}>", o.name, o.email) },
        _ => String::new(),
    }
}

// ---------------- people ----------------

/// A guest's answer as the editor lists it, with its tone.
pub fn status_label(s: Option<&str>) -> (&'static str, i32) {
    match s { Some("accepted") => ("Accepted", 1), Some("tentative") => ("Maybe", 2), Some("declined") => ("Declined", 3), Some("delegated") => ("Delegated", 4), _ => ("No reply", 0) }
}

/// Add `people` to the guests: valid addresses not yet listed, never the organizer (listed on its
/// own), nor the user when they organize an event without one.
pub fn add_attendees(have: &mut Vec<Person>, people: Vec<Person>, organizer: Option<&str>, is_organizer: bool, mine: &[String]) {
    let org = organizer.map(|o| o.to_lowercase());
    for p in people {
        let key = p.email.trim().to_lowercase();
        if !EMAIL_OK(&key) || have.iter().any(|a| a.email.eq_ignore_ascii_case(&key)) { continue; }
        if org.as_deref() == Some(key.as_str()) || (is_organizer && is_me(&key, mine) && org.is_none()) { continue; }
        have.push(Person { name: p.name.trim().to_string(), email: p.email.trim().to_string() });
    }
}

/// "Name <a@b.c>" or a bare address.
pub fn parse_person(t: &str) -> Option<Person> {
    let t = t.trim();
    if let (Some(l), Some(r)) = (t.rfind('<'), t.rfind('>')) {
        let email = t[l + 1..r].trim();
        return EMAIL_OK(email).then(|| Person { name: t[..l].trim().trim_matches('"').to_string(), email: email.to_string() });
    }
    EMAIL_OK(t).then(|| Person { name: String::new(), email: t.to_string() })
}

// ---------------- reminders ----------------

/// The calendar's default reminders for the editor's calendar (`cal_id`, `cal`) and all-day
/// state. Stalwart copies the defaults into an event when it is created: an event that stays in
/// its calendar and keeps its all-day state shows that copy (Bulwark defaultAlerts).
pub fn editor_defaults(event: Option<&Value>, cal: Option<&Value>, cal_id: &str, all_day: bool) -> Option<Value> {
    if let Some(e) = event.filter(|e| e["useDefaultAlerts"] == true && e["alerts"].as_object().is_some_and(|m| !m.is_empty())
        && calendar::first_calendar(e) == cal_id && (e["showWithoutTime"] == true) == all_day) {
        return Some(e["alerts"].clone());
    }
    reminders::calendar_defaults(cal, all_day)
}

/// Alert ids a save must not reuse: the default alert ids of the target calendar and of the
/// calendars the event is in (Stalwart drops alerts under default-alert ids).
pub fn reserved_alert_ids(cals: &[Value], cal_id: &str, event: Option<&Value>) -> Vec<String> {
    cals.iter().filter(|c| c["id"] == cal_id || event.is_some_and(|e| e["calendarIds"].get(c["id"].as_str().unwrap_or("")).is_some()))
        .flat_map(|c| [c["defaultAlertsWithTime"].as_object(), c["defaultAlertsWithoutTime"].as_object()].into_iter().flatten().flat_map(|m| m.keys().cloned()).collect::<Vec<_>>()).collect()
}

// ---------------- times and zones ----------------

/// A moved start moves the end along, keeping the length (Bulwark shiftedEnd): the new end, or
/// `None` when nothing moves.
pub fn shifted_end(prev_start: NaiveDateTime, prev_end: NaiveDateTime, new_start: NaiveDateTime) -> Option<NaiveDateTime> {
    (prev_end >= prev_start && new_start != prev_start).then(|| new_start + (prev_end - prev_start))
}

/// The time range on the local clock when the form's zone differs from the user's.
pub fn your_time(s: NaiveDateTime, e: NaiveDateTime, all_day: bool, tz: &str) -> String {
    let local = crate::platform::local_tz();
    if all_day || tz.is_empty() || tz == local { return String::new(); }
    let (ls, le) = (recurrence::zone_to_local(s, Some(tz)), recurrence::zone_to_local(e, Some(tz)));
    let fmt = crate::cal_fmt::DateFmt::current();
    let range = if ls.date() != le.date() {
        format!("{}{dash}{}", fmt.stamp(ls, false, true), fmt.stamp(le, false, true), dash = crate::cal_fmt::DASH)
    } else if ls.date() != s.date() {
        format!("{} · {}", fmt.day(ls.date()), fmt.time_range(ls, le))
    } else { fmt.time_range(ls, le) };
    format!("Your time: {range}")
}

// ---------------- saving ----------------

/// The data a new event is created with: no override fields, no nulls.
pub fn new_event_data(mut data: Map<String, Value>) -> Value {
    data.insert("@type".into(), json!("Event"));
    for k in ["recurrenceOverrides", "excludedRecurrenceRules", "replyTo"] { data.remove(k); }
    data.retain(|_, v| !v.is_null());
    Value::Object(data)
}

/// Create an event in account `acc`; its server id.
pub fn create(c: &Client, acc: &str, ev: Value, send: bool) -> Result<String, String> {
    let r = c.call(json!([["CalendarEvent/set", {"accountId": acc, "sendSchedulingMessages": send, "create": {"e": ev}}, "s"]]))?;
    r[0][1]["created"]["e"]["id"].as_str().map(String::from).ok_or_else(|| crate::jmap::set_error(&r[0][1]["notCreated"]["e"]))
}

/// Update an event (namespaced id) with a patch; calendarIds are written as server ids.
pub fn update(c: &Client, id: &str, mut patch: Map<String, Value>, send: bool) -> Result<(), String> {
    let (acc, sid) = server_ref(c, id);
    if let Some(ci) = patch.get("calendarIds").cloned() { patch.insert("calendarIds".into(), calendar::server_calendar_ids(&ci)); }
    let link_paths: Vec<_> = patch.keys().filter_map(|k| k.strip_prefix(CALENDAR_PATH).map(|id| (k.clone(), id.replace("~1", "/").replace("~0", "~")))).collect();
    for (path, namespaced) in link_paths {
        let (account, raw) = server_ref(c, &namespaced);
        if account != acc { return Err("The calendar belongs to a different account.".into()); }
        let value = patch.remove(&path).unwrap();
        patch.insert(calendar_membership_path(&raw), value);
    }
    update_in_state(c, &acc, &sid, patch, send, None)
}

fn update_in_state(c: &Client, acc: &str, sid: &str, patch: Map<String, Value>, send: bool, state: Option<&str>) -> Result<(), String> {
    let mut args = json!({"accountId": acc, "sendSchedulingMessages": send, "update": {sid: patch}});
    if let Some(state) = state { args["ifInState"] = json!(state); }
    let r = c.call(json!([["CalendarEvent/set", args, "s"]]))?;
    let body = &r[0][1];
    if body["notUpdated"][sid].is_object() { return Err(crate::jmap::set_error(&body["notUpdated"][sid])); }
    if body["updated"].get(sid).is_some() { Ok(()) } else { Err("The server did not confirm the event update.".into()) }
}

pub fn destroy(c: &Client, id: &str, send: bool) -> Result<(), String> {
    let (acc, sid) = server_ref(c, id);
    let r = c.call(json!([["CalendarEvent/set", {"accountId": acc, "sendSchedulingMessages": send, "destroy": [sid.clone()]}, "s"]]))?;
    if r[0][1]["notDestroyed"][&sid].is_object() { return Err(crate::jmap::set_error(&r[0][1]["notDestroyed"][&sid])); }
    Ok(())
}


static SPLIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn split_journals(c: &Client) -> std::path::PathBuf {
    use sha2::{Digest, Sha256};
    let owner = Sha256::digest(c.key_for(&c.account_for(calendar::CAL)));
    crate::config_dir().join("calendar-splits").join(format!("{owner:x}"))
}

fn split_journal(c: &Client, id: &str) -> std::path::PathBuf {
    use sha2::{Digest, Sha256};
    split_journals(c).join(format!("{:x}.json", Sha256::digest(id)))
}

pub(crate) fn split_schedule(event: &Value) -> Value {
    let mut schedule = Map::new();
    for key in ["uid", "start", "timeZone", "showWithoutTime", "recurrenceRule", "recurrenceRules",
        "excludedRecurrenceRules", "recurrenceOverrides", "calendarIds"] {
        if let Some(value) = event.get(key).filter(|value| !value.is_null()) {
            let value = if key == "calendarIds" { calendar::server_calendar_ids(value) } else { value.clone() };
            if key != "recurrenceOverrides" || value.as_object().is_none_or(|entries| !entries.is_empty()) {
                schedule.insert(key.into(), value);
            }
        }
    }
    Value::Object(schedule)
}

fn read_split(path: &std::path::Path) -> Result<Option<Value>, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| format!("Could not read the pending calendar split: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Could not read the pending calendar split: {e}")),
    }
}

fn write_split(path: &std::path::Path, pending: &Value) -> Result<(), String> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let save = || -> std::io::Result<()> {
        std::fs::create_dir_all(path.parent().expect("calendar split journal in profile"))?;
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(pending.to_string().as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    };
    save().map_err(|e| format!("Could not record the calendar split: {e}"))
}

fn read_split_original(c: &Client, account: &str, id: &str) -> Result<(Option<Value>, String), String> {
    let r = c.call(json!([["CalendarEvent/get", {"accountId": account, "ids": [id]}, "g"]]))?;
    let body = &r[0][1];
    let state = body["state"].as_str().ok_or("The server did not return the calendar state.")?;
    let events = body["list"].as_array().ok_or("The server did not return the original calendar series.")?;
    Ok((events.iter().find(|event| event["id"] == id).cloned(), state.into()))
}

pub(crate) const SPLIT_REVIEW_NOTICE: &str = "This and following was interrupted — review the series";

#[derive(Debug)]
enum SplitError { Review(String), Failed(String) }

impl From<String> for SplitError {
    fn from(error: String) -> Self { Self::Failed(error) }
}

impl From<&str> for SplitError {
    fn from(error: &str) -> Self { Self::Failed(error.into()) }
}

impl SplitError {
    fn message(self) -> String {
        match self { Self::Review(_) => SPLIT_REVIEW_NOTICE.into(), Self::Failed(error) => error }
    }
}

fn same_successor_schedule(actual: &Value, planned: &Value) -> bool {
    fn rules(values: &[Value]) -> Vec<Value> {
        values.iter().cloned().map(|mut rule| {
            if let Some(rule) = rule.as_object_mut() {
                rule.remove("@type");
                if rule.get("interval").is_some_and(|interval| *interval == 1) { rule.remove("interval"); }
                if let Some(days) = rule.get_mut("byDay").and_then(Value::as_array_mut) {
                    for day in days { if let Some(day) = day.as_object_mut() { day.remove("@type"); } }
                }
            }
            rule
        }).collect()
    }
    let exclusions = |event: &Value| rules(event["excludedRecurrenceRules"].as_array().map_or(&[], Vec::as_slice));
    let a = split_schedule(actual);
    let b = split_schedule(planned);
    (actual["showWithoutTime"] == true) == (planned["showWithoutTime"] == true)
        && ["start", "timeZone", "recurrenceOverrides"].iter().all(|&key| a[key] == b[key])
        && rules(recurrence::rules(actual)) == rules(recurrence::rules(planned))
        && exclusions(actual) == exclusions(planned)
}

/// Check the successor's schedule and guard truncation with the state from before the UID lookup.
fn finish_split(c: &Client, path: &std::path::Path, pending: &Value) -> Result<usize, SplitError> {
    let field = |key: &str| pending[key].as_str().ok_or("The pending calendar split is incomplete.");
    let account = field("account")?;
    let id = field("id")?;
    let uid = pending["next"]["uid"].as_str().ok_or("The pending calendar split has no successor UID.")?;
    let patch = pending["truncate"].as_object().ok_or("The pending calendar split has no update.")?;
    let send = pending["send"] == true;
    let mut after = pending["before"].clone();
    calendar::apply_event_patch(&mut after, patch);
    let after = split_schedule(&after);

    let review = || SplitError::Review(calendar::ns(&c.account_for(calendar::CAL), account, id));
    let lookup = || {
        let (original, state) = read_split_original(c, account, id)?;
        let ids = c.query_all("CalendarEvent/query", account, json!({"filter":{"uid":uid}}))?;
        let events = c.get_all("CalendarEvent/get", account, &ids, None)?;
        let successor = match (ids.as_slice(), events.as_slice()) {
            ([], []) => None,
            ([_], [event]) if event["uid"] == uid => Some(event.clone()),
            _ => return Err(review()),
        };
        Ok::<_, SplitError>((original, state, successor))
    };
    let can_truncate = |original: &Value| {
        let current = split_schedule(original);
        if current == after { Ok(false) }
        else if current == pending["before"] { Ok(true) }
        else { Err(review()) }
    };

    let (mut original, mut state, mut successor) = lookup()?;
    if successor.is_none() {
        let event = original.as_ref().ok_or("The original calendar series is gone.")?;
        if !can_truncate(event)? { return clear_split(path, pending); }
        validate_split_plan(pending).map_err(|_| review())?;
        let reply = c.request(json!([["CalendarEvent/set", {"accountId": account, "ifInState": state,
            "sendSchedulingMessages": send, "create": {"e": pending["next"]}}, "s"]]));
        (original, state, successor) = lookup()?;
        if successor.is_none() {
            // A confirmed item refusal lets the user correct the edit. Transport and
            // method errors leave the journal for another reconciliation by UID.
            if let Ok(r) = reply {
                if let Some(error) = r.first().and_then(|r| r[1]["notCreated"].get("e"))
                    .filter(|error| error["type"] != "alreadyExists") {
                    std::fs::remove_file(path).map_err(|e| format!("Could not clear the pending calendar split: {e}"))?;
                    return Err(crate::jmap::set_error(error).into());
                }
            }
            return Err("The calendar split is waiting for the server to confirm the successor.".into());
        }
    }

    if let Some(original) = original {
        if can_truncate(&original)? {
            validate_split_plan(pending).map_err(|_| review())?;
            if !successor.as_ref().is_some_and(|event| same_successor_schedule(event, &pending["next"])) {
                return Err(review());
            }
            update_in_state(c, account, id, patch.clone(), send, Some(&state))?;
        }
    }
    clear_split(path, pending)
}

fn clear_split(path: &std::path::Path, pending: &Value) -> Result<usize, SplitError> {
    std::fs::remove_file(path).map_err(|e| format!("Could not clear the pending calendar split: {e}"))?;
    Ok(pending["dropped"].as_u64().unwrap_or(0) as usize)
}

fn save_split(c: &Client, path: &std::path::Path, pending: &Value) -> Result<usize, String> {
    let _lock = SPLIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = read_split(path)? {
        let dropped = finish_split(c, path, &existing).map_err(SplitError::message)?;
        let mut previous = existing;
        previous["next"]["uid"] = pending["next"]["uid"].clone();
        if &previous == pending { return Ok(dropped); }
        return Err("An earlier split was recovered. Reopen the event to make further changes.".into());
    }
    write_split(path, pending)?;
    finish_split(c, path, pending).map_err(SplitError::message)
}

#[derive(Default)]
pub(crate) struct SplitRecovery {
    pub review: Vec<String>,
    pub error: Option<String>,
}

/// Finish interrupted splits before displaying the next server snapshot.
pub(crate) fn reconcile_split(c: &Client) -> SplitRecovery {
    let mut result = SplitRecovery::default();
    let entries = match std::fs::read_dir(split_journals(c)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return result,
        Err(error) => {
            result.error = Some(format!("Could not find pending calendar splits: {error}"));
            return result;
        }
    };
    for entry in entries {
        match entry {
            Ok(entry) if entry.path().extension().is_some_and(|ext| ext == "json") => match reconcile_split_at(c, &entry.path()) {
                Err(SplitError::Review(id)) => result.review.push(id),
                Err(SplitError::Failed(error)) => result.error = Some(error),
                Ok(()) => {}
            },
            Err(error) => result.error = Some(format!("Could not read a pending calendar split: {error}")),
            _ => {}
        }
    }
    result.review.sort();
    result
}

fn reconcile_split_at(c: &Client, path: &std::path::Path) -> Result<(), SplitError> {
    let _lock = SPLIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pending) = read_split(path)? { finish_split(c, path, &pending)?; }
    Ok(())
}

fn split_plan(c: &Client, master: &Value, rid: &str, data: &Map<String, Value>, send: bool, me: &[String]) -> Value {
    let (mut next, dropped) = following_series(master, rid, data, me);
    if let Some(ci) = next.get("calendarIds").cloned() { next.insert("calendarIds".into(), calendar::server_calendar_ids(&ci)); }
    let (account, id) = server_ref(c, master["id"].as_str().unwrap_or(""));
    json!({"account": account, "id": id, "rid": rid, "before": split_schedule(master),
        "truncate": truncate_patch(master, rid), "next": next, "send": send, "dropped": dropped})
}

const SPLIT_EXTRA: &str = "This occurrence is outside the main repeat rule.";
pub(crate) const SPLIT_EXCLUSION: &str = "Splitting here would change the exclusion rules.";

pub(crate) fn split_date_refusal(master: &Value, rid: &str) -> Option<&'static str> {
    let Some(at) = parse_local(rid) else { return Some(SPLIT_EXTRA) };
    let Some(start) = master["start"].as_str().and_then(parse_local) else { return Some(SPLIT_EXTRA) };
    let rules = recurrence::rules(master);
    if !rules.first().is_some_and(|rule| recurrence::has_rule_start(start, &Rule::parse(rule), at))
        || master["recurrenceOverrides"][rid]["excluded"] == true {
        return Some(SPLIT_EXTRA);
    }
    None
}

pub(crate) fn has_exclusion_rules(master: &Value) -> bool {
    master["excludedRecurrenceRules"].as_array().is_some_and(|rules| !rules.is_empty())
}

pub(crate) fn split_edit_refusal(master: &Value, rid: &str, data: &Map<String, Value>) -> Option<&'static str> {
    if let Some(reason) = split_date_refusal(master, rid) { return Some(reason); }
    if !has_exclusion_rules(master) { return None; }
    let key = rule_key(master);
    if rule_edit(data, key).is_some_and(|rule| !recurrence::same_rules(rule, &master[key])) {
        return Some(SPLIT_EXCLUSION);
    }
    split_alignment_refusal(master, rid, data.get("start").and_then(Value::as_str).unwrap_or(rid),
        data.get("timeZone").unwrap_or(&master["timeZone"]).as_str(),
        data.get("showWithoutTime").unwrap_or(&master["showWithoutTime"]) == &json!(true))
}

/// Check the implicit calendar and clock fields an EXRULE takes from DTSTART.
fn split_alignment_refusal(master: &Value, rid: &str, next: &str, zone: Option<&str>, all_day: bool) -> Option<&'static str> {
    use chrono::Datelike;
    if !has_exclusion_rules(master) { return None; }
    let start = master["start"].as_str().and_then(parse_local)?;
    let next_at = parse_local(next)?;
    if next != rid || master["timeZone"].as_str() != zone || (master["showWithoutTime"] == true) != all_day {
        return Some(SPLIT_EXCLUSION);
    }
    let unsafe_anchor = master["excludedRecurrenceRules"].as_array().into_iter().flatten().any(|raw| {
        let rule = Rule::parse(raw);
        if rule.interval > 1 || start.time() != next_at.time() { return true; }
        if ["byWeekNo", "byYearDay", "byHour", "byMinute", "bySecond"].iter().any(|key| raw.get(*key).is_some()) {
            return true;
        }
        let implicit_day = rule.by_day.is_empty() && rule.by_month_day.is_empty();
        match rule.freq.as_str() {
            "daily" | "hourly" | "minutely" => false,
            "weekly" => rule.by_day.is_empty() && start.weekday() != next_at.weekday(),
            "monthly" => implicit_day && start.day() != next_at.day(),
            "yearly" => {
                let yearly_ordinal = rule.by_month.is_empty() && rule.by_month_day.is_empty() && rule.by_day.iter().any(|(_, n)| n.is_some());
                (!yearly_ordinal && rule.by_month.is_empty() && start.month() != next_at.month())
                    || (implicit_day && start.day() != next_at.day())
            }
            _ => true,
        }
    });
    unsafe_anchor.then_some(SPLIT_EXCLUSION)
}

fn validate_split_plan(pending: &Value) -> Result<(), &'static str> {
    let master = &pending["before"];
    let next = &pending["next"];
    let rid = pending["rid"].as_str().ok_or(SPLIT_EXTRA)?;
    let start = next["start"].as_str().ok_or(SPLIT_EXTRA)?;
    if let Some(reason) = split_date_refusal(master, rid).or_else(|| {
        split_alignment_refusal(master, rid, start, next["timeZone"].as_str(), next["showWithoutTime"] == true)
    }) { return Err(reason); }
    Ok(())
}

/// The scope of a series edit or delete: 0 this occurrence, 1 this and following, 2 all. "This
/// and following" from the first occurrence is all of them.
pub fn effective_scope(master: &Value, rid: &str, choice: i32) -> i32 {
    let first = master["start"].as_str().and_then(parse_local) == parse_local(rid);
    if choice == 1 && first { 2 } else { choice }
}

/// Save an edit of occurrence `rid` of series `master` in `choice`'s scope (blocking). `data` is
/// what the editor built, `occ_start` the occurrence's start as opened.
#[allow(clippy::too_many_arguments)]
pub fn save_scoped(c: &Client, master: &Value, rid: &str, data: &Map<String, Value>, send: bool, choice: i32, occ_start: Option<NaiveDateTime>, me: &[String]) -> Result<usize, String> {
    let mid = master["id"].as_str().unwrap_or("").to_string();
    // the occurrence's new start on the series' own clock
    let series_zone = master["timeZone"].as_str().map(String::from);
    let form_start = data.get("start").and_then(|v| v.as_str()).and_then(parse_local).unwrap_or_default();
    let form_zone = data.get("timeZone").and_then(|v| v.as_str()).map(String::from);
    let new_start = if form_zone != series_zone && master["showWithoutTime"] != true && data.get("showWithoutTime") != Some(&json!(true)) {
        recurrence::local_to_zone(recurrence::zone_to_local(form_start, form_zone.as_deref()), series_zone.as_deref())
    } else { form_start };
    match effective_scope(master, rid, choice) {
        0 => {
            let ov = occurrence_override(master, rid, data, new_start);
            update(c, &mid, override_patch(master, rid, ov), send).map(|_| 0)
        }
        1 => {
            if let Some(reason) = split_edit_refusal(master, rid, data) { return Err(reason.into()); }
            save_split(c, &split_journal(c, &mid), &split_plan(c, master, rid, data, send, me))
        }
        _ => {
            let mut d = data.clone();
            d.insert("start".into(), json!(fmt_local(new_start)));
            update(c, &mid, series_update(master, occ_start.unwrap_or(new_start), &d), send).map(|_| 0)
        }
    }
}

/// Delete occurrence `rid` of series `master` in `choice`'s scope (blocking).
pub fn delete_scoped(c: &Client, master: &Value, rid: &str, send: bool, choice: i32) -> Result<(), String> {
    let mid = master["id"].as_str().unwrap_or("").to_string();
    match effective_scope(master, rid, choice) {
        0 => update(c, &mid, override_patch(master, rid, json!({"excluded": true})), send),
        1 => {
            if let Some(reason) = split_date_refusal(master, rid) { return Err(reason.into()); }
            update(c, &mid, truncate_patch(master, rid), send)
        },
        _ => destroy(c, &mid, send),
    }
}

/// Whether deleting an event tells its guests: the user organizes it and it has guests.
pub fn delete_sends(e: &Value, me: &[String]) -> bool {
    user_organizes(e, me) && e["participants"].as_object().is_some_and(|p| p.len() > 1)
}

// ---------------- quick create ----------------

/// The quick-create popover's line: "Friday, November 20 · 10:00 – 11:00" or "... · All day".
pub fn quick_label(date: NaiveDate, start: NaiveDateTime, end: NaiveDateTime, all_day: bool) -> String {
    let fmt = crate::cal_fmt::DateFmt::current();
    let time = if all_day { "All day".into() } else { fmt.time_range(start, end) };
    format!("{} · {time}", fmt.long_day(date))
}

/// The event the quick-create popover saves.
pub fn quick_event(title: &str, start: NaiveDateTime, end: NaiveDateTime, all_day: bool) -> Value {
    let mut ev = json!({"@type": "Event", "uid": calendar::new_uid(), "title": title.trim(), "start": fmt_local(start),
        "duration": if all_day { "P1D".to_string() } else { duration_string((end - start).num_seconds()) }, "showWithoutTime": all_day,
        "status": "confirmed", "freeBusyStatus": if all_day { "free" } else { "busy" }, "privacy": "public", "useDefaultAlerts": true});
    if !all_day { ev["timeZone"] = json!(crate::platform::local_tz()); }
    ev
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(n: &str, e: &str) -> Person { Person { name: n.into(), email: e.into() } }
    fn dt(s: &str) -> NaiveDateTime { parse_local(s).unwrap() }


    #[test]
    fn ordinary_edit_omits_membership_and_a_move_writes_only_the_two_keys() {
        let mut form = form();
        let event = json!({"id":"X~event","calendarIds":{"X~a":true,"X~keep":true}});
        form.calendar = "X~a".into();
        let (data, _) = build_data(&form, Some(&event), None);
        assert!(!data.keys().any(|k| k.starts_with("calendarIds")));
        form.calendar = "X~new".into();
        let (data, _) = build_data(&form, Some(&event), None);
        let c = Client::fake("https://example.test", "primary", &[calendar::CAL], |calls| {
            let args = &calls[0][1];
            assert_eq!(args["accountId"], "X");
            let patch = args["update"]["event"].as_object().unwrap();
            let ids: Map<_, _> = patch.iter().filter(|(key, _)| key.starts_with("calendarIds"))
                .map(|(key, value)| (key.clone(), value.clone())).collect();
            assert_eq!(Value::Object(ids), json!({"calendarIds/a":null,"calendarIds/new":true}));
            Ok(vec![json!(["CalendarEvent/set",{"updated":{"event":null}},"s"])])
        });
        update(&c, "X~event", data, false).unwrap();
    }

    #[test]
    fn unchanged_split_retains_exclusion_rules_and_explicit_future_dates() {
        let master = json!({"id":"series","uid":"original","start":"2040-02-07T09:00:00","timeZone":"Etc/UTC",
            "recurrenceRule":{"frequency":"weekly"},
            "excludedRecurrenceRules":[{"frequency":"monthly","byDay":[{"day":"mo","nthOfPeriod":1}]}],
            "recurrenceOverrides":{"2040-02-20T09:00:00":{},"2040-02-23T09:00:00":{"duration":"PT2H"}}});
        let rid = "2040-02-14T09:00:00";
        let data = json!({"title":"edited","start":rid,"timeZone":"Etc/UTC"});
        let (next, dropped) = following_series(&master, rid, data.as_object().unwrap(), &[]);
        assert_eq!(dropped, 0);
        assert_eq!(next["excludedRecurrenceRules"], master["excludedRecurrenceRules"]);
        assert_eq!(next["recurrenceOverrides"], master["recurrenceOverrides"]);
        let patch = truncate_patch(&master, rid);
        assert_eq!(patch["recurrenceOverrides/2040-02-20T09:00:00"], Value::Null);
    }

    #[test]
    fn split_recovers_both_lost_replies_without_recreating_or_restoring() {
        use std::sync::{Arc, Mutex};
        struct Server {
            original: Value,
            successor: Option<Value>,
            state: usize,
            offline: bool,
        }
        let master = json!({"id":"original","uid":"first","title":"Series","start":"2040-02-07T09:00:00",
            "calendarIds":{"calendar":true},"recurrenceRule":{"frequency":"weekly"}});
        let path = std::env::temp_dir().join(format!("mdmail-split-{}.json", calendar::new_uid()));
        let server = Arc::new(Mutex::new(Server { original: master.clone(), successor: None, state: 0, offline: false }));
        let shared = server.clone();
        let disk = path.clone();
        let client = Client::fake("https://example.test", "alice", &[calendar::CAL], move |calls| {
            let mut server = shared.lock().unwrap();
            if server.offline { return Err("offline".into()); }
            let call = &calls[0];
            let args = &call[1];
            let method = call[0].as_str().unwrap();
            let body = match method {
                "CalendarEvent/get" if args["ids"][0] == "original" =>
                    json!({"state":server.state.to_string(), "list":[server.original]}),
                "CalendarEvent/get" =>
                    json!({"state":server.state.to_string(), "list":[server.successor.as_ref().unwrap()]}),
                "CalendarEvent/query" => {
                    let pending = read_split(&disk).unwrap().unwrap();
                    assert_eq!(args["filter"]["uid"], pending["next"]["uid"]);
                    json!({"ids":if server.successor.is_some() { vec!["successor"] } else { vec![] }})
                }
                "CalendarEvent/set" if !args["create"].is_null() => {
                    let pending = read_split(&disk).unwrap().unwrap();
                    assert_eq!(server.state, 0, "create comes first and runs once");
                    assert_eq!(args["ifInState"], "0");
                    assert_eq!(args["create"]["e"], pending["next"]);
                    let mut event = args["create"]["e"].clone();
                    event["id"] = json!("successor");
                    server.successor = Some(event);
                    server.state += 1;
                    server.offline = true;
                    return Err("lost create reply".into());
                }
                "CalendarEvent/set" => {
                    assert_eq!(args["ifInState"], "1");
                    assert!(server.successor.is_some());
                    let patch = args["update"]["original"].as_object().unwrap();
                    calendar::apply_event_patch(&mut server.original, patch);
                    server.state += 1;
                    return Err("lost truncation reply".into());
                }
                _ => panic!("unexpected {method}"),
            };
            Ok(vec![json!([method, body, call[2]])])
        });
        let rid = "2040-02-14T09:00:00";
        let data = json!({"start":rid,"title":"Following"});
        let pending = split_plan(&client, &master, rid, data.as_object().unwrap(), false, &[]);
        assert!(save_split(&client, &path, &pending).is_err());
        assert_eq!(server.lock().unwrap().original, master);
        assert_eq!(read_split(&path).unwrap().unwrap()["next"]["uid"], pending["next"]["uid"]);
        server.lock().unwrap().offline = false;
        assert!(reconcile_split_at(&client, &path).is_err());
        assert!(path.exists());
        reconcile_split_at(&client, &path).unwrap();
        assert!(!path.exists());
        let server = server.lock().unwrap();
        assert_eq!(server.state, 2);
        assert_eq!(server.original["recurrenceRule"]["until"], "2040-02-14T08:59:59");
        assert_eq!(server.successor.as_ref().unwrap()["title"], "Following");
    }


    #[test]
    fn recovery_compares_the_successor_schedule_and_never_recreates_after_truncation() {
        let master = json!({"id":"original","uid":"first","start":"2040-02-07T09:00:00",
            "recurrenceRule":{"frequency":"weekly"},"calendarIds":{"calendar":true},
            "excludedRecurrenceRules":[{"frequency":"monthly","byDay":[{"day":"mo","nthOfPeriod":1}]}],
            "recurrenceOverrides":{"2040-02-19T09:00:00":{}}});
        let rid = "2040-02-14T09:00:00";
        let data = json!({"start":rid});
        let planner = Client::fake("https://example.test", "alice", &[calendar::CAL], |_| panic!("only planning"));
        let pending = split_plan(&planner, &master, rid, data.as_object().unwrap(), false, &[]);
        for mismatch in ["recurrenceRule", "excludedRecurrenceRules", "recurrenceOverrides", "deleted"] {
            let mut original = master.clone();
            let mut successor = pending["next"].clone();
            successor["id"] = json!("next");
            let deleted = mismatch == "deleted";
            if deleted {
                calendar::apply_event_patch(&mut original, pending["truncate"].as_object().unwrap());
            } else {
                successor.as_object_mut().unwrap().remove(mismatch);
            }
            let client = Client::fake("https://example.test", "alice", &[calendar::CAL], move |calls| {
                let call = &calls[0];
                let payload = match call[0].as_str().unwrap() {
                    "CalendarEvent/query" => json!({"ids":if deleted {vec![]} else {vec!["next"]}}),
                    "CalendarEvent/get" if call[1]["ids"][0] == "original" => json!({"state":"s1","list":[original]}),
                    "CalendarEvent/get" => json!({"state":"s1","list":[successor]}),
                    method => panic!("unexpected write: {method}"),
                };
                Ok(vec![json!([call[0], payload, call[2]])])
            });
            let path = std::env::temp_dir().join(format!("mdmail-split-{}.json", calendar::new_uid()));
            write_split(&path, &pending).unwrap();
            let result = reconcile_split_at(&client, &path);
            if deleted {
                result.unwrap();
                assert!(!path.exists());
            } else {
                assert!(matches!(result, Err(SplitError::Review(id)) if id == "original"), "{mismatch}");
                assert_eq!(read_split(&path).unwrap(), Some(pending.clone()));
                std::fs::remove_file(&path).unwrap();
            }
        }
    }

    #[test]
    fn bonus_occurrences_and_reanchored_exclusions_refuse_splits_before_writing() {
        let mut master = json!({"id":"series","uid":"original","start":"2040-02-06T09:00:00",
            "recurrenceRule":{"frequency":"weekly"},"recurrenceOverrides":{"2040-02-08T09:00:00":{}}});
        let c = Client::fake("https://example.test", "alice", &[calendar::CAL], |_| panic!("a refused split cannot send a request"));
        let refused = |master: &Value, rid| {
            let data = json!({"start":rid});
            save_scoped(&c, master, rid, data.as_object().unwrap(), false, 1, None, &[]).unwrap_err()
        };
        assert_eq!(refused(&master, "2040-02-08T09:00:00"), SPLIT_EXTRA);
        master["excludedRecurrenceRules"] = json!([{"frequency":"daily","interval":2}]);
        assert_eq!(refused(&master, "2040-02-13T09:00:00"), SPLIT_EXCLUSION);
        master["excludedRecurrenceRules"] = json!([{"frequency":"monthly"}]);
        assert_eq!(refused(&master, "2040-02-13T09:00:00"), SPLIT_EXCLUSION);
        master["excludedRecurrenceRules"] = json!([{"frequency":"monthly","byMonthDay":[20]}]);
        assert!(split_edit_refusal(&master, "2040-02-13T09:00:00", &Map::new()).is_none());
    }

    #[test]
    #[ignore = "uses the local Stalwart fixture"]
    fn live_calendar_datasafe_restores_alice_and_bob() {
        let connect = |user, password| {
            let mut c = Client::connect("http://127.0.0.1:18090", user, password, "").unwrap();
            let url = reqwest::Url::parse(c.session["apiUrl"].as_str().unwrap()).unwrap();
            assert_eq!((url.scheme(), url.port()), ("http", Some(18090)));
            assert!(matches!(url.host_str(), Some("localhost" | "127.0.0.1")));
            c.base = url.origin().ascii_serialization();
            c
        };
        let alice = connect("alice@barbican.test", "alice-pw-1234");
        let bob = connect("bob@barbican.test", "bob-pw-1234");
        let account = alice.account_for(calendar::CAL);
        let snapshot = |c: &Client| {
            let all = calendar::fetch_all(c).unwrap();
            let ids = |items: Vec<Value>| items.iter().filter_map(|item| item["id"].as_str().map(String::from))
                .collect::<std::collections::BTreeSet<_>>();
            (ids(all.cals), ids(all.events))
        };
        let before = (snapshot(&alice), snapshot(&bob));
        let tag = calendar::new_uid();
        let path = std::env::temp_dir().join(format!("mdmail-live-split-{tag}.json"));
        let catalog = alice.call(json!([["Calendar/set", {"accountId":account, "create":{
            "a":{"name":format!("Data safety A {tag}")}, "b":{"name":format!("Data safety B {tag}")}
        }}, "c"]])).unwrap();
        let made = &catalog[0][1]["created"];
        let calendars: Vec<_> = ["a", "b"].iter().filter_map(|id| made[*id]["id"].as_str()).collect();
        let check = (|| -> Result<(Value, Value, Value), String> {
            let [a, b] = calendars.as_slice() else { return Err("The server did not create both fixture calendars.".into()); };
            let rid = "2040-02-14T09:00:00";
            let event = json!({"@type":"Event","uid":tag,"title":"Original","start":"2040-02-07T09:00:00",
                "timeZone":"Etc/UTC","duration":"PT1H","calendarIds":{(*a):true},"recurrenceRule":{"frequency":"weekly"},
                "recurrenceOverrides":{"2040-02-16T09:00:00":{},"2040-02-21T09:00:00":{"excluded":true}},
                "excludedRecurrenceRules":[{"frequency":"monthly","byDay":[{"day":"mo","nthOfPeriod":1}]}]});
            let original = create(&alice, &account, event.clone(), false)?;
            let read = |id| read_split_original(&alice, &account, id)?.0.ok_or("Fixture event is missing.".to_string());
            let opened = read(&original)?;
            let linked = crate::cal_extra::import_events(&alice, b, vec![event.clone()], true)?;
            if linked.linked != 1 { return Err(crate::cal_extra::import_summary(&linked)); }

            // The editor opened against one calendar. A second link made before Save survives.
            let data = {
                let mut form = form();
                form.calendar = a.to_string();
                form.title = "Edited after linking".into();
                form.start = dt("2040-02-07T09:00:00");
                form.end = dt("2040-02-07T10:00:00");
                form.tz = Some("Etc/UTC".into());
                form.repeat = 2;
                build_data(&form, Some(&opened), None).0
            };
            update(&alice, &original, data, false)?;
            let master = read(&original)?;
            if master["calendarIds"] != json!({(*a):true,(*b):true}) || master["title"] != "Edited after linking" {
                return Err("The ordinary event edit lost a calendar link.".into());
            }

            let data = json!({"start":rid,"title":"Following","timeZone":"Etc/UTC"});
            let pending = split_plan(&alice, &master, rid, data.as_object().unwrap(), false, &[]);
            write_split(&path, &pending)?;
            // Model the server committing the create just before the old process loses its
            // response. The recovered process reads only the journal and server state.
            let next = create(&alice, &account, pending["next"].clone(), false)?;
            if read(&original)?["recurrenceRule"].get("until").is_some() {
                return Err("The original was truncated before successor confirmation.".into());
            }
            reconcile_split_at(&alice, &path).map_err(SplitError::message)?;
            reconcile_split_at(&alice, &path).map_err(SplitError::message)?;
            let successors = crate::cal_extra::lookup_uids(&alice, &account, &[pending["next"]["uid"].as_str().unwrap()])?;
            if successors.len() != 1 || successors[0].1 != next { return Err("The split produced a duplicate successor.".into()); }
            Ok((read(&original)?, read(&next)?, event["excludedRecurrenceRules"].clone()))
        })();
        let cleanup = alice.call(json!([["Calendar/set", {"accountId":account, "destroy":calendars,"onDestroyRemoveEvents":true}, "d"]]));
        if path.exists() { std::fs::remove_file(&path).unwrap(); }
        assert_eq!((snapshot(&alice), snapshot(&bob)), before, "both accounts restored to their original calendar and event IDs");
        assert_eq!(cleanup.unwrap()[0][1]["destroyed"].as_array().map(Vec::len), Some(2));
        let (original, next, exclusions) = check.unwrap();
        assert_eq!(original["recurrenceRule"]["until"], "2040-02-14T08:59:59");
        assert_eq!(next["calendarIds"].as_object().unwrap().len(), 2);
        assert!(next["recurrenceOverrides"]["2040-02-16T09:00:00"].is_object());
        assert_eq!(next["recurrenceOverrides"]["2040-02-21T09:00:00"]["excluded"], true);
        assert_eq!(next["excludedRecurrenceRules"], exclusions);
        eprintln!("Alice split recovery, concurrent calendar linkage, RDATE, EXDATE and exclusion rule verified. Alice and Bob fixture IDs restored.");
    }

    fn form() -> Form {
        Form { title: " Review ".into(), description: "".into(), location: "".into(), start: dt("2026-11-20T10:00:00"), end: dt("2026-11-20T11:30:00"),
            all_day: false, tz: Some("Europe/Berlin".into()), calendar: "a".into(), repeat: 0, custom: None, use_default_alerts: true, default_alerts: None,
            rows: vec![], kept: Map::new(), reserved_alert_ids: vec![], attendees: vec![], send: true, organizer: true, freebusy: 0, privacy: Some(0),
            me: vec!["me@x.org".into()] }
    }

    #[test]
    fn new_event_data() {
        let (d, send) = build_data(&form(), None, None);
        assert_eq!(d["title"], "Review");
        assert_eq!(d["start"], "2026-11-20T10:00:00");
        assert_eq!(d["duration"], "PT1H30M");
        assert_eq!(d["timeZone"], "Europe/Berlin");
        assert_eq!(d["status"], "confirmed");
        assert_eq!(d["useDefaultAlerts"], true);
        assert!(d.get("alerts").is_none() && d.get("participants").is_none() && d.get("description").is_none());
        assert!(d["uid"].as_str().unwrap().len() >= 32);
        assert!(!send);
        // an end before the start becomes an hour
        let mut f = form();
        f.end = dt("2026-11-20T09:00:00");
        assert_eq!(build_data(&f, None, None).0["duration"], "PT1H");
        // all day over three days
        let mut f = form();
        f.all_day = true;
        f.end = dt("2026-11-22T00:00:00");
        let (d, _) = build_data(&f, None, None);
        assert_eq!(d["duration"], "P3D");
        assert_eq!(d["start"], "2026-11-20T00:00:00");
        assert!(d["timeZone"].is_null());
    }

    #[test]
    fn dst_aware_duration() {
        // Europe/Berlin leaves DST on 2026-10-25 at 03:00: 01:00 -> 04:00 wall is 4 real hours
        let mut f = form();
        f.start = dt("2026-10-25T01:00:00");
        f.end = dt("2026-10-25T04:00:00");
        assert_eq!(build_data(&f, None, None).0["duration"], "PT4H");
    }

    #[test]
    fn guests_rules_alerts_location() {
        let mut f = form();
        f.attendees = vec![p("Ann", "ann@x.org"), p("", "ANN@x.org"), p("", "bob@y.org")];
        f.repeat = 5;
        f.custom = Some(Rule::parse(&json!({"frequency": "weekly", "interval": 2, "byDay": [{"day": "fr"}]})));
        f.use_default_alerts = false;
        f.rows = vec![EdRow { row: reminders::Row { value: 15, unit: 1, action: 0 }, source: None }];
        f.location = "https://meet.example/abc".into();
        f.description = "Agenda".into();
        let (d, send) = build_data(&f, None, None);
        assert!(send);
        let ps = d["participants"].as_object().unwrap();
        assert_eq!(ps.len(), 3);
        let org = ps.values().find(|p| p["roles"]["owner"] == true).unwrap();
        assert_eq!(org["email"], "me@x.org");
        assert_eq!(org["participationStatus"], "accepted");
        assert!(org.get("name").is_none());
        assert_eq!(d["organizerCalendarAddress"], "mailto:me@x.org");
        assert_eq!(d["recurrenceRules"][0]["interval"], 2);
        assert_eq!(d["useDefaultAlerts"], false);
        assert_eq!(d["alerts"].as_object().unwrap().values().next().unwrap()["trigger"]["offset"], "-PT15M");
        assert_eq!(d["virtualLocations"]["vl1"]["uri"], "https://meet.example/abc");
        assert_eq!(d["description"], "Agenda");
    }

    #[test]
    fn edits_keep_ids_answers_and_unchanged_fields() {
        let ev = json!({"id": "e", "title": "Review", "start": "2026-11-20T10:00:00", "duration": "PT1H30M", "timeZone": "Europe/Berlin",
            "freeBusyStatus": "busy", "privacy": "public", "organizerCalendarAddress": "mailto:me@x.org", "useDefaultAlerts": true,
            "locations": {"loc": {"@type": "Location", "name": "Room 1", "coordinates": "geo:1,2"}},
            "participants": {"o": {"email": "me@x.org", "roles": {"owner": true}, "participationStatus": "accepted"},
                "p1": {"email": "ann@x.org", "roles": {"attendee": true}, "participationStatus": "accepted"}}});
        let mut f = form();
        f.attendees = vec![p("", "ann@x.org")];
        f.location = "Room 2".into();
        let (d, _) = build_data(&f, Some(&ev), None);
        // not moved: Ann keeps her id and answer, the place its id and coordinates
        assert_eq!(d["participants"]["p1"]["participationStatus"], "accepted");
        assert!(d["participants"].get("o").is_some());
        assert_eq!(d["locations"]["loc"]["name"], "Room 2");
        assert_eq!(d["locations"]["loc"]["coordinates"], "geo:1,2");
        assert!(d.get("freeBusyStatus").is_none() && d.get("status").is_none() && d.get("uid").is_none());
        assert!(d.get("organizerCalendarAddress").is_none());
        // moved by the organizer: asked again
        let mut f2 = f.clone();
        f2.start = dt("2026-11-21T10:00:00");
        f2.end = dt("2026-11-21T11:30:00");
        let (d, _) = build_data(&f2, Some(&ev), None);
        assert_eq!(d["participants"]["p1"]["participationStatus"], "needs-action");
        // guests all removed: participants and organizer cleared
        let mut f3 = form();
        f3.location = "Room 1".into();
        let (d, _) = build_data(&f3, Some(&ev), None);
        assert!(d["participants"].is_null() && d["organizerCalendarAddress"].is_null());
        assert!(d.get("locations").is_none());
        // a repeat removed takes the overrides along
        let mut series = ev.clone();
        series["recurrenceRules"] = json!([{"frequency": "daily"}]);
        series["recurrenceOverrides"] = json!({"2026-11-21T10:00:00": {"excluded": true}});
        let (d, _) = build_data(&f3, Some(&series), None);
        assert!(d["recurrenceRules"].is_null() && d["recurrenceOverrides"].is_null());
    }

    #[test]
    fn organizer_detection() {
        let me = vec!["me@x.org".to_string()];
        assert!(user_organizes(&json!({}), &me));
        assert!(user_organizes(&json!({"participants": {"a": {"email": "ME@x.org", "roles": {"owner": true}}}}), &me));
        assert!(!user_organizes(&json!({"organizerCalendarAddress": "mailto:boss@y.org"}), &me));
        assert!(user_organizes(&json!({"organizerCalendarAddress": "mailto:boss@y.org", "isOrigin": true}), &me));
        let e = json!({"participants": {"a": {"calendarAddress": "mailto:boss@y.org", "roles": {"owner": true}, "name": "Boss"}, "b": {"email": "ann@x.org"}, "c": {"email": "ANN@x.org"}}});
        assert_eq!(event_organizer(&e), Some(p("Boss", "boss@y.org")));
        assert_eq!(attendees_of(&e), vec![p("", "ann@x.org")]);
        let again = asked_again(&json!({"o": {"email": "boss@y.org", "roles": {"owner": true}, "participationStatus": "accepted"},
            "m": {"email": "me@x.org", "participationStatus": "accepted"}, "a": {"email": "ann@x.org", "participationStatus": "declined"}}), &me);
        assert_eq!(again["o"]["participationStatus"], "accepted");
        assert_eq!(again["m"]["participationStatus"], "accepted");
        assert_eq!(again["a"]["participationStatus"], "needs-action");
    }

    #[test]
    fn scope_patches() {
        let master = json!({"id": "s", "title": "Stand-up", "start": "2026-11-02T09:00:00", "duration": "PT15M", "timeZone": "UTC",
            "recurrenceRules": [{"frequency": "daily", "count": 10}], "uid": "u1",
            "participants": {"o": {"email": "me@x.org", "roles": {"owner": true}, "participationStatus": "accepted"}, "a": {"email": "ann@x.org", "participationStatus": "accepted"}}});
        let mut data = Map::new();
        data.insert("title".into(), json!("Stand-up (moved)"));
        data.insert("duration".into(), json!("PT15M"));
        // this occurrence: an override under its recurrence id, the whole map when there is none
        let ov = occurrence_override(&master, "2026-11-04T09:00:00", &data, dt("2026-11-04T10:00:00"));
        assert_eq!(ov["title"], "Stand-up (moved)");
        assert_eq!(ov["start"], "2026-11-04T10:00:00");
        assert!(ov.get("duration").is_none());
        let p = override_patch(&master, "2026-11-04T09:00:00", ov.clone());
        assert!(p["recurrenceOverrides"]["2026-11-04T09:00:00"].is_object());
        let mut with = master.clone();
        with["recurrenceOverrides"] = json!({"2026-11-03T09:00:00": {"excluded": true}});
        assert!(override_patch(&with, "2026-11-04T09:00:00", ov).contains_key("recurrenceOverrides/2026-11-04T09:00:00"));
        // following: the series ends a second before, overrides from there on go
        let mut with2 = master.clone();
        with2["recurrenceOverrides"] = json!({"2026-11-03T09:00:00": {"title": "x"}, "2026-11-06T09:00:00": {"excluded": true}});
        let t = truncate_patch(&with2, "2026-11-05T09:00:00");
        assert_eq!(t["recurrenceRules"][0]["until"], "2026-11-05T08:59:59");
        assert!(t["recurrenceRules"][0].get("count").is_none());
        assert!(t.contains_key("recurrenceOverrides/2026-11-06T09:00:00") && !t.contains_key("recurrenceOverrides/2026-11-03T09:00:00"));
        let (n, _) = following_series(&master, "2026-11-05T09:00:00", &data, &["me@x.org".into()]);
        assert_eq!(n["recurrenceRules"][0]["count"], 7);
        assert_eq!(n["title"], "Stand-up (moved)");
        assert_ne!(n["uid"], "u1");
        assert_eq!(n["participants"]["a"]["participationStatus"], "needs-action");
        assert_eq!(n["start"], "2026-11-05T09:00:00");
        // all: the series moves as far as the occurrence did; an untouched repeat stays out
        let mut d2 = data.clone();
        d2.insert("start".into(), json!("2026-11-04T09:30:00"));
        d2.insert("recurrenceRules".into(), json!([{"frequency": "daily", "count": 10, "interval": 1}]));
        let s = series_update(&master, dt("2026-11-04T09:00:00"), &d2);
        assert_eq!(s["start"], "2026-11-02T09:30:00");
        assert!(s.get("recurrenceRules").is_none());
    }

    #[test]
    fn jscalendar_2_editor_and_split_preserve_the_singular_rule() {
        let simple = json!({"recurrenceRule":{"frequency":"weekly"}});
        assert_eq!(repeat_choice(&simple).0, 2);
        let master = json!({"id":"e", "title":"Weekly", "start":"2026-12-01T09:00:00", "duration":"PT1H",
            "recurrenceRule":{"frequency":"weekly", "count":4}});
        let (repeat, rule) = repeat_choice(&master);
        assert_eq!(repeat, 5);
        assert_eq!(rule.as_ref().unwrap().count, Some(4));
        let split = "2026-12-08T09:00:00";
        let truncated = truncate_patch(&master, split);
        assert_eq!(truncated["recurrenceRule"]["until"], "2026-12-08T08:59:59");
        assert!(truncated.get("recurrenceRules").is_none());
        let mut edit = form();
        edit.repeat = repeat;
        edit.custom = rule;
        let (data, _) = build_data(&edit, Some(&master), None);
        assert_eq!(data["recurrenceRule"]["frequency"], "weekly");
        assert!(data.get("recurrenceRules").is_none());
        let (following, _) = following_series(&master, split, &data, &[]);
        assert_eq!(following["recurrenceRule"]["count"], 3);
        assert!(following.get("recurrenceRules").is_none());
        edit.repeat = 0;
        let (data, _) = build_data(&edit, Some(&master), None);
        assert!(data["recurrenceRule"].is_null());
    }

    #[test]
    fn a_split_keeps_future_cancellations_and_overrides_when_the_rule_is_unchanged() {
        let master = json!({"start":"2026-12-01T09:00:00", "duration":"PT1H", "recurrenceRule":{"frequency":"weekly"},
            "recurrenceOverrides": {
                "2026-12-08T09:00:00":{"excluded":true},
                "2026-12-15T09:00:00":{"title":"Split instance"},
                "2026-12-22T09:00:00":{"excluded":true},
                "2026-12-29T09:00:00":{"title":"Future override"}
            }});
        let split = "2026-12-15T09:00:00";
        let patch = truncate_patch(&master, split);
        assert!(!patch.contains_key("recurrenceOverrides/2026-12-08T09:00:00"));
        for date in [split, "2026-12-22T09:00:00", "2026-12-29T09:00:00"] {
            assert_eq!(patch.get(&format!("recurrenceOverrides/{date}")), Some(&Value::Null));
        }
        let mut edit = json!({"title":"Edited successor", "start":"2026-12-15T10:00:00", "recurrenceRule":{"frequency":"weekly"}});
        let (next, dropped) = following_series(&master, split, edit.as_object().unwrap(), &[]);
        let next = Value::Object(next);
        assert_eq!(dropped, 0);
        assert_eq!(next["recurrenceOverrides"], json!({
            "2026-12-22T10:00:00":{"excluded":true}, "2026-12-29T10:00:00":{"title":"Future override"}
        }));
        let from = parse_local("2026-12-15T00:00:00").unwrap();
        let to = parse_local("2027-01-01T00:00:00").unwrap();
        let occurrences = recurrence::occurrences(&next, from, to);
        assert_eq!(occurrences.iter().map(|o| fmt_local(o.start)).collect::<Vec<_>>(), ["2026-12-15T10:00:00", "2026-12-29T10:00:00"]);
        edit["recurrenceRule"]["frequency"] = json!("daily");
        assert!(!following_series(&master, split, edit.as_object().unwrap(), &[]).0.contains_key("recurrenceOverrides"));
    }

    #[test]
    fn moving_a_split_keeps_matching_exception_dates_and_counts_lost_dates() {
        let mut master = json!({"start":"2026-12-07T09:00:00", "duration":"PT1H",
            "recurrenceRule":{"frequency":"weekly", "byDay":[{"day":"mo"}]},
            "recurrenceOverrides": {
                "2026-12-21T09:00:00":{"excluded":true},
                "2026-12-28T09:00:00":{"title":"Monday override"},
                "2026-12-29T09:00:00":{"title":"Extra date"}
            }});
        let data = json!({"start":"2026-12-15T10:00:00"});
        let split = "2026-12-14T09:00:00";
        let (next, lost) = following_series(&master, split, data.as_object().unwrap(), &[]);
        assert_eq!(lost, 1);
        let next = Value::Object(next);
        assert_eq!(next["recurrenceOverrides"], json!({
            "2026-12-21T10:00:00":{"excluded":true}, "2026-12-28T10:00:00":{"title":"Monday override"}
        }));
        let from = parse_local("2026-12-21T00:00:00").unwrap();
        let to = parse_local("2026-12-30T00:00:00").unwrap();
        assert_eq!(recurrence::occurrences(&next, from, to).iter().map(|o| fmt_local(o.start)).collect::<Vec<_>>(), ["2026-12-28T10:00:00"]);
        master["recurrenceRule"] = json!({"frequency":"weekly"});
        let (implicit, lost) = following_series(&master, split, data.as_object().unwrap(), &[]);
        assert_eq!(lost, 2);
        assert_eq!(implicit["recurrenceOverrides"], json!({"2026-12-29T10:00:00":{"title":"Extra date"}}));
    }

    #[test]
    fn people_parsing() {
        assert_eq!(parse_person("Ann Lee <ann@x.org>"), Some(p("Ann Lee", "ann@x.org")));
        assert_eq!(parse_person(" bob@y.org "), Some(p("", "bob@y.org")));
        assert_eq!(parse_person("not an address"), None);
        assert_eq!(parse_person("a@b"), None);
        assert_eq!(initials("Ann Lee", "x"), "AL");
        assert_eq!(initials("", "bob.smith@y.org"), "BS");
    }
}
