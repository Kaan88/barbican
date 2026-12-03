//! Address books and JSContact cards, including group cards for mailing lists (5.8).
use super::mail::{check_set, str_arg, Target};
use super::{json as pretty, obj, records, str_, str_list, Ctx, Outcome, Risk, RiskOf, Tool};
use serde_json::{json, Map, Value};

const CAP: &str = "urn:ietf:params:jmap:contacts";
const GET: &str = "ContactCard/get";
const SET: &str = "ContactCard/set";

pub(super) fn tools() -> Vec<Tool> {
    let p = || str_("");
    let id = || str_("Contact id returned by search_contacts.");
    let read = |name, description, parameters, run| Tool {
        name, description, parameters, risk: RiskOf::Fixed(Risk::Read), describe: None,
        details: None, confirm_label: None, run: Some(run), timeout_ms: None,
    };
    let change = |name, description, parameters, describe, run| Tool {
        risk: RiskOf::Fixed(Risk::Change), describe: Some(describe),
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
            risk: RiskOf::Fixed(Risk::Confirm), describe: Some(describe_delete),
            confirm_label: Some(|_| Some("Delete contact".into())),
            ..read("delete_contact", "Delete a contact. The user is always asked first.", obj(json!({"id": id()}), &["id"]), delete)
        },
        read("list_mailing_lists", "List mailing lists (contact groups) with their members.", obj(json!({}), &[]), lists),
        change("edit_mailing_list", "Create a mailing list, or add/remove contacts by id in an existing list.",
            obj(json!({"list": str_("Existing list name or id, or omit to create a new one."),
                "name": str_("Name for a new list."), "addressBook": p(), "add": str_list("Contact ids to add."),
                "remove": str_list("Contact ids to remove.")}), &[]), describe_list, edit_list),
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

fn book_choice(ctx: &Ctx, spec: &str) -> Result<(Target, Value), String> {
    let mut choices = vec![];
    for t in records::targets(ctx, CAP) {
        let mut list = books(&t, ctx)?;
        list.retain(|b| !read_only(&t, b));
        // Prefer the configured default within an account, then its other writable books.
        list.sort_by_key(|b| b["isDefault"] != true);
        let matches = |b: &Value| records::local_id(&t, spec) == b["id"].as_str()
            || str_arg(b, "name").eq_ignore_ascii_case(spec);
        if !spec.is_empty() {
            if let Some(index) = list.iter().position(matches) {
                let book = list.swap_remove(index);
                return Ok((t, book));
            }
        }
        if let Some(book) = list.into_iter().next() {
            choices.push((t, book));
        }
    }
    choices.into_iter().next().ok_or_else(|| "No address book can take changes.".into())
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

fn summary(t: &Target, card: &Value, books: &[Value], short: bool) -> Value {
    let note = values(card, "notes", "note").join("\n");
    let note = if short { note.chars().take(300).collect() } else { note };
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
    let words = str_arg(a, "query").trim().to_lowercase();
    let mut results = vec![];
    for t in records::targets(ctx, CAP) {
        let books = books(&t, ctx)?;
        for card in cards(&t, ctx)?.into_iter().filter(|c| !group(c)) {
            let name = crate::contacts::display_name(&card);
            if std::iter::once(name.as_str()).chain(values(&card, "emails", "address"))
                .chain(values(&card, "organizations", "name")).any(|s| s.to_lowercase().contains(&words)) {
                results.push(summary(&t, &card, &books, true));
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
    let summary = summary(&t, &v, &books(&t, ctx)?, false);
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
    let (t, book) = book_choice(ctx, str_arg(a, "addressBook"))?;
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
    let description = format!("Add contact {}{suffix} to {}", str_arg(a, "name").trim(), str_arg(&book, "name"));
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

fn uid(v: &str) -> &str { v.strip_prefix("urn:uuid:").unwrap_or(v) }

fn member_key(card: &Value) -> &str { card["uid"].as_str().unwrap_or_else(|| str_arg(card, "id")) }

fn lists(_: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let mut out = vec![];
    for t in records::targets(ctx, CAP) {
        let books = books(&t, ctx)?;
        let cards = cards(&t, ctx)?;
        for list in cards.iter().filter(|c| group(c)) {
            let members: Vec<_> = list["members"].as_object().into_iter().flat_map(|m| m.keys()).map(|member| {
                let Some(c) = cards.iter().find(|c| uid(member) == uid(member_key(c)) || c["id"] == member.as_str())
                    else { return format!("Unknown member ({member})"); };
                let name = crate::contacts::display_name(c);
                let email = crate::contacts::first(c, "emails", "address");
                let label = email.map_or_else(|| name.clone(), |e| format!("{name} <{e}>"));
                format!("{label} ({})", records::id(&t, str_arg(c, "id")))
            }).collect();
            out.push(json!({"id": records::id(&t, str_arg(list, "id")), "name": crate::contacts::display_name(list),
                "addressBook": book_name(&books, list), "members": members}));
        }
    }
    Ok(Outcome::ok(if out.is_empty() { "No mailing lists.".into() } else { pretty(&json!(out)) }))
}

fn find_list(ctx: &Ctx, spec: &str) -> Result<(Target, Value), String> {
    let mut found = None;
    for t in records::targets(ctx, CAP) {
        let Some(id) = records::local_id(&t, spec) else { continue };
        let list = cards(&t, ctx)?;
        for card in list.into_iter().filter(group).filter(|c| c["id"] == id || crate::contacts::display_name(c).eq_ignore_ascii_case(spec)) {
            if found.is_some() { return Err("More than one mailing list matches. Use its full id from list_mailing_lists.".into()); }
            found = Some((records::pin(&t), card));
        }
    }
    let (key, card) = found.ok_or_else(|| format!("No mailing list called \"{spec}\"."))?;
    Ok((records::approved(ctx, CAP, &key)?, card))
}

fn describe_list(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let spec = str_arg(a, "list").trim();
    let add = read_list(a, "add")?;
    let remove = read_list(a, "remove")?;
    let (t, mut group, state, description) = if spec.is_empty() {
        let name = str_arg(a, "name").trim();
        if name.is_empty() { return Err("Give a name for the new list.".into()); }
        let (t, book) = book_choice(ctx, str_arg(a, "addressBook"))?;
        let group = json!({"@type": "Card", "version": "1.0", "kind": "group", "uid": crate::contacts_x::new_uid(),
            "name": {"full": name}, "addressBookIds": {str_arg(&book, "id"): true}});
        (t, group, Value::Null, format!("Create mailing list “{name}” in {}", str_arg(&book, "name")))
    } else {
        let (t, group) = find_list(ctx, spec)?;
        let book = editable(&t, ctx, &group)?;
        let reply = t.request(ctx, GET, json!({"ids": [group["id"]]}))?;
        let group = reply["list"][0].as_object().map(|g| Value::Object(g.clone())).ok_or("The mailing list no longer exists.")?;
        let description = format!("Change mailing list {} in {book}: add {}, remove {}", crate::contacts::display_name(&group), add.len(), remove.len());
        (t, group, reply["state"].clone(), description)
    };
    let mut members = group["members"].as_object().cloned().unwrap_or_default();
    for (ids, add) in [(&add, true), (&remove, false)] {
        let mut rows = Vec::new();
        for id in ids {
            rows.push(records::local_id(&t, id).ok_or("Give contacts from the same account as the mailing list.")?);
        }
        for chunk in rows.chunks(t.client.max_get()) {
            let contacts = t.get(ctx, GET, json!({"ids": chunk}))?;
            for id in chunk {
                let card = contacts.iter().find(|c| c["id"] == *id && !self::group(c)).ok_or_else(|| format!("No contact with id {id}."))?;
                let key = member_key(card);
                members.retain(|k, _| uid(k) != uid(key) && k.as_str() != *id);
                if add { members.insert(key.to_owned(), json!(true)); }
            }
        }
    }
    let mut set = if let Some(id) = group["id"].as_str() {
        json!({"update": {id: {"members": members}}})
    } else {
        group["members"] = json!(members);
        json!({"create": {"g": group}})
    };
    if !state.is_null() { set["ifInState"] = state; }
    a["_id"] = group["id"].clone();
    a["_set"] = set;
    a["_target"] = records::pin(&t);
    Ok(description)
}

fn edit_list(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let r = set(a, ctx)?;
    if let Some(id) = a["_id"].as_str() {
        check_set(&r, &[id.to_owned()], false)?;
    } else {
        crate::jmap::created_id(&r, "g")?;
    }
    Ok(Outcome::ok("Done."))
}
