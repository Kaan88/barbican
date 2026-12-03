//! Folder management over JMAP Mailbox and Email methods (5.6).
use super::mail::{self, check_set, folder_or_throw, str_arg, Folder, Target};
use super::{obj, str_, Ctx, Outcome, Risk, RiskOf, Tool};
use serde_json::{json, Value};

pub(super) fn tools() -> Vec<Tool> {
    let folder = || str_("Folder name, path or id from list_folders.");
    let entries: [(_, _, _, _, _, _, fn(&Value, &Ctx) -> Result<Outcome, String>); 5] = [
        ("create_folder", "Create a folder under a folder or at the top of an account.",
            obj(json!({"parent": str_("Parent folder path/name, or an account name."), "name": str_("")}), &["parent", "name"]),
            Risk::Change, describe_create as fn(&mut Value, &Ctx) -> Result<String, String>, None, create),
        ("rename_folder", "Rename a mail folder.",
            obj(json!({"folder": folder(), "name": str_("New name.")}), &["folder", "name"]),
            Risk::Change, describe_rename, None, edit),
        ("move_folder", "Move a mail folder into another folder.",
            obj(json!({"folder": folder(), "destination": folder()}), &["folder", "destination"]),
            Risk::Change, describe_move, None, edit),
        ("delete_folder", "Delete a mail folder and everything in it. The user is always asked first.",
            obj(json!({"folder": folder()}), &["folder"]),
            Risk::Confirm, describe_delete, Some(delete_label as fn(&Value) -> Option<String>), delete),
        ("mark_folder_read", "Mark every message in a folder as read.",
            obj(json!({"folder": folder()}), &["folder"]),
            Risk::Change, describe_read, None, mark_read),
    ];
    entries.into_iter().map(|(name, description, parameters, risk, describe, confirm_label, run)| Tool {
        name, description, parameters, risk: RiskOf::Fixed(risk), describe: Some(describe),
        details: None, confirm_label, run: Some(run), timeout_ms: None,
    }).collect()
}

fn folder_key(f: &Folder) -> Value {
    json!({"login": f.login, "account": f.account, "id": f.id, "path": f.path})
}

fn target(ctx: &Ctx, key: &Value) -> Result<Target, String> {
    let t = mail::target_of(&*ctx.mail, str_arg(key, "login"), str_arg(key, "account"))?;
    if let Some(generation) = key["generation"].as_u64() {
        if generation != t.generation() { return Err(super::LOGGED_OUT.into()); }
    }
    Ok(t)
}

fn label(f: &Folder) -> String {
    format!("{}{}", f.account_name, f.path)
}

fn name(a: &Value) -> Result<&str, String> {
    let name = str_arg(a, "name").trim();
    if name.is_empty() { Err("Give the folder a name.".into()) } else { Ok(name) }
}

fn describe_create(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let name = name(a)?.to_owned();
    let parent = str_arg(a, "parent").trim();
    let folders = ctx.folders.get(ctx)?;
    let (key, label) = if let Some(f) = mail::find_folder(&folders, parent) {
        (folder_key(f), label(f))
    } else {
        let (l, account) = ctx.mail.logins().into_iter().find_map(|l| {
            let account = mail::accounts_of(&l.client).into_iter().find(|id| {
                !parent.is_empty() && mail::account_matches(&l, id, parent)
            })?;
            Some((l, account))
        }).ok_or_else(|| format!("No folder or account called \"{parent}\"."))?;
        let label = mail::account_name(&l.client, &account);
        (json!({"login": l.id, "account": account, "path": ""}), label)
    };
    a["_folder"] = key;
    a["_folder"]["generation"] = json!(target(ctx, &a["_folder"])?.generation());
    Ok(format!("Create folder “{name}” in {label}"))
}

fn create(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let key = &a["_folder"];
    let t = target(ctx, key)?;
    let name = name(a)?;
    let r = t.request(ctx, "Mailbox/set", json!({"create": {"n": {
        "name": name, "parentId": key["id"], "isSubscribed": true
    }}}));
    ctx.folders.clear();
    let r = r?;
    crate::jmap::created_id(&r, "n")?;
    Ok(Outcome::ok(format!("Created {}/{name}.", str_arg(key, "path"))))
}

fn pin(a: &mut Value, ctx: &Ctx) -> Result<Folder, String> {
    let folders = ctx.folders.get(ctx)?;
    let f = folder_or_throw(&folders, str_arg(a, "folder"))?.clone();
    a["_folder"] = folder_key(&f);
    a["_folder"]["generation"] = json!(target(ctx, &a["_folder"])?.generation());
    Ok(f)
}

fn describe_rename(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let f = pin(a, ctx)?;
    let name = name(a)?.to_owned();
    a["_patch"] = json!({"name": name});
    a["_path"] = json!(format!("{}/{name}", f.path.rsplit_once('/').map_or("", |(p, _)| p)));
    Ok(format!("Rename folder {} to “{name}”", label(&f)))
}

fn describe_move(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let f = pin(a, ctx)?;
    let folders = ctx.folders.get(ctx)?;
    let dest = folder_or_throw(&folders, str_arg(a, "destination"))?;
    if (f.login.as_str(), f.account.as_str()) != (dest.login.as_str(), dest.account.as_str()) {
        return Err("Choose a destination in the same account.".into());
    }
    if dest.id == f.id || dest.path.starts_with(&format!("{}/", f.path)) {
        return Err("A folder cannot move into itself or its descendants.".into());
    }
    a["_patch"] = json!({"parentId": dest.id});
    a["_path"] = json!(format!("{}/{}", dest.path, f.name));
    Ok(format!("Move folder {} into {}", label(&f), label(dest)))
}

fn edit(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let key = &a["_folder"];
    let t = target(ctx, key)?;
    let id = str_arg(key, "id");
    let r = t.request(ctx, "Mailbox/set", json!({"update": {id: a["_patch"]}}));
    ctx.folders.clear();
    check_set(&r?, &[id.to_owned()], false)?;
    let verb = if a["_patch"].get("name").is_some() { "Renamed" } else { "Moved" };
    Ok(Outcome::ok(format!("{verb} to {}.", str_arg(a, "_path"))))
}

fn describe_delete(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let f = pin(a, ctx)?;
    let t = target(ctx, &a["_folder"])?;
    let boxes = t.send(ctx, false, || t.client.mailboxes())?;
    if !boxes.iter().any(|b| b["id"] == f.id) { return Err("The folder no longer exists.".into()); }
    if crate::folders::subtree_has_role(&boxes, &f.id) {
        return Err("It holds a system folder (Inbox, Sent, Archive...), which is not deleted.".into());
    }
    let ids = crate::folders::subtree(&boxes, &f.id);
    let children = if ids.len() > 1 { format!(", including {} subfolders", ids.len() - 1) } else { String::new() };
    a["_destroy"] = json!(ids);
    Ok(format!("Delete the folder {} with all its messages{children}", label(&f)))
}

fn delete_label(_: &Value) -> Option<String> { Some("Delete folder".into()) }

fn delete(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = target(ctx, &a["_folder"])?;
    let ids: Vec<String> = serde_json::from_value(a["_destroy"].clone()).map_err(|_| "Missing approved folders.")?;
    let boxes = t.send(ctx, false, || t.client.mailboxes())?;
    let id = str_arg(&a["_folder"], "id");
    if !boxes.iter().any(|b| b["id"] == id) || crate::folders::subtree_has_role(&boxes, id)
        || crate::folders::subtree(&boxes, id) != ids {
        return Err("The folder tree changed during approval. Check it before retrying.".into());
    }
    for id in ids.into_iter().rev() {
        let r = t.request(ctx, "Mailbox/set", json!({"destroy": [id], "onDestroyRemoveEmails": true}));
        ctx.folders.clear();
        check_set(&r?, &[id], true)?;
    }
    Ok(Outcome::ok("Folder deleted."))
}

fn describe_read(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let f = pin(a, ctx)?;
    Ok(format!("Mark everything in {} as read", label(&f)))
}

fn mark_read(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = target(ctx, &a["_folder"])?;
    let mut previous = Vec::new();
    loop {
        let r = t.request(ctx, "Email/query", json!({
            "filter": {"inMailbox": a["_folder"]["id"], "notKeyword": "$seen"},
            "limit": t.client.max_set()
        }))?;
        let ids: Vec<String> = serde_json::from_value(r["ids"].clone()).map_err(|_| "The server returned no message ids.")?;
        if ids.is_empty() { return Ok(Outcome::ok("Done.")); }
        if ids == previous { return Err("The server kept returning the same unread messages. Check the folder before retrying.".into()); }
        mail::update(ctx, &t, &ids, &json!({"keywords/$seen": true}))?;
        previous = ids;
    }
}
