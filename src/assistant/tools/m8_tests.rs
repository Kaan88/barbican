use super::{fake, run_tool, Ctx};
use crate::assistant::{config::{Actions, Settings}, Cancel, ToolCall};
use serde_json::{json, Value};
use std::sync::Arc;

fn call(ctx: &Ctx, name: &str, args: Value) -> String {
    run_tool(&ToolCall { id: "test".into(), name: name.into(), args, invalid: false }, ctx)
        .unwrap().content
}

fn store() -> fake::Store {
    fake::store()
        .object("a", "AddressBook", json!({"id": "personal", "name": "Personal", "isDefault": true, "myRights": {"mayWrite": true}}))
        .object("a", "AddressBook", json!({"id": "work", "name": "Work", "myRights": {"mayWrite": true}}))
        .object("a", "AddressBook", json!({"id": "directory", "name": "Directory", "myRights": {"mayWrite": false}}))
        .object("a", "ContactCard", json!({"id": "c1", "kind": "individual", "uid": "urn:uuid:test-1",
            "addressBookIds": {"personal": true}, "name": {"full": "Taylor Quinn"},
            "emails": {"e1": {"address": "taylor@example.test"}}, "addresses": {"a1": {"country": "Norway"}},
            "titles": {"r1": {"kind": "role", "name": "Maintainer"}, "t1": {"kind": "title", "name": "Lead"}}}))
        .object("a", "ContactCard", json!({"id": "c2", "kind": "individual", "uid": "urn:uuid:test-2",
            "addressBookIds": {"personal": true}, "name": {"full": "Avery Jones"}}))
}

fn context(store: &fake::Store, mode: Actions, yes: bool) -> (Ctx, Arc<fake::TestHost>) {
    let h = Arc::new(fake::TestHost::new(yes));
    let mut s = Settings::default();
    s.actions = mode;
    (Ctx::new(&s, h.clone(), Arc::new(fake::mail(store, vec![])), Cancel::new()), h)
}

#[test]
fn books_search_vcard_and_contact_patches_use_jscontact() {
    let s = store();
    let (c, h) = context(&s, Actions::Ask, true);
    let books: Value = serde_json::from_str(&call(&c, "list_address_books", json!({}))).unwrap();
    assert_eq!(books[2]["readOnly"], true);
    let matches: Value = serde_json::from_str(&call(&c, "search_contacts", json!({"query": "tAyLoR@"}))).unwrap();
    assert_eq!(matches[0]["id"], "l1/a/c1");
    assert_eq!(matches[0]["addressBook"], "Personal");
    assert!(call(&c, "get_contact", json!({"id": "l1/a/c1"})).contains("BEGIN:VCARD"));
    assert_eq!(call(&c, "create_contact", json!({"name": "Jane Smith", "email": "jane@example.test",
        "phone": "555-0101", "addressBook": "Work", "title": "Consultant", "note": "Example"})), "Added to Work.");
    assert_eq!(call(&c, "create_contact", json!({"name": "Second", "addressBook": "Directory"})), "Added to Personal.");
    let writes = s.calls("ContactCard/set");
    assert_eq!(writes[0]["create"]["c"]["addressBookIds"]["work"], true);
    assert_eq!(writes[0]["create"]["c"]["emails"]["v0"]["pref"], 1);
    assert_eq!(writes[0]["create"]["c"]["name"]["components"][1]["value"], "Smith");
    assert_eq!(call(&c, "update_contact", json!({"id": "l1/a/c1", "title": "", "emails": ["new@example.test"]})), "Contact updated.");
    let text = call(&c, "get_contact", json!({"id": "l1/a/c1"}));
    assert!(text.contains("Norway") && text.contains("new@example.test") && text.contains("ROLE:Maintainer"));
    assert!(!text.contains("taylor@example.test") && !text.contains("TITLE:Lead"));
    assert_eq!(call(&c, "delete_contact", json!({"id": "l1/a/c1"})), "Contact deleted.");
    assert_eq!(h.asked().last().unwrap().confirm_label.as_deref(), Some("Delete contact"));
}

#[test]
fn lists_use_contact_uids_and_member_changes_keep_other_properties() {
    let s = store();
    let (c, _) = context(&s, Actions::Auto, true);
    assert_eq!(call(&c, "edit_mailing_list", json!({"name": "Team", "add": ["l1/a/c1"]})), "Done.");
    let calls = s.calls("ContactCard/set");
    assert_eq!(calls[0]["create"]["g"]["kind"], "group");
    assert_eq!(calls[0]["create"]["g"]["members"]["urn:uuid:test-1"], true);
    assert_eq!(call(&c, "edit_mailing_list", json!({"list": "Team", "add": ["c2"], "remove": ["c1"]})), "Done.");
    let result: Value = serde_json::from_str(&call(&c, "list_mailing_lists", json!({}))).unwrap();
    assert_eq!(result[0]["name"], "Team");
    assert_eq!(result[0]["members"], json!(["Avery Jones (l1/a/c2)"]));
}

#[test]
fn skipped_contact_and_group_actions_issue_no_set() {
    for mode in [Actions::Off, Actions::Ask, Actions::Auto] {
        let s = store();
        let (c, h) = context(&s, mode, false);
        call(&c, "delete_contact", json!({"id": "l1/a/c1"}));
        if mode != Actions::Auto {
            call(&c, "create_contact", json!({"name": "Skipped"}));
            call(&c, "update_contact", json!({"id": "l1/a/c1", "note": "Skipped"}));
            call(&c, "edit_mailing_list", json!({"name": "Skipped"}));
        }
        assert!(s.calls("ContactCard/set").is_empty());
        assert!(h.asked().iter().all(|c| c.always));
    }
}
