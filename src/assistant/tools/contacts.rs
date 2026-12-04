//! Address books and individual JSContact cards (5.8).
use super::mail::{check_set, str_arg, Target};
use super::{json as pretty, obj, records, str_, str_list, Ctx, Outcome, Risk, Tool};
use serde_json::{json, Map, Value};

const CAP: &str = "urn:ietf:params:jmap:contacts";
const GET: &str = "ContactCard/get";
const SET: &str = "ContactCard/set";

pub(super) fn tools() -> Vec<Tool> {
    let p = || str_("");
    let id = || str_("Contact id returned by search_contacts.");
    let read = |name, description, parameters, run| Tool {
        name, description, parameters, risk: Risk::Read, describe: None,
        details: None, confirm_label: None, run: Some(run), timeout_ms: None,
    };
    let change = |name, description, parameters, describe, run| Tool {
        risk: Risk::Change, describe: Some(describe),
        ..read(name, description, parameters, run)
    };
    vec![
        read("list_address_books", "List address books.", obj(json!({}), &[]), list_books),
        read("search_contacts", "Find contacts by name, address or company. Returns ids for get_contact/update_contact.",
            obj(json!({"query": p()}), &["query"]), search),
        read("get_contact", "Get one contact with its full vCard.", obj(json!({"id": id()}), &["id"]), get),
        Tool {
            details: Some(|a| Some(super::json(&a["_set"]["create"]["c"]))),
            ..change("create_contact", "Add a contact.", obj(json!({
            "name": p(), "email": p(), "phone": p(), "organization": p(), "title": p(),
            "note": p(), "addressBook": str_("Address book name or id, optional.")
        }), &["name"]), describe_create, create)
        },
        Tool {
            details: Some(|a| Some(super::json(&a["_set"]["update"]))),
            ..change("update_contact", "Change a contact. Give only fields to replace. Emails and phones replace the whole list.",
            obj(json!({"id": id(), "name": p(), "emails": str_list(""), "phones": str_list(""),
                "organization": p(), "title": p(), "note": p()}), &["id"]), describe_update, update)
        },
        Tool {
            risk: Risk::Confirm, describe: Some(describe_delete),
            confirm_label: Some(|_| Some("Delete contact".into())),
            ..read("delete_contact", "Delete a contact. The user is always asked first.", obj(json!({"id": id()}), &["id"]), delete)
        },
    ]
}

fn books(t: &Target, c: &Ctx) -> Result<Vec<Value>, String> {
    t.get(c, "AddressBook/get", json!({"ids": null, "properties": ["id", "name", "isDefault", "myRights"]}))
}

fn read_only(t: &Target, book: &Value) -> bool {
    records::is_read_only(t) || book["myRights"]["mayWrite"] == false
        || (book["myRights"].is_object() && book["myRights"]["mayWrite"] != true)
}

fn list_books(_: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let mut out = vec![];
    for t in records::targets(ctx, CAP) {
        out.extend(books(&t, ctx)?.into_iter().map(|b| json!({
            "id": records::id(&t, str_arg(&b, "id")), "name": b["name"], "readOnly": read_only(&t, &b), "remote": true
        })));
    }
    Ok(Outcome::ok(pretty(&json!(out))))
}

fn book_choice(ctx: &Ctx, spec: Option<&str>) -> Result<(Target, Value), String> {
    let mut found = None;
    for t in records::targets(ctx, CAP) {
        if spec.is_some_and(|id| id.contains('/') && records::local_id(&t, id).is_none()) { continue; }
        let mut list = books(&t, ctx)?;
        list.retain(|b| !read_only(&t, b) && b["id"].is_string());
        let Some(spec) = spec else {
            if let Some(book) = list.iter().find(|b| b["isDefault"] == true).or(list.first()) {
                return Ok((t, book.clone()));
            }
            continue;
        };
        let mut matches = list.into_iter().filter(|b| records::local_id(&t, spec) == b["id"].as_str()
            || (!spec.contains('/') && str_arg(b, "name").eq_ignore_ascii_case(spec)));
        if let Some(book) = matches.next() {
            if found.is_some() || matches.next().is_some() {
                return Err("More than one address book matches. Use its full id from list_address_books.".into());
            }
            found = Some((t, book));
        }
    }
    found.ok_or_else(|| if spec.is_some() {
        "That address book could not be found or is read-only. Use list_address_books to choose a writable book.".into()
    } else {
        "No address book can take changes.".into()
    })
}

fn belongs(card: &Value, book: &Value) -> bool {
    card["addressBookIds"][str_arg(book, "id")] == true
}

fn book_name<'a>(books: &'a [Value], card: &Value) -> &'a str {
    books.iter().find(|b| belongs(card, b)).map_or("", |b| str_arg(b, "name"))
}

fn editable(t: &Target, ctx: &Ctx, card: &Value) -> Result<String, String> {
    books(t, ctx)?.into_iter().find(|b| belongs(card, b) && !read_only(t, b))
        .map(|b| str_arg(&b, "name").to_owned())
        .ok_or_else(|| "This card is in an address book that cannot take changes.".into())
}

fn cards(t: &Target, ctx: &Ctx) -> Result<Vec<Value>, String> {
    records::rows(t, ctx, "ContactCard/query", GET, json!({}))
}

fn values<'a>(card: &'a Value, key: &str, field: &str) -> Vec<&'a str> {
    card[key].as_object().into_iter().flat_map(|m| m.values()).filter_map(|v| v[field].as_str()).collect()
}

fn summary(t: &Target, card: &Value, books: &[Value], short: bool, redactor: &super::super::redact::Redactor) -> Value {
    let note = values(card, "notes", "note").join("\n");
    let note = redactor.outgoing_text(&note);
    let note = if short { super::super::redact::safe_prefix(&note, 300) } else { &note };
    let title = card["titles"].as_object().into_iter().flat_map(|m| m.values())
        .find(|v| v["kind"] != "role").map_or("", |v| str_arg(v, "name"));
    json!({
        "id": records::id(t, str_arg(card, "id")), "name": crate::contacts::display_name(card),
        "emails": values(card, "emails", "address"), "phones": values(card, "phones", "number"),
        "organization": values(card, "organizations", "name").join(", "), "title": title,
        "note": note, "addressBook": book_name(books, card)
    })
}

fn group(c: &Value) -> bool { c["kind"] == "group" || c["members"].is_object() }

fn search(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let redactor = ctx.settings.provider_redactor();
    let words = str_arg(a, "query").trim().to_lowercase();
    let mut results = vec![];
    for t in records::targets(ctx, CAP) {
        let books = books(&t, ctx)?;
        for card in cards(&t, ctx)?.into_iter().filter(|c| !group(c)) {
            let name = crate::contacts::display_name(&card);
            if std::iter::once(name.as_str()).chain(values(&card, "emails", "address"))
                .chain(values(&card, "organizations", "name")).any(|s| s.to_lowercase().contains(&words)) {
                results.push(summary(&t, &card, &books, true, &redactor));
                if results.len() == 50 { return Ok(Outcome::ok(pretty(&json!(results)))); }
            }
        }
    }
    Ok(Outcome::ok(if results.is_empty() { "No contacts found.".into() } else { pretty(&json!(results)) }))
}

fn lookup(ctx: &Ctx, spec: &str) -> Result<(Target, Value, Value), String> {
    let mut found = None;
    for t in records::targets(ctx, CAP) {
        let Some(id) = records::local_id(&t, spec) else { continue };
        let reply = t.request(ctx, GET, json!({"ids": [id]}))?;
        if let Some(v) = reply["list"].as_array().and_then(|list| list.iter().find(|c| c["id"] == id && !group(c))) {
            if found.is_some() { return Err("More than one contact has that id. Use its full id from search_contacts.".into()); }
            found = Some((t, v.clone(), reply["state"].clone()));
        }
    }
    found.ok_or_else(|| format!("No contact with id {spec}. Use search_contacts."))
}

fn get(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let (t, v, _) = lookup(ctx, str_arg(a, "id"))?;
    let summary = summary(&t, &v, &books(&t, ctx)?, false, &ctx.settings.provider_redactor());
    Ok(Outcome::ok(format!("{}\n\nvCard:\n{}", pretty(&summary), crate::vcard::generate(&[v]))))
}

fn contact_name(name: &str) -> Result<Value, String> {
    let name = name.trim();
    if name.is_empty() { return Err("Give the contact a name.".into()); }
    let (given, surname) = name.rsplit_once(char::is_whitespace).unwrap_or((name, ""));
    let components: Vec<_> = [("given", given.trim()), ("surname", surname.trim())].into_iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(kind, value)| json!({"@type": "NameComponent", "kind": kind, "value": value})).collect();
    Ok(json!({"@type": "Name", "full": name, "components": components, "isOrdered": true}))
}

fn entries(items: &[&str], kind: &str, field: &str, preferred: bool) -> Value {
    let mut m = Map::new();
    for (i, s) in items.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).enumerate() {
        let mut value = json!({"@type": kind, field: s});
        if preferred && i == 0 { value["pref"] = json!(1); }
        if kind == "Title" { value["kind"] = json!("title"); }
        m.insert(format!("v{i}"), value);
    }
    if m.is_empty() { Value::Null } else { Value::Object(m) }
}

const SINGLE: [(&str, &str, &str, &str); 3] = [
    ("organization", "organizations", "Organization", "name"),
    ("title", "titles", "Title", "name"),
    ("note", "notes", "Note", "note"),
];

fn describe_create(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let name = contact_name(str_arg(a, "name"))?;
    let destination = a.get("addressBook").map(|_| read_string(a, "addressBook")).transpose()?.map(str::trim);
    if destination == Some("") { return Err("Give a destination address book or omit the field.".into()); }
    let (t, book) = book_choice(ctx, destination)?;
    let mut card = json!({"@type": "Card", "version": "1.0", "uid": crate::contacts_x::new_uid(),
        "name": name, "addressBookIds": {str_arg(&book, "id"): true}});
    for (arg, key, kind, field) in SINGLE.into_iter().chain([
        ("email", "emails", "EmailAddress", "address"), ("phone", "phones", "Phone", "number")
    ]) {
        let value = entries(&[str_arg(a, arg)], kind, field, arg == "email");
        if !value.is_null() { card[key] = value; }
    }
    let email = str_arg(a, "email").trim();
    let suffix = if email.is_empty() { String::new() } else { format!(" <{email}>") };
    let account = super::mail::account_name(&t.client, &t.account);
    let description = format!("Add contact {}{suffix} to {} on account {account} ({})", str_arg(a, "name").trim(), str_arg(&book, "name"), t.client.username);
    a["_target"] = records::pin(&t);
    a["_book"] = book["name"].clone();
    a["_set"] = json!({"create": {"c": card}});
    Ok(description)
}

fn read_string<'a>(a: &'a Value, name: &str) -> Result<&'a str, String> {
    a[name].as_str().ok_or_else(|| format!("Give {name} as text."))
}

fn read_list<'a>(a: &'a Value, name: &str) -> Result<Vec<&'a str>, String> {
    let Some(values) = a.get(name) else { return Ok(vec![]); };
    values.as_array().and_then(|v| v.iter().map(Value::as_str).collect())
        .ok_or_else(|| format!("Give {name} as a list of strings."))
}

fn describe_update(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let (t, v, state) = lookup(ctx, str_arg(a, "id"))?;
    let book = editable(&t, ctx, &v)?;
    let mut patch = Map::new();
    let mut fields = vec![];
    if a.get("name").is_some() {
        patch.insert("name".into(), contact_name(read_string(a, "name")?)?);
        fields.push("name");
    }
    for (key, kind, field) in [("emails", "EmailAddress", "address"), ("phones", "Phone", "number")] {
        if a.get(key).is_some() {
            patch.insert(key.into(), entries(&read_list(a, key)?, kind, field, key == "emails"));
            fields.push(key);
        }
    }
    for (arg, key, kind, field) in SINGLE {
        if a.get(arg).is_none() { continue; }
        let mut value = entries(&[read_string(a, arg)?], kind, field, false);
        if arg == "title" {
            for (id, role) in v["titles"].as_object().into_iter().flatten().filter(|(_, x)| x["kind"] == "role") {
                let mut key = id.clone();
                while value.get(&key).is_some() { key.push('_'); }
                value[key] = role.clone();
            }
        }
        patch.insert(key.into(), value);
        fields.push(arg);
    }
    if fields.is_empty() { return Err("Give at least one field to change.".into()); }
    let mut set = json!({"update": {str_arg(&v, "id"): patch}});
    if !state.is_null() { set["ifInState"] = state; }
    a["_set"] = set;
    a["_target"] = records::pin(&t);
    a["_id"] = v["id"].clone();
    Ok(format!("Update contact {} in {book}: {}", crate::contacts::display_name(&v), fields.join(", ")))
}

fn describe_delete(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let (t, v, _) = lookup(ctx, str_arg(a, "id"))?;
    let book = editable(&t, ctx, &v)?;
    a["_target"] = records::pin(&t);
    a["_id"] = v["id"].clone();
    a["_set"] = json!({"destroy": [v["id"]]});
    Ok(format!("Delete contact {} from {book}", crate::contacts::display_name(&v)))
}

fn set(a: &Value, ctx: &Ctx) -> Result<Value, String> {
    let t = records::approved(ctx, CAP, &a["_target"])?;
    t.request(ctx, SET, a["_set"].clone())
}

fn create(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    crate::jmap::created_id(&set(a, ctx)?, "c")?;
    Ok(Outcome::ok(format!("Added to {}.", str_arg(a, "_book"))))
}

fn update(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    check_set(&set(a, ctx)?, &[str_arg(a, "_id").to_owned()], false)?;
    Ok(Outcome::ok("Contact updated."))
}

fn delete(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    check_set(&set(a, ctx)?, &[str_arg(a, "_id").to_owned()], true)?;
    Ok(Outcome::ok("Contact deleted."))
}
