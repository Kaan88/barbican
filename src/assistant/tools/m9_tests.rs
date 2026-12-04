use super::{fake, run_tool, Ctx};
use crate::assistant::{config::{Actions, Settings}, Cancel, ToolCall};
use serde_json::{json, Value};
use std::sync::Arc;

fn call(ctx: &Ctx, name: &str, args: Value) -> String {
    run_tool(&ToolCall { id: "test".into(), name: name.into(), args, invalid: false }, ctx).unwrap().content
}

fn store() -> fake::Store {
    fake::store()
        .object("a", "Calendar", json!({"id": "personal", "name": "Personal", "sortOrder": 2}))
        .object("a", "Calendar", json!({"id": "read-only", "name": "Holidays", "myRights": {"mayWriteAll": false}}))
        .object("a", "Calendar", json!({"id": "disabled", "name": "Disabled", "isVisible": false}))
        .object("a", "Calendar", json!({"id": "tasks", "name": "Tasks", "isTasksOnly": true, "sortOrder": 3}))
        .object("a", "CalendarEvent", json!({"id": "weekly", "@type": "Event", "calendarIds": {"personal": true},
            "title": "Weekly sync", "description": "Example", "start": "2026-11-20T00:00:00", "duration": "P1D",
            "showWithoutTime": true, "recurrenceRules": [{"frequency": "weekly", "count": 3}]}))
        .object("a", "CalendarEvent", json!({"id": "timed", "@type": "Event", "calendarIds": {"personal": true},
            "title": "UTC event", "timeZone": "UTC", "start": "2026-11-25T12:00:00", "duration": "PT1H"}))
        .object("a", "CalendarEvent", json!({"id": "done", "@type": "Task", "calendarIds": {"tasks": true},
            "title": "Done", "progress": "completed"}))
}

fn context(s: &fake::Store, actions: Actions, yes: bool) -> (Ctx, Arc<fake::TestHost>) {
    let h = Arc::new(fake::TestHost::new(yes));
    let mut settings = Settings::default();
    settings.actions = actions;
    (Ctx::new(&settings, h.clone(), Arc::new(fake::mail(s, vec![])), Cancel::new()), h)
}

#[test]
fn event_and_task_queries_return_occurrences_timestamps_and_completed_flags() {
    let s = store();
    let (c, _) = context(&s, Actions::Off, true);
    let list: Value = serde_json::from_str(&call(&c, "list_calendars", json!({}))).unwrap();
    assert!(list.as_array().unwrap().iter().any(|c| c["name"] == "Holidays" && c["readOnly"] == true));
    assert!(list.as_array().unwrap().iter().any(|c| c["name"] == "Tasks" && c["supportsEvents"] == false));
    let list: Value = serde_json::from_str(&call(&c, "list_events", json!({"from": "2026-11-19", "to": "2026-12-05"}))).unwrap();
    assert_eq!(list[0]["start"], "2026-11-20");
    assert_eq!(list[0]["end"], "2026-11-21");
    assert_eq!(list[0]["recurring"], true);
    assert_eq!(list[1]["start"], "2026-11-25T12:00:00Z");
    assert_eq!(list[2]["id"], "l1/a/weekly");
    assert_eq!(list[2]["start"], "2026-11-27");
    assert_eq!(call(&c, "list_tasks", json!({})), "No tasks.");
    let tasks: Value = serde_json::from_str(&call(&c, "list_tasks", json!({"includeCompleted": true}))).unwrap();
    assert_eq!(tasks[0]["kind"], "task");
    assert_eq!(tasks[0]["completed"], true);
}

#[test]
fn creates_default_durations_and_updates_keep_duration_and_series_scope() {
    let s = store();
    let (c, h) = context(&s, Actions::Ask, true);
    assert!(call(&c, "create_event", json!({"title": "Meeting", "start": "2026-11-30T14:30"})).starts_with("Added to Personal"));
    assert!(call(&c, "create_event", json!({"title": "All day", "start": "2026-11-30", "end": "2026-11-30", "allDay": true})).starts_with("Added"));
    assert!(call(&c, "create_task", json!({"title": "Pay rent", "due": "2026-12-01", "calendar": "Tasks"})).starts_with("Added to Tasks"));
    let writes = s.calls("CalendarEvent/set");
    assert_eq!(writes[0]["create"]["n"]["duration"], "PT1H");
    assert_eq!(writes[1]["create"]["n"]["duration"], "P1D");
    assert_eq!(writes[2]["create"]["n"]["@type"], "Task");
    assert_eq!(writes[2]["create"]["n"]["due"], "2026-12-01T00:00:00");
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/weekly", "start": "2026-12-09"})).starts_with("Updated:"));
    assert_eq!(s.calls("CalendarEvent/set")[3]["update"]["weekly"]["duration"], "P1D");
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/done", "completed": false})).starts_with("Updated:"));
    assert_eq!(s.calls("CalendarEvent/set")[4]["update"]["done"]["percentComplete"], 0);
    assert!(call(&c, "delete_calendar_item", json!({"id": "l1/a/weekly"})).starts_with("Deleted"));
    assert!(h.asked().last().unwrap().description.contains("the whole series"));
    assert!(s.calls("CalendarEvent/set").iter().all(|r| r["sendSchedulingMessages"] == false));
}

#[test]
fn missing_approval_means_no_calendar_writes() {
    for mode in [Actions::Off, Actions::Ask, Actions::Auto] {
        let s = store();
        let (c, h) = context(&s, mode, false);
        call(&c, "delete_calendar_item", json!({"id": "l1/a/weekly"}));
        if mode != Actions::Auto {
            call(&c, "create_event", json!({"title": "Skipped", "start": "2027-01-01"}));
            call(&c, "create_task", json!({"title": "Skipped"}));
            call(&c, "update_calendar_item", json!({"id": "l1/a/weekly", "title": "Skipped"}));
        }
        assert!(s.calls("CalendarEvent/set").is_empty());
        assert!(h.asked().iter().all(|c| c.always));
    }
}

#[test]
fn tasks_off_hides_tools_and_rejects_calls_from_an_older_tool_list() {
    let s = store();
    let (mut c, host) = context(&s, Actions::Ask, true);
    c.tasks_override = Some(false);
    let defs = super::tools_for_with_tasks(&c.settings, false);
    assert!(defs.iter().all(|def| !matches!(def.name.as_str(), "list_tasks" | "create_task")));
    let edit = defs.iter().find(|def| def.name == "update_calendar_item").unwrap();
    assert!(edit.parameters["properties"].get("due").is_none());
    assert!(edit.parameters["properties"].get("completed").is_none());
    let off = super::calendar::TASKS_OFF;
    assert_eq!(call(&c, "list_tasks", json!({})), off);
    assert_eq!(call(&c, "create_task", json!({"title": "Hidden task"})), off);
    for name in ["update_calendar_item", "delete_calendar_item"] {
        let result = run_tool(&ToolCall { id: "test".into(), name: name.into(), args: json!({"id": "l1/a/done"}), invalid: false }, &c);
        assert_eq!(result.unwrap_err(), off);
    }
    assert!(host.asked().is_empty());
    assert!(s.calls("CalendarEvent/set").is_empty());
    assert!(call(&c, "update_calendar_item", json!({"id": "l1/a/weekly", "title": "Event still editable"})).starts_with("Updated"));
}
