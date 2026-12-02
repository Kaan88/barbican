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
    use crate::cal_fmt::{DateFmt, Region};
    let t = chrono::NaiveDate::from_ymd_opt(2026, 11, 4).unwrap().and_hms_opt(14, 3, 0).unwrap();
    for (locale, h12, stamp, numeric) in [
        ("auto", false, "Wed 4 Nov 2026, 14:03", "04/11/2026, 14:03"),
        ("en-US", true, "Wed Nov 4, 2026, 2:03 PM", "11/04/2026, 2:03 PM"),
        ("iso", false, "Wed 2026-11-04, 14:03", "2026-11-04, 14:03"),
    ] {
        let f = DateFmt::new(Region::of(locale), h12);
        assert_eq!(f.stamp(t, true, true), stamp);
        assert_eq!(f.numeric_stamp(t), numeric);
    }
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

fn acc() -> Account { Account { email: String::new(), server: String::new(), auth: String::new() } }

#[test]
fn external_sender_label_is_opt_in() {
    let key = crate::trust::SENDER_LABEL_KEY;
    assert!(!settings::default_bool(key));
    let cfg = crate::ai::Config::default();
    for (saved, enabled) in [(None, false), (Some(true), true), (Some(false), false)] {
        let mut prefs = Map::new();
        if let Some(saved) = saved { prefs.insert(key.into(), json!(saved)); }
        let s = Settings::with_prefs(prefs);
        let rows = s.rows("privacy", &cfg, &acc());
        let mut matching = rows.iter().filter(|r| r.key == key);
        assert_eq!(matching.next().expect("External label setting").on, enabled);
        assert!(matching.next().is_none(), "only one External label setting");
    }
}

/// What the Appearance page shows for `key`: the chosen option's label.
fn shown(s: &Settings, key: &str) -> String {
    let r = s.rows("appearance", &crate::ai::Config::default(), &acc()).into_iter().find(|r| r.key == key).unwrap_or_else(|| panic!("no {key} row"));
    r.options.get(r.index as usize).cloned().unwrap_or_default()
}

#[test]
fn the_theme_choices_persist_and_come_back_as_the_shown_choice() {
    let mut s = Settings::with_prefs(Map::new());
    let mut cfg = crate::ai::Config::default();
    assert_eq!(shown(&s, "theme"), "Dark", "dark until chosen");
    let labels = s.rows("appearance", &cfg, &acc()).into_iter().find(|r| r.key == "theme").unwrap().options;
    assert_eq!(labels, ["System", "Light", "Dark", "Warm", "Cool"]);
    for (i, want) in ["system", "light", "dark", "warm", "cool"].iter().enumerate() {
        let v = s.select_value("theme", i as i32);
        assert_eq!(v, json!(want));
        s.set("theme", v, &mut cfg);
        assert_eq!(s.str("theme", ""), *want);
        assert_eq!(shown(&s, "theme"), labels[i]);
    }
    // a backup keeps it, and so does an import from one
    s.set("theme", json!("warm"), &mut cfg);
    let export = s.export();
    let mut other = Settings::with_prefs(Map::new());
    other.import(&export).unwrap();
    assert_eq!(other.str("theme", ""), "warm");
    // a theme this app does not have is left out of an import
    let mut other = Settings::with_prefs(Map::new());
    let _ = other.import(&json!({"app": "mdmail", "settings": {"theme": "purple", "density": "compact"}}));
    assert_eq!(other.str("theme", "dark"), "dark");
    assert_eq!(other.str("density", ""), "compact");
}

#[test]
fn the_accent_and_the_shape_persist_and_reach_the_colours() {
    use crate::ui::metrics::{branded, Colours};
    let mut s = Settings::with_prefs(Map::new());
    let mut cfg = crate::ai::Config::default();
    assert_eq!(shown(&s, "accent"), "Default (brand)");
    assert_eq!(shown(&s, "cornerRadius"), "Default");
    assert_eq!(shown(&s, "menuShadow"), "Normal");
    assert!(!s.rows("appearance", &cfg, &acc()).iter().any(|r| r.key == "accentCustom"), "no colour box until Custom");
    // a swatch
    let green = s.select_value("accent", settings::ACCENTS.iter().position(|a| a.1 == "Green").unwrap() as i32);
    assert_eq!(green, json!("#0f7b5f"));
    s.set("accent", green, &mut cfg);
    assert_eq!(shown(&s, "accent"), "Green");
    let accent = s.str("accent", "theme");
    assert_ne!(Colours::resolve("light", None, &accent, "").pal.accent, branded(false).accent);
    // custom: the colour box appears, and its text is the accent
    s.set("accent", json!("custom"), &mut cfg);
    assert!(s.rows("appearance", &cfg, &acc()).iter().any(|r| r.key == "accentCustom"));
    s.set("accentCustom", json!("#7a3fbf"), &mut cfg);
    assert_eq!(s.str("accentCustom", ""), "#7a3fbf");
    assert_eq!(Colours::resolve("dark", None, &s.str("accent", ""), &s.str("accentCustom", "")).pal, Colours::resolve("dark", None, "#7a3fbf", "").pal);
    // shape
    s.set("cornerRadius", json!(0), &mut cfg);
    assert_eq!(shown(&s, "cornerRadius"), "Square");
    assert_eq!(s.int("cornerRadius", 8), 0);
    s.set("menuShadow", json!("none"), &mut cfg);
    assert_eq!(shown(&s, "menuShadow"), "None");
    // all of it round trips through a backup
    let mut other = Settings::with_prefs(Map::new());
    assert_eq!(other.import(&s.export()).unwrap(), 0, "nothing was left out");
    for k in ["accent", "accentCustom", "cornerRadius", "menuShadow"] { assert_eq!(other.prefs.get(k), s.prefs.get(k), "{k}"); }
}

// ---------------- v28-settings: one default per setting, fewer pages ----------------

fn page_rows(s: &Settings, page: &str) -> Vec<crate::ui_types::SettingRow> { s.rows(page, &crate::ai::Config::default(), &acc()) }

fn row_on(s: &Settings, page: &str, key: &str) -> crate::ui_types::SettingRow {
    page_rows(s, page).into_iter().find(|r| r.key == key).unwrap_or_else(|| panic!("no {key} row on {page}"))
}

/// Every place that reads a shown switch with a literal default (`bool("key", true)`,
/// `bool_pref("key", false)`, `get_bool(p, "key", true)`) uses the default the row shows, so a
/// fresh profile never shows Off for something that is on (the old Group by date).
#[test]
fn every_reader_uses_the_default_its_row_shows() {
    let src = sources();
    let s = Settings::with_prefs(Map::new());
    // each switch with the value its row shows on a fresh profile (as stored: an inverted row shows the opposite)
    let mut keys: Vec<(String, bool)> = vec![];
    for (id, ..) in s.tab_list() {
        for r in page_rows(&s, &id) {
            if r.kind == "toggle" && !r.key.contains(':') && !keys.iter().any(|k| k.0 == r.key) { let inv = s.is_inverted(&r.key); keys.push((r.key, r.on != inv)); }
        }
    }
    let mut wrong = vec![];
    for (key, want) in &keys {
        let want = *want;
        for lit in [true, false] {
            let pat = format!("\"{key}\", {lit})");
            for (at, _) in src.match_indices(&pat) {
                let before = &src[at.saturating_sub(24)..at];
                if before.contains("bool") && lit != want { wrong.push(format!("{key}: a reader says {lit}, the row shows {want}")); }
            }
        }
    }
    assert!(wrong.is_empty(), "defaults that disagree (fix the reader or settings::ROW_DEFAULTS):\n{}", wrong.join("\n"));
}

#[test]
fn group_by_date_shows_on_like_the_list_and_a_change_is_saved() {
    let scope = settings::CacheScope::new();
    let mut cfg = crate::ai::Config::default();
    let mut s = Settings::load();
    // a fresh profile: the list is grouped, and the row says so
    assert!(s.flag("groupListByDate"));
    assert!(row_on(&s, "reading", "groupListByDate").on);
    // the limit on the calendar's hours is off until chosen, as the calendar draws it
    assert!(!row_on(&s, "calendar", "calendarLimitHours").on);
    s.set("groupListByDate", json!(false), &mut cfg);
    let disk: Map<String, Value> = serde_json::from_str(&std::fs::read_to_string(scope.file()).unwrap()).unwrap();
    assert_eq!(disk["groupListByDate"], json!(false));
    let again = Settings::load();
    assert!(!again.flag("groupListByDate"));
    assert!(!row_on(&again, "reading", "groupListByDate").on);
}

#[test]
fn the_inbox_type_works_in_every_layout_and_shows_what_applies() {
    let mut cfg = crate::ai::Config::default();
    let mut s = Settings::with_prefs(Map::new());
    let chosen = |s: &Settings| { let r = row_on(s, "reading", "mvInboxType"); r.options[r.index as usize].clone() };
    assert_eq!(settings::inbox_type(&s.prefs), "default");
    assert_eq!(chosen(&s), "Default");
    // the section size only means something for the unread-first Inbox
    assert!(!page_rows(&s, "reading").iter().any(|r| r.key == "mvUnreadSectionSize"));
    s.set("mvInboxType", s.select_value("mvInboxType", 1), &mut cfg);
    assert_eq!(settings::inbox_type(&s.prefs), "unread-first");
    assert_eq!(chosen(&s), "Unread first");
    assert!(page_rows(&s, "reading").iter().any(|r| r.key == "mvUnreadSectionSize"));
    // a profile that chose Bulwark's Mountain View layout keeps its unread-first Inbox
    let old = Settings::with_prefs([("interfaceLayout".to_string(), json!("mountain-view"))].into_iter().collect());
    assert_eq!(settings::inbox_type(&old.prefs), "unread-first");
    assert_eq!(chosen(&old), "Unread first");
    // and the layout row, which moved nothing, is gone
    assert!(!page_rows(&old, "appearance").iter().any(|r| r.key == "interfaceLayout"));
}

#[test]
fn every_setting_has_one_page() {
    let s = Settings::with_prefs(Map::new());
    let mut seen: std::collections::HashMap<String, String> = Default::default();
    let mut twice = vec![];
    for (id, ..) in s.tab_list() {
        for r in page_rows(&s, &id).into_iter().filter(|r| !r.key.is_empty() && r.kind != "section") {
            if let Some(other) = seen.insert(r.key.clone(), id.clone()) { twice.push(format!("{} on {other} and {id}", r.key)); }
        }
    }
    assert!(twice.is_empty(), "settings shown on two pages:\n{}", twice.join("\n"));
    for key in ["fontSize", "plainTextFont", "sendConfirmation", "confirmDelete", "confirmArchive", "mailViewMode", "spellCheck"] {
        assert!(seen.contains_key(key), "{key} has no page");
    }
}

#[test]
fn the_pages_are_few_and_none_is_empty() {
    assert!(settings::PAGES.len() <= 15);
    let mut p = crate::ui::settings_page::Page::new(false, acc());
    let ids: Vec<String> = p.tabs.iter().map(|t| t.id.clone()).collect();
    // the demo's list: no keystore pages
    assert!(!ids.iter().any(|i| i == "ai"));
    for id in &ids {
        assert!(p.open_id(id), "{id}");
        let settings = p.rows.iter().filter(|r| r.kind != "section").count();
        let notes = p.rows.iter().filter(|r| r.kind == "section" && !r.desc.is_empty()).count();
        assert!(settings >= 3 || notes > 0, "{id} shows almost nothing: {:?}", p.rows.iter().map(|r| &r.label).collect::<Vec<_>>());
        assert!(!p.rows.iter().any(|r| r.label == "Loading…"), "{id} says Loading… without a server");
        assert!(!p.title.is_empty(), "{id} has a title");
    }
    // without the keystore the admin key is not offered
    assert!(p.open_id("backup"));
    assert!(!p.rows.iter().any(|r| r.key == "admin.key"));
}

#[test]
fn the_old_page_ids_open_their_new_page_and_search_finds_rows_there() {
    for (old, new) in [("message_list", "reading"), ("security", "privacy"), ("vacation", "rules"), ("filters", "rules"), ("organize", "folders"),
        ("recover", "folders"), ("calendars", "calendar"), ("addressbooks", "contacts"), ("desktop", "general"), ("about", "backup"), ("spam", "privacy")] {
        assert_eq!(settings::page_def(old).map(|d| d.id), Some(new), "{old}");
    }
    let mut p = crate::ui::settings_page::Page::new(false, acc());
    assert!(p.open_id("accessibility"));
    let shown = |p: &crate::ui::settings_page::Page| p.shown().iter().map(|&i| p.tabs[i].id.clone()).collect::<Vec<_>>();
    p.search("undo send");
    assert_eq!(shown(&p), ["composing"]);
    assert_eq!(p.tab_id(), "composing");
    assert!(p.rows.iter().any(|r| r.key == "sendDelaySeconds"));
    p.search("trash retention");
    assert!(shown(&p).contains(&"reading".to_string()));
    p.search("out of office");
    assert!(shown(&p).contains(&"rules".to_string()));
    p.search("start when you sign in");
    assert_eq!(shown(&p), ["general"]);
    p.search("");
    assert_eq!(p.shown().len(), p.tabs.len());
}

#[test]
fn a_bulwark_import_turns_the_unread_first_inbox_on_only_when_it_was_chosen() {
    let m = |v: Value| v.as_object().unwrap().clone();
    // Bulwark stores its default for everyone: not chosen, so it goes
    let mut p = m(json!({"mvInboxType": "unread-first", "theme": "dark"}));
    settings::migrate_inbox_type(&mut p);
    assert!(!p.contains_key("mvInboxType"));
    // its Mountain View layout was chosen, or the Inbox type itself: kept
    let mut mountain = m(json!({"mvInboxType": "unread-first", "interfaceLayout": "mountain-view"}));
    settings::migrate_inbox_type(&mut mountain);
    assert_eq!(mountain["mvInboxType"], json!("unread-first"));
    let mut chosen = m(json!({"mvInboxType": "unread-first", "explicitSettings": ["mvInboxType"]}));
    settings::migrate_inbox_type(&mut chosen);
    assert_eq!(chosen["mvInboxType"], json!("unread-first"));
    let mut other = m(json!({"mvInboxType": "unread-first", "explicitSettings": ["theme"]}));
    settings::migrate_inbox_type(&mut other);
    assert!(!other.contains_key("mvInboxType"));
    // through an import: a Bulwark file keeps the plain Inbox, mdmail's own export keeps the choice
    let mut s = Settings::with_prefs(Map::new());
    s.import(&json!({"mvInboxType": "unread-first", "theme": "dark", "showPreview": true})).unwrap();
    assert_eq!(settings::inbox_type(&s.prefs), "default");
    let mut s = Settings::with_prefs(Map::new());
    s.import(&json!({"version": 2, "settings": {"mvInboxType": "unread-first", "interfaceLayout": "mountain-view"}})).unwrap();
    assert_eq!(settings::inbox_type(&s.prefs), "unread-first");
    let mut s = Settings::with_prefs(Map::new());
    s.import(&json!({"app": "mdmail", "settings": {"mvInboxType": "unread-first"}})).unwrap();
    assert_eq!(settings::inbox_type(&s.prefs), "unread-first");
}

// ---------------- the calendar page takes Settings > Calendar ----------------

/// What a user does on the calendar page before it is looked at.
#[derive(Clone, Copy, Debug)]
enum CalDo {
    Nothing,
    /// The pointer comes to rest on a timed event (and the preview's delay runs out, if `wait`).
    Hover { wait: bool },
    /// The wheel: across (`dx`, later dates) and down.
    Wheel(f32, f32),
    /// Nothing, and the page is left in the view its settings open it in (Calendar opens in).
    Opened,
}

/// The calendar page with the mockups' demo calendars, given settings `s` the way the window
/// gives them (`calendar::cal_prefs_of` into `Page::apply_prefs`), in `view`, after `act`, drawn
/// into a picture: its pixels and the page's state.
fn cal_picture(s: &Settings, view: crate::ui::calendar_page::View, act: CalDo) -> (Vec<u8>, Value) {
    use crate::ui::calendar_page::{self as cp, CalInfo, Group, Page};
    use mdshared_ui::gfx::{Painter, Rect};
    let today = crate::ui::demo_cal::mock_today();
    let data = crate::ui::demo_cal::data(0, today).expect("the demo's calendars");
    let mut prefs = crate::calendar::cal_prefs_of(s);
    let mut page = Page::new(today, today.and_hms_opt(10, 42, 0).unwrap());
    page.frozen = true;
    page.apply_prefs(&prefs, false);
    if !matches!(act, CalDo::Opened) { page.set_view(view); }
    page.cals = data.cals.iter().map(|c| {
        let id = c["id"].as_str().unwrap_or("").to_string();
        CalInfo { name: c["name"].as_str().unwrap_or("").into(), color: cp::color_of(&data.cals, &id), shown: c["isVisible"] != false, writable: true, group: Group::Mine, tasks: false, id }
    }).collect();
    // the grid shows events only (as the mockups' demo does)
    prefs.tasks_on_calendar = false;
    prefs.birthdays = false;
    let expand = |page: &mut Page| { let (f, t) = page.range(); page.occs = crate::calendar::expand(&data.events, &[], &prefs, f, t); };
    expand(&mut page);
    let (w, h) = (1300u32, 820u32);
    let pal = crate::ui::metrics::Colours::new(false);
    let m = crate::ui::metrics::Metrics::DEFAULT;
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut draw = |page: &mut Page| {
        let mut bmp = mdshared_text::Bitmap::new(w, h);
        bmp.clear([255, 255, 255]);
        {
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            page.draw(&mut p, &pal, Rect::new(0.0, 40.0, 260.0, h as f32 - 40.0), Rect::new(260.0, 40.0, w as f32 - 260.0, h as f32 - 40.0), Rect::new(0.0, 0.0, w as f32, h as f32), &m, false);
        }
        bmp.pixels
    };
    draw(&mut page);
    match act {
        CalDo::Nothing | CalDo::Opened => {}
        CalDo::Hover { wait } => {
            let id = page.visible_occs().into_iter().find(|o| !o.all_day && page.rect_of_event(&o.id).is_some()).map(|o| o.id).expect("a timed event on screen");
            let r = page.rect_of_event(&id).unwrap();
            page.pointer_move(r.x + r.w / 2.0, r.y + r.h / 2.0);
            if page.take_peek_arm().is_some() && wait { page.peek_fire(); }
        }
        CalDo::Wheel(dx, dy) => { page.wheel(dx, dy); }
    }
    expand(&mut page);
    let px = draw(&mut page);
    (px, page.state_json())
}

/// Every row of Settings > Calendar's Views and Working days changes what the calendar page
/// shows: the page is drawn with the row as a fresh profile has it and with the row changed (by
/// the row's own setter), and the two pictures must differ. A row that is read but never used by
/// the page (the old dead rows: Limit visible hours, Light event colors, Free scrolling...) fails
/// here, and so does a new row nobody has given a case.
#[test]
fn every_calendar_view_row_changes_the_calendar_page() {
    // the pictures compared are drawn at one shadow scale: no shadow test changes it meanwhile
    let _scale = crate::ui::elevation::scale_lock::hold();
    use crate::ui::calendar_page::View;
    // the row, its changed value, other rows it needs (set on both sides), the view, the doing
    let cases: Vec<(&str, Value, Vec<(&str, Value)>, View, CalDo)> = vec![
        ("calendarViewMode", json!("week"), vec![], View::Month, CalDo::Opened),
        ("calendarViewMode", json!("agenda"), vec![], View::Month, CalDo::Opened),
        ("calendarDayStartHour", json!(10), vec![], View::Week, CalDo::Nothing),
        ("calendarDayStartHour", json!(10), vec![("calendarLimitHours", json!(true))], View::Day, CalDo::Nothing),
        ("calendarLimitHours", json!(true), vec![], View::Week, CalDo::Nothing),
        ("calendarDayEndHour", json!(15), vec![("calendarLimitHours", json!(true))], View::Week, CalDo::Nothing),
        ("calendarHideNonWorkingDays", json!(true), vec![], View::Week, CalDo::Nothing),
        ("showWeekNumbers", json!(true), vec![], View::Week, CalDo::Nothing),
        ("showTimeInMonthView", json!(true), vec![], View::Month, CalDo::Nothing),
        ("calendarMonthTimedEvents", json!("text"), vec![], View::Month, CalDo::Nothing),
        ("calendarMonthTimedEvents", json!("dot"), vec![], View::Month, CalDo::Nothing),
        ("calendarTintedEvents", json!(false), vec![], View::Week, CalDo::Nothing),
        ("calendarTintedEvents", json!(false), vec![], View::Month, CalDo::Nothing),
        ("calendarFreeScroll", json!(false), vec![], View::Month, CalDo::Wheel(0.0, 48.0)),
        ("calendarFreeScroll", json!(false), vec![], View::Week, CalDo::Wheel(48.0, 0.0)),
        ("calendarHoverPreview", json!("off"), vec![], View::Week, CalDo::Hover { wait: true }),
        ("calendarHoverPreview", json!("instant"), vec![], View::Week, CalDo::Hover { wait: false }),
    ];
    let _scope = settings::CacheScope::new();
    let mut cfg = crate::ai::Config::default();
    let fresh = Settings::with_prefs(Map::new());
    // the rows of the two groups the calendar page draws from
    let mut rows = vec![];
    let mut group = String::new();
    for r in page_rows(&fresh, "calendar") {
        if r.kind == "section" { group = r.label.clone(); continue; }
        if (group == "Views" || group == "Working days") && !r.key.is_empty() { rows.push(r); }
    }
    for want in ["calendarLimitHours", "calendarDayStartHour", "calendarDayEndHour", "calendarHideNonWorkingDays", "calendarTintedEvents", "calendarMonthTimedEvents", "calendarFreeScroll", "calendarHoverPreview", "workday:1"] {
        assert!(rows.iter().any(|r| r.key == want), "{want} is not shown under Calendar > Views / Working days");
    }
    let mut dead = vec![];
    for r in &rows {
        // a working day: its switch flipped, with non-working days hidden and without
        let mine: Vec<(Value, Vec<(&str, Value)>, View, CalDo)> = if r.key.starts_with("workday:") {
            vec![(json!(!r.on), vec![("calendarHideNonWorkingDays", json!(true))], View::Week, CalDo::Nothing),
                 (json!(!r.on), vec![], View::Week, CalDo::Nothing)]
        } else {
            cases.iter().filter(|c| c.0 == r.key).map(|c| (c.1.clone(), c.2.clone(), c.3, c.4)).collect()
        };
        if mine.is_empty() { dead.push(format!("{} ({}): no case; give it one that shows its effect on the page", r.key, r.label)); continue; }
        for (value, needs, view, act) in mine {
            let mut base = Settings::with_prefs(Map::new());
            for (k, v) in &needs { base.set(k, v.clone(), &mut cfg); }
            let mut changed = Settings::with_prefs(base.prefs.clone());
            changed.set(&r.key, value.clone(), &mut cfg);
            let (a, sa) = cal_picture(&base, view, act);
            let (b, sb) = cal_picture(&changed, view, act);
            if a == b { dead.push(format!("{} = {value} with {needs:?} in {view:?} after {act:?}: the page looks the same\n  before {sa}\n  after  {sb}", r.key)); }
        }
    }
    assert!(dead.is_empty(), "Settings > Calendar rows that do not change the calendar page:\n{}", dead.join("\n"));
}
