//! User-opened calendar links and files use the same instance handoff as mailto.
use std::path::PathBuf;

pub fn feed(raw: &str) -> Option<String> {
    let scheme = raw.split_once("://")?.0;
    if !(scheme.eq_ignore_ascii_case("webcal") || scheme.eq_ignore_ascii_case("webcals")) { return None; }
    let https = crate::cal_extra::normalize_feed_url(raw)?;
    let url = reqwest::Url::parse(&https).ok()?;
    url.host_str().filter(|_| url.username().is_empty() && url.password().is_none())?;
    Some(https)
}

pub fn calendar_file(raw: &str) -> Option<PathBuf> {
    if raw.chars().any(char::is_control) { return None; }
    let path = if raw.starts_with("file://") { reqwest::Url::parse(raw).ok()?.to_file_path().ok()? }
        else { PathBuf::from(raw) };
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    (path.is_absolute() && matches!(ext.as_str(), "ics" | "ical" | "ifb" | "icalendar")).then_some(path)
}

pub fn accepts(raw: &str) -> bool {
    crate::mailto::parse(raw).is_some() || feed(raw).is_some() || calendar_file(raw).is_some()
}

pub fn ask_before_open() -> bool {
    crate::settings::str_pref("protocolOpenMode", "active-session") == "new-tab"
}

pub fn register_calendar() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    #[cfg(windows)] {
        const APP: &str = r"HKCU\Software\mdmail\Calendar";
        const URL: &str = "mdmail.Url.webcal";
        const FILE: &str = "mdmail.File.Calendar";
        let mut values = Vec::new();
        for (id, title, protocol) in [(URL, "mdmail calendar link", true), (FILE, "iCalendar file in mdmail", false)] {
            let class = format!(r"HKCU\Software\Classes\{id}");
            values.push((class.clone(), String::new(), title.into()));
            if protocol { values.push((class.clone(), "URL Protocol".into(), String::new())); }
            values.push((format!(r"{class}\DefaultIcon"), String::new(), format!("\"{}\",0", exe.display())));
            values.push((format!(r"{class}\shell\open\command"), String::new(), format!("\"{}\" \"%1\"", exe.display())));
        }
        let cap = format!(r"{APP}\Capabilities");
        values.push((cap.clone(), "ApplicationName".into(), "mdmail Calendar".into()));
        values.push((cap.clone(), "ApplicationDescription".into(), "Open calendars in mdmail".into()));
        for scheme in ["webcal", "webcals"] {
            values.push((format!(r"{cap}\URLAssociations"), scheme.into(), URL.into()));
        }
        for ext in [".ics", ".ical", ".ifb", ".icalendar"] {
            values.push((format!(r"{cap}\FileAssociations"), ext.into(), FILE.into()));
        }
        values.push((r"HKCU\Software\RegisteredApplications".into(), "mdmail Calendar".into(), r"Software\mdmail\Calendar\Capabilities".into()));
        crate::mailto::write_windows_registration(values)?;
        crate::oauth::open_browser("ms-settings:defaultapps?registeredAppUser=mdmail%20Calendar");
        Ok("Choose mdmail Calendar for webcal links and .ics files in Windows Default apps.".into())
    }
    #[cfg(not(windows))] {
        let dir = crate::mailto::desktop_dir()?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let entry = crate::mailto::desktop_entry(&exe.to_string_lossy()).replace("Name=mdmail", "Name=mdmail Calendar")
            .replace("x-scheme-handler/mailto;", "x-scheme-handler/webcal;x-scheme-handler/webcals;text/calendar;");
        std::fs::write(dir.join("mdmail-calendar.desktop"), entry).map_err(|e| e.to_string())?;
        let _ = std::process::Command::new("update-desktop-database").arg(&dir).status();
        let status = std::process::Command::new("xdg-mime").args(["default", "mdmail-calendar.desktop", "x-scheme-handler/webcal", "x-scheme-handler/webcals", "text/calendar"]).status().map_err(|e| e.to_string())?;
        if status.success() { Ok("mdmail now opens calendar links and .ics files.".into()) }
        else { Err("mdmail Calendar was registered, but xdg-mime could not set it as the default.".into()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_calendar_links_and_files_from_arbitrary_launch_targets() {
        assert_eq!(feed("WEBCAL://calendar.example/feed"), Some("https://calendar.example/feed".into()));
        assert!(!accepts("webcal://name:pass@calendar.example/feed"));
        assert!(!accepts("https://calendar.example/feed.ics"));
        assert!(!accepts("relative.ics"));
        assert!(accepts("mailto:alice@example.com"));
        assert!(accepts(&std::env::temp_dir().join("An Event.ICS").to_string_lossy()));
    }
}
