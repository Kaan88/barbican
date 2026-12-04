//! Folder management over JMAP Mailbox and Email methods (5.6).
use super::mail::{self, check_set, folder_or_throw, str_arg, Folder, Target};
use super::{obj, str_, Ctx, Outcome, Risk, Tool};
use crate::jmap::DeleteConfirmation;
use serde_json::{json, Value};

pub(super) fn tools() -> Vec<Tool> {
    let folder = || str_("Folder name, path or id from list_folders.");
    let entries: [(_, _, _, _, _, _, fn(&Value, &Ctx) -> Result<Outcome, String>); 5] = [
        ("create_folder", "Create a folder under a folder or at the top of an account.",
            obj(json!({"parent": str_("Parent folder path/name, or a Login ID from jmap_accounts for the root."), "name": str_("")}), &["parent", "name"]),
            Risk::Change, describe_create as fn(&mut Value, &Ctx) -> Result<String, String>, None, create),
        ("rename_folder", "Rename a mail folder.",
            obj(json!({"folder": folder(), "name": str_("New name.")}), &["folder", "name"]),
            Risk::Change, describe_rename, None, edit),
        ("move_folder", "Move a mail folder into another folder.",
            obj(json!({"folder": folder(), "destination": folder()}), &["folder", "destination"]),
            Risk::Confirm, describe_move, None, edit),
        ("delete_folder", "Move the reviewed messages to Trash and delete the folder if empty. The user is always asked first.",
            obj(json!({"folder": folder()}), &["folder"]),
            Risk::Confirm, describe_delete, Some(delete_label as fn(&Value) -> Option<String>), delete),
        ("mark_folder_read", "Mark every message in a folder as read.",
            obj(json!({"folder": folder()}), &["folder"]),
            Risk::Change, describe_read, None, mark_read),
    ];
    entries.into_iter().map(|(name, description, parameters, risk, describe, confirm_label, run)| Tool {
        name, description, parameters, risk, describe: Some(describe),
        details: (name == "delete_folder").then_some(delete_details as fn(&Value) -> Option<String>), confirm_label, run: Some(run), timeout_ms: None,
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
        let l = ctx.mail.logins().into_iter().find(|login| login.id == parent)
            .ok_or_else(|| format!("No folder or login called \"{parent}\"."))?;
        let account = &l.client.account;
        let label = mail::account_name(&l.client, account);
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

fn deletion_tree(boxes: &[Value], id: &str) -> Result<Vec<String>, String> {
    if !boxes.iter().any(|b| b["id"] == id) { return Err("The folder no longer exists.".into()); }
    if crate::folders::subtree_has_role(boxes, id) {
        return Err("The folder tree includes a system folder (Inbox, Sent, Archive…), which cannot be deleted.".into());
    }
    Ok(crate::folders::subtree(boxes, id))
}

fn folder_chains<'a>(boxes: &'a [Value], ids: &[String]) -> Option<Vec<Vec<(&'a str, &'a str)>>> {
    let by_id: std::collections::HashMap<_, _> = boxes.iter().filter_map(|b| b["id"].as_str().map(|id| (id, b))).collect();
    ids.iter().map(|id| {
        let mut chain = Vec::new();
        let mut next = by_id.get_key_value(id.as_str());
        while let Some((&id, &folder)) = next {
            if chain.len() >= boxes.len() { return None; }
            chain.push((id, folder["name"].as_str().unwrap_or("(unnamed)")));
            let Some(parent) = folder["parentId"].as_str() else {
                chain.reverse();
                return Some(chain);
            };
            next = by_id.get_key_value(parent);
        }
        None
    }).collect()
}

fn reviewed_path(chain: &[(&str, &str)]) -> String {
    let names: Vec<_> = chain.iter().map(|(_, name)| super::super::context::one_line(name)).collect();
    format!("/{}", names.join("/"))
}

fn folder_names(names: &[String]) -> String {
    let mut label = names.iter().take(8).map(|name| format!("“{name}”")).collect::<Vec<_>>().join(", ");
    if names.len() > 8 { label.push_str(&format!(" and {} more", names.len() - 8)); }
    label
}

fn describe_delete(a: &mut Value, ctx: &Ctx) -> Result<String, String> {
    let f = pin(a, ctx)?;
    let t = target(ctx, &a["_folder"])?;
    let boxes = t.send(ctx, false, || t.client.mailboxes())?;
    let ids = deletion_tree(&boxes, &f.id)?;
    let chains = folder_chains(&boxes, &ids).ok_or("The server returned an incomplete folder path.")?;
    let descendants: Vec<_> = chains[1..].iter().filter_map(|chain| chain.last())
        .map(|(_, name)| super::super::context::one_line(name)).collect();
    let children = if descendants.is_empty() { String::new() }
        else { format!(", including {}", folder_names(&descendants)) };
    let root = format!("{}{}", f.account_name, reviewed_path(&chains[0]));
    a["_folderPaths"] = json!(chains.iter().map(|chain| reviewed_path(chain)).collect::<Vec<_>>());
    a["_folderChains"] = json!(chains);
    let rows = t.send(ctx, false, || t.client.query_all("Email/query", &t.account, json!({"filter": tree_filter(&ids)})))?;
    let mut messages: Vec<String> = serde_json::from_value(json!(rows)).map_err(|_| "The server returned invalid message IDs.")?;
    messages.sort_unstable();
    messages.dedup();
    let messages = mail::delete_snapshot(ctx, &t, &messages)?;
    if messages.iter().any(|(_, memberships)| !memberships.iter().any(|folder| ids.contains(folder))) {
        return Err("A message moved while preparing the approval. Review the folder and ask again.".into());
    }
    if messages.iter().any(|(_, memberships)| memberships.iter().all(|folder| ids.contains(folder))) {
        a["_trash"] = json!(mail::mailbox_for_role(&boxes, "trash")?.ok_or("This account has no Trash folder.")?);
    }
    a["_destroy"] = json!(ids);
    a["_messages"] = json!(messages);
    let count = messages.len();
    let noun = if count == 1 { "message" } else { "messages" };
    Ok(format!("Remove {count} reviewed {noun} from {root}{children}. Move only messages with no other folders to Trash, then delete the folder if empty. New mail will keep the folder from being deleted."))
}

fn tree_filter(ids: &[String]) -> Value {
    if ids.len() == 1 { return json!({"inMailbox": ids[0]}); }
    let conditions: Vec<_> = ids.iter().map(|id| json!({"inMailbox": id})).collect();
    json!({"operator": "OR", "conditions": conditions})
}

fn delete_details(a: &Value) -> Option<String> {
    let mut details = format!("Reviewed folders\n{}", a["_folderPaths"].as_array()?.iter()
        .filter_map(Value::as_str).collect::<Vec<_>>().join("\n"));
    let messages = a["_messages"].as_array()?;
    if !messages.is_empty() {
        details.push_str("\n\nUndo restores the original folder memberships and recreates deleted folders as needed.\n\nReviewed message IDs\n");
        details.push_str(&messages.iter().filter_map(|entry| entry[0].as_str()).map(super::super::context::one_line)
            .collect::<Vec<_>>().join("\n"));
    }
    Some(details)
}

fn delete_label(_: &Value) -> Option<String> { Some("Delete folder".into()) }

fn delete(a: &Value, ctx: &Ctx) -> Result<Outcome, String> {
    let t = target(ctx, &a["_folder"])?;
    let ids: Vec<String> = serde_json::from_value(a["_destroy"].clone()).map_err(|_| "Missing approved folders.")?;
    let messages = mail::approved_deletions(&a["_messages"])?;
    let trash = str_arg(a, "_trash");
    let chains: Vec<Vec<(String, String)>> = serde_json::from_value(a["_folderChains"].clone()).map_err(|_| "Missing reviewed folder paths.")?;
    let paths = std::sync::Arc::new(ids.iter().cloned().zip(chains).collect::<mail::FolderPaths>());
    let mut undo = Vec::new();
    let mut uncertain = Vec::new();
    let result = t.guarded(ctx, |before| {
        let id = str_arg(&a["_folder"], "id");
        let checked_tree = |boxes: &[Value]| -> Option<Vec<String>> {
            let current = deletion_tree(boxes, id).ok()?;
            // The IDs in the chains pin membership and parentage, independent of server ordering.
            if current.len() != ids.len() || !current.iter().all(|id| ids.contains(id)) { return None; }
            let chains = folder_chains(boxes, &ids)?;
            (json!(chains) == a["_folderChains"]).then_some(current)
        };
        let check_paths = || -> Result<(), String> {
            before(false)?;
            let boxes = t.client.mailboxes()?;
            checked_tree(&boxes).ok_or("The folder paths changed after review. Review the folder and ask again before deleting.")?;
            if !trash.is_empty() && mail::mailbox_for_role(&boxes, "trash")?.as_deref() != Some(trash) {
                return Err("The Trash folder changed after review. Review the folder and ask again.".into());
            }
            Ok(())
        };
        for chunk in messages.chunks(t.client.max_get().min(t.client.max_set())) {
            check_paths()?;
            trash_reviewed(&t, chunk, &paths, trash, &|write| {
                if write { check_paths()?; }
                before(write)
            }, &mut undo, &mut uncertain)?;
        }
        before(false)?;
        let (boxes, mut state) = t.client.mailboxes_with_state()?;
        let mut current = checked_tree(&boxes)
            .ok_or("The folder paths changed before removal. Review them and ask again. Only reviewed messages were processed.")?;
        before(false)?;
        let remaining = t.client.call(json!([["Email/query", {"accountId":t.account,"filter":tree_filter(&ids),"limit":1}, "empty"]]))?;
        if !remaining[0][1]["ids"].as_array().is_some_and(Vec::is_empty) {
            return Err("The folder still has mail and was kept. Only reviewed messages were processed.".into());
        }
        current.reverse();
        for id in current {
            let mut args = json!({"accountId": t.account, "destroy": [id], "onDestroyRemoveEmails": false});
            args["ifInState"] = json!(state.ok_or("The server did not provide a state for the folder tree.")?);
            before(true)?;
            let reply = t.client.call(json!([["Mailbox/set", args, "m"]]));
            ctx.folders.clear();
            let reply = reply.map_err(|error| format!("The folder could not be removed. New mail or folder changes may have prevented removal. Only reviewed messages were processed. {error}"))?;
            let result = &reply[0][1];
            if result["notDestroyed"][&id]["type"] == "mailboxHasEmail" {
                return Err("New mail arrived. The folder and new messages were kept. Only the reviewed messages were processed.".into());
            }
            check_set(result, &[id], true)?;
            state = result["newState"].as_str().map(str::to_owned);
        }
        Ok(Outcome::ok("Folder deleted. Messages that had no other folders were moved to Trash."))
    });
    mail::MailChange::report_folder_move(ctx, undo, uncertain);
    result
}

fn trash_reviewed(t: &Target, messages: &[(String, DeleteConfirmation)], paths: &std::sync::Arc<mail::FolderPaths>, trash: &str,
    before: &dyn Fn(bool) -> Result<(), String>, undo: &mut Vec<mail::MailUndo>, uncertain: &mut Vec<mail::MailUndo>) -> Result<(), String> {
    let ids = messages.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
    before(false)?;
    let (state, rows) = t.client.email_snapshot(&ids, &["id", "mailboxIds"])?;
    let mut update = serde_json::Map::new();
    let mut prepared = Vec::new();
    for (id, confirmation) in messages {
        let Some(row) = rows.iter().find(|row| row["id"] == *id) else { continue };
        if !confirmation.matches_membership(row) {
            return Err("A message's folders changed after review. Review them and ask again.".into());
        }
        let mut keep: serde_json::Map<_, _> = confirmation.mailboxes().iter().filter(|folder| !paths.contains_key(*folder))
            .map(|folder| (folder.clone(), Value::Bool(true))).collect();
        if keep.is_empty() {
            if trash.is_empty() { return Err("The reviewed Trash folder is missing.".into()); }
            keep.insert(trash.into(), Value::Bool(true));
        }
        let keep = Value::Object(keep);
        prepared.push(mail::MailUndo::folder_move(t, id, keep.clone(), &row["mailboxIds"], paths));
        update.insert(id.clone(), json!({"mailboxIds": keep}));
    }
    if update.is_empty() { return Ok(()); }
    before(true)?;
    // Preserve the exact restore and expected memberships before handing the batch to the transport.
    let batch_start = uncertain.len();
    uncertain.extend(prepared);
    let reply = t.client.email_set_in_state(&state, json!({"update": update}))
        .map_err(|_| "The server did not confirm the Trash move. The folder was kept.")?;
    let Some(result) = reply else {
        uncertain.truncate(batch_start);
        return Err("The mailbox changed after review. Review the folder and ask again.".into());
    };
    for entry in uncertain.split_off(batch_start) {
        let id = entry.id();
        if result["notUpdated"].get(id).is_some() { continue; }
        if result["updated"].get(id).is_some() { undo.push(entry); }
        else { uncertain.push(entry); }
    }
    check_set(&result, &update.keys().cloned().collect::<Vec<_>>(), false)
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

#[cfg(test)]
#[test]
fn a_later_state_mismatch_keeps_the_earlier_uncertain_folder_undo() {
    use super::fake;
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    let store = fake::store()
        .email("a", fake::email("first", "work", "a@example.test", "b@example.test", "First", "2026-11-30T00:00:00Z", "", &[]))
        .email("a", fake::email("second", "work", "a@example.test", "b@example.test", "Second", "2026-11-30T00:00:00Z", "", &[]));
    let batches = AtomicUsize::new(0);
    store.override_call(move |calls| {
        if calls[0][0] != "Email/set" { return None; }
        Some(if batches.fetch_add(1, Ordering::SeqCst) == 0 { Err("lost reply".into()) }
            else { Ok(vec![json!(["error", {"type":"stateMismatch"}, calls[0][2]])]) })
    });
    let ctx = Ctx::new(&Default::default(), Arc::new(fake::TestHost::new(true)), Arc::new(fake::mail(&store, vec![])), super::Cancel::new());
    let t = mail::target_of(ctx.mail.as_ref(), "l1", "a").unwrap();
    let paths = Arc::new(mail::FolderPaths::from([("work".into(), vec![("inbox".into(), "Inbox".into()), ("work".into(), "Clients".into())])]));
    let mut undo = Vec::new();
    let mut uncertain = Vec::new();
    for id in ["first", "second"] {
        let snapshot = mail::delete_snapshot(&ctx, &t, &[id.into()]).unwrap();
        let snapshot = mail::approved_deletions(&json!(snapshot)).unwrap();
        assert!(trash_reviewed(&t, &snapshot, &paths, "trash", &|_| Ok(()), &mut undo, &mut uncertain).is_err());
        assert_eq!(uncertain.iter().map(mail::MailUndo::id).collect::<Vec<_>>(), ["first"]);
    }
}
