//! Account-qualified record ids and checked JMAP paging for assistant tools.
use super::mail::{str_arg, Target};
use super::{Ctx, LOGGED_OUT};
use serde_json::{json, Value};
use std::collections::HashSet;

pub(super) fn targets(ctx: &Ctx, cap: &str) -> Vec<Target> {
    let mut out = Vec::new();
    for login in ctx.mail.logins() {
        if !login.client.has(cap) { continue; }
        let primary = login.client.account_for(cap);
        out.push(Target::for_account(login.clone(), &primary));
        for (id, account) in login.client.session["accounts"].as_object().into_iter().flatten() {
            if *id != primary && account["accountCapabilities"].get(cap).is_some() {
                out.push(Target::for_account(login.clone(), id));
            }
        }
    }
    out
}

pub(super) fn id(t: &Target, id: &str) -> String {
    format!("{}/{}/{id}", t.login, t.account)
}

/// Raw ids are accepted when unique. Qualified ids restrict the server and account before I/O.
pub(super) fn local_id<'a>(t: &Target, id: &'a str) -> Option<&'a str> {
    match id.split_once('/') {
        Some((login, rest)) => {
            let (account, id) = rest.split_once('/')?;
            (login == t.login && account == t.account && !id.is_empty()).then_some(id)
        }
        None => (!id.is_empty()).then_some(id),
    }
}

pub(super) fn pin(t: &Target) -> Value {
    json!({"login": t.login, "account": t.account, "generation": t.generation()})
}

pub(super) fn approved(ctx: &Ctx, cap: &str, key: &Value) -> Result<Target, String> {
    targets(ctx, cap).into_iter().find(|t| t.login == str_arg(key, "login") &&
        t.account == str_arg(key, "account") && Some(t.generation()) == key["generation"].as_u64())
        .ok_or_else(|| LOGGED_OUT.into())
}

pub(super) fn is_read_only(t: &Target) -> bool {
    t.client.session["accounts"][&t.account]["isReadOnly"] == true
}

pub(super) fn rows(t: &Target, ctx: &Ctx, query: &str, get: &str, args: Value) -> Result<Vec<Value>, String> {
    let mut position = 0;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    loop {
        let mut req = args.clone();
        req["position"] = json!(position);
        req["calculateTotal"] = json!(true);
        req["limit"] = json!(t.client.max_get());
        let resp = t.request(ctx, query, req)?;
        let page = resp["ids"].as_array().ok_or("The server returned no record ids.")?;
        if page.is_empty() { break; }
        let new: Vec<_> = page.iter().filter(|id| seen.insert((*id).clone())).cloned().collect();
        if new.is_empty() { return Err("The server returned a repeated page of records.".into()); }
        for chunk in new.chunks(t.client.max_get()) {
            out.extend(t.get(ctx, get, json!({"ids": chunk}))?);
        }
        position += page.len();
        if resp["total"].as_u64().is_some_and(|total| position as u64 >= total) { break; }
    }
    Ok(out)
}
