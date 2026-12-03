use crate::{calendar, contacts, jmap::Client};
use chrono::{DateTime, Duration, NaiveDate, SecondsFormat, Utc};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};

pub const PAGE_SIZE: usize = 5;
const MAIL_BATCH: usize = 25;
const MAIL_BATCHES: usize = 3;
const EVENT_SCAN_LIMIT: usize = 500;
const EVENT_DAYS: i64 = 365;
const HEADERS: [&str; 4] = ["from", "to", "cc", "bcc"];

pub fn addresses(addrs: &[String]) -> BTreeSet<String> {
    addrs.iter().map(|a| a.trim().to_lowercase()).filter(|a| !a.is_empty()).collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MailRow {
    pub account: String,
    pub id: String,
    pub title: String,
    pub date: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub position: usize,
    query_state: String,
}

impl Cursor {
    pub fn demo(position: usize) -> Self { Self { position, query_state: String::new() } }
}

#[derive(Clone, Debug, Default)]
pub struct MailPage {
    pub rows: Vec<MailRow>,
    pub next: Option<Cursor>,
}

#[derive(Debug)]
pub enum MailError {
    Changed,
    Request,
}

fn mail_filter(addrs: &BTreeSet<String>) -> Value {
    let conditions: Vec<_> = addrs.iter().flat_map(|a| HEADERS.map(|header| json!({header: a}))).collect();
    json!({"operator": "AND", "conditions": [
        {"notKeyword": "$draft"}, {"operator": "OR", "conditions": conditions}
    ]})
}

pub fn mail_page(client: &Client, addrs: &BTreeSet<String>, mut cursor: Cursor) -> Result<MailPage, MailError> {
    let mut out = MailPage::default();
    if addrs.is_empty() { return Ok(out); }
    let account = &client.account;
    let filter = mail_filter(addrs);
    let props = json!(["id", "subject", "receivedAt", "from", "to", "cc", "bcc"]);
    for _ in 0..MAIL_BATCHES {
        let r = client.call(json!([["Email/query", {
            "accountId": account, "filter": filter,
            "sort": [{"property": "receivedAt", "isAscending": false}],
            "position": cursor.position, "limit": MAIL_BATCH
        }, "q"]])).map_err(|_| MailError::Request)?;
        let q = response(&r, "Email/query", account).map_err(|_| MailError::Request)?;
        let state = q["queryState"].as_str().ok_or(MailError::Request)?;
        if !cursor.query_state.is_empty() && cursor.query_state != state { return Err(MailError::Changed); }
        cursor.query_state = state.into();
        let ids = q["ids"].as_array().ok_or(MailError::Request)?;
        if ids.is_empty() { return Ok(out); }
        let limit = q["limit"].as_u64().map_or(MAIL_BATCH, |n| n as usize).min(MAIL_BATCH);
        let full = ids.len() >= limit;
        let list = client.get_all("Email/get", account, ids, Some(&props)).map_err(|_| MailError::Request)?;
        let by_id: HashMap<_, _> = list.iter().filter_map(|m| Some((m["id"].as_str()?, m))).collect();
        // Email/query searches address headers as text, so verify the actual addresses.
        for (i, id) in ids.iter().enumerate() {
            cursor.position += 1;
            let Some((id, m)) = id.as_str().and_then(|id| Some((id, by_id.get(id)?))) else { continue };
            if !HEADERS.iter().any(|h| m[*h].as_array().into_iter().flatten().any(|a| {
                a["email"].as_str().is_some_and(|s| addrs.contains(&s.trim().to_lowercase()))
            })) { continue; }
            out.rows.push(MailRow {
                account: account.clone(),
                id: id.into(),
                title: title(&m["subject"], "(no subject)"),
                date: crate::mail::recent_when(&m["receivedAt"]),
            });
            if out.rows.len() == PAGE_SIZE {
                out.next = (i + 1 < ids.len() || full).then_some(cursor);
                return Ok(out);
            }
        }
        if !full { return Ok(out); }
    }
    // Even a page of entirely inexact server matches leaves a way to reach older mail.
    out.next = Some(cursor);
    Ok(out)
}

fn response<'a>(replies: &'a [Value], method: &str, account: &str) -> Result<&'a Value, String> {
    replies.first().filter(|r| r[0] == method && r[1]["accountId"] == account).map(|r| &r[1])
        .ok_or_else(|| "Unexpected activity response".into())
}

fn title(v: &Value, fallback: &str) -> String {
    v.as_str().filter(|s| !s.trim().is_empty()).unwrap_or(fallback).split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventRow {
    pub id: String,
    pub day: NaiveDate,
    pub title: String,
    pub date: String,
}

#[derive(Clone, Debug, Default)]
pub struct Upcoming {
    pub rows: Vec<EventRow>,
    pub limited: bool,
}

pub fn upcoming(client: &Client, addrs: &BTreeSet<String>, now: DateTime<Utc>) -> Result<Upcoming, String> {
    if addrs.is_empty() || !client.has(calendar::CAL) { return Ok(Upcoming::default()); }
    let account = client.account_for(calendar::CAL);
    let until = now + Duration::days(EVENT_DAYS);
    let iso = |date: DateTime<Utc>| date.to_rfc3339_opts(SecondsFormat::Secs, true);
    let range = json!({"after": iso(now), "before": iso(until)});
    let participants: Vec<_> = addrs.iter().map(|address| json!({"participant": address})).collect();
    let mut filter = json!({"operator": "AND", "conditions": [range, {"operator": "OR", "conditions": participants}]});
    let mut searched_participants = true;
    let mut ids = Vec::new();
    // The range and scan budget bound work even when a calendar has many unrelated events.
    let limited = loop {
        let limit = (EVENT_SCAN_LIMIT + 1 - ids.len()).min(100);
        let r = client.request(json!([["CalendarEvent/query", {
            "accountId": account, "filter": filter, "timeZone": crate::platform::local_tz(),
            "sort": [{"property": "start", "isAscending": true}],
            "position": ids.len(), "limit": limit
        }, "q"]]))?;
        if let Some(error) = r.first().filter(|r| r[0] == "error").map(|r| &r[1]) {
            if searched_participants && ids.is_empty() && matches!(error["type"].as_str(), Some("unsupportedFilter" | "invalidArguments")) {
                searched_participants = false;
                filter = range.clone();
                continue;
            }
            return Err(crate::jmap::method_error(error));
        }
        let q = response(&r, "CalendarEvent/query", &account)?;
        let page = q["ids"].as_array().ok_or("Calendar activity has no event IDs")?;
        ids.extend(page.iter().cloned());
        if ids.len() > EVENT_SCAN_LIMIT { ids.truncate(EVENT_SCAN_LIMIT); break true; }
        let limit = q["limit"].as_u64().map_or(limit, |n| n as usize).min(limit);
        if page.is_empty() || page.len() < limit { break false; }
    };
    let events = client.get_all("CalendarEvent/get", &account, &ids, None)?;
    Ok(Upcoming { rows: event_rows(&events, addrs, now), limited })
}

pub fn event_rows(events: &[Value], addrs: &BTreeSet<String>, now: DateTime<Utc>) -> Vec<EventRow> {
    let cp = calendar::cal_prefs();
    let now = crate::recurrence::zone_to_local(now.naive_utc(), Some("UTC"));
    let until = now + Duration::days(EVENT_DAYS);
    let by_id: HashMap<_, _> = events.iter().filter_map(|e| Some((e["id"].as_str()?, e))).collect();
    let candidates: Vec<_> = events.iter().filter(|e| involves(e, addrs)
        || e["recurrenceOverrides"].as_object().is_some_and(|o| o.values().any(|p| {
            p.as_object().is_some_and(|p| p.keys().any(|k| k.starts_with("participants") || k.starts_with("organizerCalendarAddress") || k.starts_with("replyTo")))
        }))).cloned().collect();
    calendar::expand(&candidates, &[], &cp, now.date(), until.date() + Duration::days(1)).into_iter().filter_map(|o| {
        if o.kind != 0 || o.start >= until || if o.all_day { o.start.date() < now.date() } else { o.start < now } { return None; }
        let event = by_id.get(o.base.as_str())?;
        let patch = o.rid.as_ref().and_then(|rid| event["recurrenceOverrides"][rid].as_object());
        let mut instance = None;
        if let Some(patch) = patch {
            let mut e = (*event).clone();
            calendar::apply_event_patch(&mut e, patch);
            instance = Some(e);
        }
        let e = instance.as_ref().unwrap_or(event);
        if e["status"] == "cancelled" || !involves(e, addrs) { return None; }
        let when = if o.all_day { "All day".into() } else { calendar::fmt_time(o.start, cp.h12) };
        Some(EventRow {
            id: o.id, day: o.start.date(), title: title(&json!(o.title), "(no title)"),
            date: format!("{} · {when}", o.start.format("%d %b %Y")),
        })
    }).take(PAGE_SIZE).collect()
}

fn involves(event: &Value, addrs: &BTreeSet<String>) -> bool {
    let matches = |a: &str| {
        let a = a.trim().to_lowercase();
        addrs.contains(a.strip_prefix("mailto:").unwrap_or(&a))
    };
    event["organizerCalendarAddress"].as_str().is_some_and(matches)
        || event["replyTo"]["imip"].as_str().is_some_and(matches)
        || event["participants"].as_object().into_iter().flat_map(|p| p.values()).any(|p| {
            matches(&calendar::participant_email(p))
                || p["sendTo"].as_object().into_iter().flat_map(|p| p.values()).filter_map(Value::as_str).any(matches)
        })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub details: String,
}

/// The caller supplies the active Contacts account's cards. Only a book the source card
/// belongs to can supply a match, even if the current filtered list would hide that match.
pub fn related_people(source: &Value, key: &str, cards: &[Value]) -> Vec<Person> {
    let books = &source["addressBookIds"];
    let in_book = |card: &Value| books.as_object().into_iter().flatten().any(|(id, on)| {
        *on == true && card["addressBookIds"][id] == true
    });
    let key = key.trim();
    let folded = key.to_lowercase();
    let uid = folded.strip_prefix("urn:uuid:").map(|_| &key[9..]);
    let matches: Vec<_> = cards.iter().filter(|c| {
        c["id"].is_string() && c["id"] != source["id"] && c["kind"] != "group" && in_book(c)
    }).collect();
    let by_uid: Vec<_> = matches.iter().copied().filter(|c| c["uid"].as_str().is_some_and(|value| {
        if let Some(uid) = uid {
            let raw = value.get(..9).filter(|p| p.eq_ignore_ascii_case("urn:uuid:")).map_or(value, |_| &value[9..]);
            raw.eq_ignore_ascii_case(uid)
        } else {
            value == key
        }
    })).collect();
    let normalize = |name: &str| name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let found = if uid.is_some() || !by_uid.is_empty() { by_uid } else {
        let name = normalize(key);
        matches.into_iter().filter(|c| {
            c["name"].is_object() && normalize(&contacts::display_name(c)) == name
                || folded.strip_prefix("mailto:").or_else(|| folded.contains('@').then_some(folded.as_str())).is_some_and(|addr| {
                    c["emails"].as_object().into_iter().flat_map(|m| m.values()).any(|e| {
                        e["address"].as_str().is_some_and(|a| a.trim().to_lowercase() == addr)
                    })
                })
        }).collect()
    };
    found.into_iter().filter_map(|c| Some(Person {
        id: c["id"].as_str()?.into(),
        name: contacts::display_name(c),
        details: [contacts::first(c, "emails", "address").unwrap_or_default(), super::subtitle(c)].into_iter()
            .filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "),
    })).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_pages_use_only_the_selected_account_and_all_distinct_addresses() {
        let addrs = addresses(&[" BOB@example.test ".into(), "bob@example.test".into(), "other@example.test".into(), "".into()]);
        let client = Client::fake("https://mail.example.test", "alice-mail", &[], |calls| {
            let args = &calls[0][1];
            assert_eq!(args["accountId"], "alice-mail");
            let body = match calls[0][0].as_str().unwrap() {
                "Email/query" => {
                    assert_eq!(args["sort"], json!([{"property":"receivedAt","isAscending":false}]));
                    assert_eq!(args["limit"], MAIL_BATCH);
                    assert!(args["inMailbox"].is_null());
                    let clauses = &args["filter"]["conditions"];
                    assert_eq!(clauses[0], json!({"notKeyword":"$draft"}));
                    let headers = clauses[1]["conditions"].as_array().unwrap();
                    assert_eq!(headers.len(), 8);
                    for h in HEADERS {
                        assert!(headers.contains(&json!({h:"bob@example.test"})));
                        assert!(headers.contains(&json!({h:"other@example.test"})));
                    }
                    let first = args["position"].as_u64().unwrap();
                    assert!(first == 0 || first == 6);
                    let ids: Vec<_> = (first..9).map(|i| format!("m{i}")).collect();
                    json!({"accountId":"alice-mail","ids":ids,"queryState":"s1"})
                }
                "Email/get" => {
                    let list: Vec<Value> = args["ids"].as_array().unwrap().iter().rev().map(|id| {
                        let address = match id.as_str().unwrap() {
                            "m0" => "not-bob@example.test",
                            "m1" => " Other@EXAMPLE.test ",
                            _ => "bob@example.test",
                        };
                        json!({"id":id,"subject":id,"cc":[{"email":address}]})
                    }).collect();
                    json!({"accountId":"alice-mail","list":list})
                }
                _ => panic!("unexpected method"),
            };
            Ok(vec![json!([calls[0][0],body,calls[0][2]])])
        });
        let first = mail_page(&client, &addrs, Cursor::default()).unwrap();
        assert_eq!(first.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["m1", "m2", "m3", "m4", "m5"]);
        assert!(first.rows.iter().all(|r| r.account == "alice-mail"));
        let rest = mail_page(&client, &addrs, first.next.unwrap()).unwrap();
        assert_eq!(rest.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["m6", "m7", "m8"]);
        assert!(rest.next.is_none());
    }

    #[test]
    fn mail_empty_addresses_skip_the_server_and_stale_pages_restart() {
        let client = Client::fake("https://mail.example.test", "alice-mail", &[], |calls| {
            assert_eq!(calls[0][0], "Email/query");
            Ok(vec![json!(["Email/query", {"accountId":"alice-mail","ids":[],"queryState":"new"}, "q"])])
        });
        let without_mail = Client::fake("https://mail.example.test", "alice-mail", &[], |_| panic!("empty address list queried"));
        assert!(mail_page(&without_mail, &BTreeSet::new(), Cursor::default()).unwrap().rows.is_empty());
        let stale = Cursor { position: 10, query_state: "old".into() };
        assert!(matches!(mail_page(&client, &addresses(&["a@example.test".into()]), stale), Err(MailError::Changed)));
    }

    #[test]
    fn related_names_and_uids_resolve_inside_the_source_book() {
        let source = json!({"id":"source","name":{"full":"Lee Vale"},"addressBookIds":{"work":true,"other":false}});
        let card = |id: &str, book: &str| json!({"id":id,"uid":format!("urn:uuid:{id}"),"name":{"full":"Lee Vale"},"addressBookIds":{book:true}});
        let first = card("first", "work");
        let second = card("second", "work");
        let third = card("third", "other");
        let group = json!({"id":"group","kind":"group","name":{"full":"Lee Vale"},"addressBookIds":{"work":true}});
        let cards = [source.clone(), first, second, third, group];
        let ids = |key: &str, cards: &[Value]| related_people(&source, key, cards).into_iter().map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(ids("  lEe   vAle ", &cards), ["first", "second"]);
        assert_eq!(ids("Lee Vale", &cards[..2]), ["first"]);
        assert_eq!(ids("URN:UUID:FIRST", &cards), ["first"]);
        assert!(ids("urn:uuid:third", &cards).is_empty());
        assert!(ids("urn:uuid:first", &cards[2..]).is_empty());
        assert!(ids("Missing Person", &cards).is_empty());
    }

    #[test]
    fn event_activity_keeps_matching_future_occurrences_and_honors_attendee_overrides() {
        let now = "2026-12-01T00:00:00Z".parse().unwrap();
        let series = json!({"id":"series","title":"Check in","start":"2026-12-02T14:00:00","timeZone":"UTC","duration":"PT1H",
            "recurrenceRules":[{"frequency":"daily","count":3}],
            "participants":{"bob":{"calendarAddress":"mailto:BOB@example.test"}},
            "recurrenceOverrides":{"2026-12-03T14:00:00":{"participants/bob":null},"2026-12-04T14:00:00":{"status":"cancelled"}}});
        let other = json!({"id":"future","title":"Handoff","start":"2026-12-08T14:00:00","timeZone":"UTC","duration":"PT1H",
            "participants":{"bob":{"sendTo":{"other":"mailto:alias@example.test"}}}});
        let past = json!({"id":"past","title":"Past","start":"2026-11-20T14:00:00","timeZone":"UTC","duration":"PT1H",
            "organizerCalendarAddress":"mailto:bob@example.test"});
        let rows = event_rows(&[series, other, past], &addresses(&["bob@example.test".into(), "alias@example.test".into()]), now);
        assert_eq!(rows.iter().map(|r| (r.id.as_str(), r.title.as_str())).collect::<Vec<_>>(),
            [("series|2026-12-02T14:00:00", "Check in"), ("future", "Handoff")]);
    }
}
