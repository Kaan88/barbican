//! Settings rows must do something: every row with a key is read by code (or is left out as not
//! applicable), and the ones wired in the v27-settings lane are checked for their effect.

use crate::settings::{self, Account, Settings};
use serde_json::{json, Map, Value};

fn sources() -> String {
    fn walk(dir: &std::path::Path, out: &mut String) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() { walk(&p, out); continue; }
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            // the page that lists the rows and the sync that copies them do not "read" a setting
            if p.extension().is_some_and(|x| x == "rs") && name != "settings.rs" && name != "settings_sync.rs" && !name.ends_with("_tests.rs") {
                out.push_str(&std::fs::read_to_string(&p).unwrap_or_default());
            }
        }
    }
    let mut s = String::new();
    walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut s);
    s
}

fn shown_keys() -> Vec<(String, String, String)> {
    let s = Settings::with_prefs(Map::new());
    let cfg = crate::ai::Config::default();
    let acc = Account { email: String::new(), server: String::new(), auth: String::new() };
    let mut v = vec![];
    for (id, ..) in s.tab_list() {
        for r in s.rows(&id, &cfg, &acc) {
            if !r.key.is_empty() && r.kind != "section" { v.push((id.clone(), r.key.clone(), r.label.clone())); }
        }
    }
    v
}

#[test]
fn every_shown_row_is_read_somewhere() {
    let src = sources();
    let mut unread = vec![];
    for (tab, key, label) in shown_keys() {
        // rows the page builds from several keys or with a prefix are read by their prefix
        let head = key.split([':', '.']).next().unwrap_or(&key).to_string();
        // rows that edit one part of a stored list
        let key = match head.as_str() { "workday" => "calendarWorkingDays".to_string(), "hoverAction" => "hoverActions".to_string(), _ => key };
        if key == crate::settings_sync::DISABLED_KEY { continue; }
        let quoted = [format!("\"{key}\""), format!("\"{head}:"), format!("\"{head}.")];
        if !quoted.iter().any(|q| src.contains(q.as_str())) { unread.push(format!("{tab}: {key} ({label})")); }
    }
    assert!(unread.is_empty(), "rows shown that nothing reads (wire them or add them to NOT_APPLICABLE):\n{}", unread.join("\n"));
}

#[test]
fn the_not_applicable_rows_are_not_shown() {
    let keys: Vec<String> = shown_keys().into_iter().map(|k| k.1).collect();
    for (k, why) in settings::NOT_APPLICABLE {
        assert!(!keys.iter().any(|x| x == k), "{k} is shown ({why})");
        assert!(!why.is_empty());
    }
}

#[test]
fn the_date_region_orders_dates() {
    assert_eq!(settings::date_pattern("auto", true, false), "%d %b %Y");
    assert_eq!(settings::date_pattern("en-GB", false, false), "%d %b");
    assert_eq!(settings::date_pattern("en-US", true, true), "%a %b %-d, %Y");
    assert_eq!(settings::date_pattern("iso", true, false), "%Y-%m-%d");
    assert_eq!(settings::numeric_date_pattern("auto"), "%d/%m/%Y");
    assert_eq!(settings::numeric_date_pattern("en-US"), "%m/%d/%Y");
    assert_eq!(settings::numeric_date_pattern("iso"), "%Y-%m-%d");
    let t = chrono::TimeZone::with_ymd_and_hms(&chrono::Local, 2026, 11, 18, 14, 3, 0).unwrap();
    assert_eq!(t.format(&settings::date_pattern("en-US", true, true)).to_string(), "Wed Nov 18, 2026");
    assert_eq!(t.format(&settings::date_pattern("iso", true, false)).to_string(), "2026-11-18");
    assert_eq!(t.format(settings::clock_pattern(true)).to_string(), "2:03 PM");
    assert_eq!(t.format(settings::clock_pattern(false)).to_string(), "14:03");
}

#[test]
fn a_changed_date_region_persists_and_applies() {
    let mut s = Settings::with_prefs(Map::new());
    let mut cfg = crate::ai::Config::default();
    s.set("dateLocale", json!("en-US"), &mut cfg);
    assert_eq!(s.str("dateLocale", "auto"), "en-US");
    let row = s.rows("general", &cfg, &Account { email: String::new(), server: String::new(), auth: String::new() }).into_iter().find(|r| r.key == "dateLocale").expect("the row is shown");
    assert_eq!(row.options.get(row.index as usize).map(String::as_str), Some("Month/Day/Year"));
    let _: Value = json!(null);
}

#[test]
fn every_button_row_has_an_action() {
    let view = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/window/settings_view.rs")).unwrap();
    let s = Settings::with_prefs(Map::new());
    let cfg = crate::ai::Config::default();
    let acc = Account { email: String::new(), server: String::new(), auth: String::new() };
    let mut dead = vec![];
    for (id, ..) in s.tab_list() {
        for r in s.rows(&id, &cfg, &acc).into_iter().filter(|r| r.kind == "button") {
            let head = r.key.split('.').next().unwrap_or("");
            let handled = view.contains(&format!("\"{}\"", r.key)) || view.contains(&format!("starts_with(\"{head}.\")"))
                || r.key == crate::trustbook::SAVE_KEY;
            if !handled { dead.push(format!("{id}: {} ({})", r.key, r.label)); }
        }
    }
    // the update buttons only show in the default profile
    assert!(dead.is_empty(), "buttons that only say 'not built yet':
{}", dead.join("
"));
}
