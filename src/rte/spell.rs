//! Spell checking with the Windows spell checker (ISpellChecker, the engine Edge and
//! WebView2 use), in the writing language from settings. Results are cached per text,
//! so only changed paragraphs are checked again while typing.
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// Language tag for the `writingLanguage` setting ("auto" = the Windows user locale).
pub fn language_tag(pref: &str, user_locale: &str) -> String {
    match pref {
        "en" => "en-US".into(),
        "de" => "de-DE".into(),
        "fr" => "fr-FR".into(),
        "es" => "es-ES".into(),
        "tr" => "tr-TR".into(),
        "" | "auto" => if user_locale.is_empty() { "en-US".into() } else { user_locale.into() },
        other => other.into(),
    }
}

/// Byte ranges of UTF-16 ranges in `text`.
pub fn utf16_to_bytes(text: &str, ranges: &[(u32, u32)]) -> Vec<(usize, usize)> {
    let mut map = Vec::with_capacity(text.len() + 1); // utf16 index -> byte offset
    for (b, c) in text.char_indices() { for _ in 0..c.len_utf16() { map.push(b); } }
    map.push(text.len());
    ranges.iter().filter_map(|&(s, l)| {
        let (s, e) = (s as usize, (s + l) as usize);
        (e < map.len() && s < e).then(|| (map[s], map[e]))
    }).collect()
}

/// Words the checker should not flag: URLs, e-mail addresses, words with digits.
pub fn skip_word(w: &str) -> bool {
    w.contains("://") || w.contains('@') || w.starts_with("www.") || w.chars().any(|c| c.is_ascii_digit()) || w.chars().count() < 2
}

/// The whitespace-delimited token around byte range (s, e) of `text`.
fn token(text: &str, s: usize, e: usize) -> &str {
    let a = text[..s].rfind(char::is_whitespace).map(|i| i + text[i..].chars().next().unwrap().len_utf8()).unwrap_or(0);
    let b = text[e..].find(char::is_whitespace).map(|i| e + i).unwrap_or(text.len());
    &text[a..b]
}

#[cfg(windows)]
mod sys {
    use windows::core::{HSTRING, PWSTR};
    use windows::Win32::Globalization::*;
    use windows::Win32::System::Com::*;

    pub struct Checker(ISpellChecker);

    pub fn user_locale() -> String {
        let mut buf = [0u16; 85];
        let n = unsafe { GetUserDefaultLocaleName(&mut buf) };
        if n <= 1 { return String::new(); }
        String::from_utf16_lossy(&buf[..n as usize - 1])
    }

    /// Keeps COM loaded for the rest of the process (a reference on the MTA, never released).
    /// While a checker is alive, a thread without COM that asks for a WinRT factory
    /// (iana-time-zone's Calendar, behind `agent::local_tz`) gets it without taking a COM
    /// reference of its own (windows-core only pins the MTA when the call fails as
    /// uninitialized), and windows-core caches that factory in a static. When the thread that
    /// created the checker was the process's only apartment and ends, COM unloads
    /// Windows.Globalization.dll and the next time zone lookup calls into unmapped memory
    /// (STATUS_ACCESS_VIOLATION). The app's UI thread lives as long as the app, a test thread
    /// does not.
    fn keep_com_loaded() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| { let _ = unsafe { CoIncrementMTAUsage() }; });
    }

    pub fn create(tag: &str) -> Option<Checker> {
        keep_com_loaded();
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let f: ISpellCheckerFactory = CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let mut tag = tag.to_string();
            if !f.IsSupported(&HSTRING::from(&tag)).ok()?.as_bool() {
                // "de-AT" -> any supported "de-*", else English
                let base = tag.split('-').next().unwrap_or("en").to_string();
                let cand = [format!("{base}-{}", base.to_uppercase()), "en-US".to_string()];
                tag = cand.into_iter().find(|t| f.IsSupported(&HSTRING::from(t)).is_ok_and(|b| b.as_bool()))?;
            }
            f.CreateSpellChecker(&HSTRING::from(&tag)).ok().map(Checker)
        }
    }

    unsafe fn take(p: PWSTR) -> String {
        if p.is_null() { return String::new(); }
        let s = unsafe { p.to_string().unwrap_or_default() };
        unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
        s
    }

    impl Checker {
        /// UTF-16 (start, length) of the misspelled words.
        pub fn check(&self, text: &str) -> Vec<(u32, u32)> {
            let mut out = vec![];
            unsafe {
                let Ok(errs) = self.0.Check(&HSTRING::from(text)) else { return out };
                loop {
                    let mut e: Option<ISpellingError> = None;
                    if errs.Next(&mut e) != windows::Win32::Foundation::S_OK { break; }
                    let Some(e) = e else { break };
                    // CORRECTIVE_ACTION_DELETE marks repeated words: not a spelling mistake
                    if e.CorrectiveAction().is_ok_and(|a| a == CORRECTIVE_ACTION_DELETE) { continue; }
                    if let (Ok(s), Ok(l)) = (e.StartIndex(), e.Length()) { out.push((s, l)); }
                }
            }
            out
        }

        pub fn suggest(&self, word: &str) -> Vec<String> {
            let mut out = vec![];
            unsafe {
                let Ok(en) = self.0.Suggest(&HSTRING::from(word)) else { return out };
                loop {
                    let mut item = [PWSTR::null()];
                    let mut got = 0u32;
                    let hr = en.Next(&mut item, Some(&mut got));
                    if hr != windows::Win32::Foundation::S_OK || got == 0 { break; }
                    let s = take(item[0]);
                    if !s.is_empty() && s != word { out.push(s); }
                    if out.len() >= 6 { break; }
                }
            }
            out
        }

        pub fn add(&self, word: &str) { unsafe { let _ = self.0.Add(&HSTRING::from(word)); } }
        pub fn ignore(&self, word: &str) { unsafe { let _ = self.0.Ignore(&HSTRING::from(word)); } }
    }
}

// Linux: hunspell through the platform layer (nothing underlined without it)
#[cfg(not(windows))]
mod sys {
    pub use crate::platform::hunspell::{create, user_locale, Checker};
}

struct State {
    config: Option<(bool, String, String)>,
    revision: u64,
    ignored: HashSet<(String, String)>,
    checker: Option<(String, Option<sys::Checker>)>,
    cache: HashMap<String, Vec<(usize, usize)>>,
}

thread_local! {
    static ST: RefCell<State> = RefCell::new(State { config: None, revision: 0, ignored: HashSet::new(), checker: None, cache: HashMap::new() });
}

fn config(st: &mut State) -> (bool, String) {
    let on = crate::settings::bool_pref("spellCheck", true);
    let language = crate::settings::str_pref("writingLanguage", "auto");
    if st.config.as_ref().is_none_or(|(enabled, pref, _)| *enabled != on || *pref != language) {
        let tag = language_tag(&language, &sys::user_locale());
        st.config = Some((on, language, tag));
        st.revision = st.revision.wrapping_add(1);
    }
    (on, st.config.as_ref().unwrap().2.clone())
}

fn with_checker<R>(f: impl FnOnce(&sys::Checker, &mut HashMap<String, Vec<(usize, usize)>>) -> R) -> Option<R> {
    ST.with(|s| {
        let mut st = s.borrow_mut();
        let (on, tag) = config(&mut st);
        if !on { return None; }
        if st.checker.as_ref().is_none_or(|(t, _)| *t != tag) {
            st.cache.clear();
            st.checker = Some((tag.clone(), sys::create(&tag)));
        }
        let State { checker, cache, .. } = &mut *st;
        let c = checker.as_ref()?.1.as_ref()?;
        Some(f(c, cache))
    })
}

/// Settings changed: re-read them on the next check.
pub fn reload() { ST.with(|s| s.borrow_mut().config = None); }

pub fn revision() -> u64 {
    ST.with(|s| {
        let mut st = s.borrow_mut();
        config(&mut st);
        st.revision
    })
}

/// Misspelled words of a paragraph as byte ranges (empty when spell checking is off).
pub fn misspelled(text: &str) -> Vec<(usize, usize)> {
    if text.trim().is_empty() { return vec![]; }
    let hits = with_checker(|c, cache| {
        if let Some(r) = cache.get(text) { return r.clone(); }
        let r: Vec<(usize, usize)> = utf16_to_bytes(text, &c.check(text)).into_iter()
            .filter(|&(s, e)| !skip_word(token(text, s, e))).collect();
        if cache.len() > 2000 { cache.clear(); }
        cache.insert(text.to_string(), r.clone());
        r
    }).unwrap_or_default();
    let prefs = crate::settings::snapshot();
    ST.with(|s| {
        let st = s.borrow();
        let Some((_, _, lang)) = st.config.as_ref() else { return Vec::new() };
        let added = prefs.get("spellingDictionary").and_then(|v| v.get(lang));
        hits.into_iter().filter(|&(a, b)| {
            let word = text[a..b].to_lowercase();
            !st.ignored.contains(&(lang.clone(), word.clone()))
                && added.and_then(|v| v.get(&word)).is_none()
        }).collect()
    })
}

pub fn suggestions(word: &str) -> Vec<String> { with_checker(|c, _| c.suggest(word)).unwrap_or_default() }
/// Use the mdmail profile's dictionary so an edit does not change other applications.
pub fn add(word: &str) {
    let (_, lang) = ST.with(|s| config(&mut s.borrow_mut()));
    crate::settings::update_pref("spellingDictionary", |old| {
        let mut dict = old.filter(|v| v.is_object()).cloned().unwrap_or_else(|| serde_json::json!({}));
        if !dict[&lang].is_object() { dict[&lang] = serde_json::json!({}); }
        dict[&lang][word.to_lowercase()] = serde_json::Value::Bool(true);
        dict
    });
    reload();
}

pub fn ignore(word: &str) {
    ST.with(|s| {
        let mut st = s.borrow_mut();
        let (_, lang) = config(&mut st);
        st.ignored.insert((lang, word.to_lowercase()));
        st.revision = st.revision.wrapping_add(1);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags() {
        assert_eq!(language_tag("de", "en-GB"), "de-DE");
        assert_eq!(language_tag("auto", "en-GB"), "en-GB");
        assert_eq!(language_tag("auto", ""), "en-US");
    }

    #[test]
    fn utf16_ranges() {
        // "é" is 2 bytes / 1 unit, "😀" 4 bytes / 2 units
        let t = "é 😀 wrng";
        assert_eq!(utf16_to_bytes(t, &[(5, 4)]), vec![(t.len() - 4, t.len())]);
        assert_eq!(utf16_to_bytes(t, &[(0, 1)]), vec![(0, 2)]);
        assert!(utf16_to_bytes(t, &[(8, 9)]).is_empty());
    }

    #[test]
    fn skips() {
        assert!(skip_word("https://x.org/abc"));
        assert!(skip_word("me@x.org"));
        assert!(skip_word("abc123"));
        assert!(!skip_word("helo"));
        assert_eq!(token("see https://x.org/qq now", 14, 16), "https://x.org/qq");
    }

    #[cfg(windows)]
    #[test]
    fn windows_checker() {
        // the Windows spell checker is present on every Windows 8+ install with English
        let Some(c) = sys::create("en-US") else { return };
        let t = "This sentense has a mispelled word.";
        let r = utf16_to_bytes(t, &c.check(t));
        let words: Vec<&str> = r.iter().map(|&(s, e)| &t[s..e]).collect();
        assert!(words.contains(&"sentense"), "{words:?}");
        assert!(words.contains(&"mispelled"), "{words:?}");
        assert!(c.suggest("sentense").iter().any(|s| s == "sentence"));
    }

    /// Run by `a_checker_thread_ending_leaves_the_time_zone_lookup_working` in a process of its own:
    /// a thread creates a checker (the process's first COM), another thread looks the time zone
    /// up meanwhile, the checker thread ends, the time zone is looked up again.
    #[cfg(windows)]
    #[test]
    #[ignore = "run in its own process by the test below"]
    fn checker_thread_then_time_zone() {
        let (ready_tx, ready) = std::sync::mpsc::channel();
        let (go, go_rx) = std::sync::mpsc::channel::<()>();
        let t = std::thread::spawn(move || {
            let c = sys::create("en-US");
            if let Some(c) = &c { c.check("This sentense"); }
            ready_tx.send(()).unwrap();
            go_rx.recv().unwrap();
        });
        ready.recv().unwrap();
        let first = crate::agent::local_tz();
        go.send(()).unwrap();
        t.join().unwrap();
        assert_eq!(crate::agent::local_tz(), first);
    }

    #[cfg(windows)]
    #[test]
    fn a_checker_thread_ending_leaves_the_time_zone_lookup_working() {
        // regression: the unit tests crashed with STATUS_ACCESS_VIOLATION in about a third of the
        // parallel runs; in a fresh process this order crashed every time
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "rte::spell::tests::checker_thread_then_time_zone", "--ignored", "--test-threads=1"])
            .output().unwrap();
        assert!(out.status.success(), "{:?}\n{}", out.status, String::from_utf8_lossy(&out.stdout));
        assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
    }
}
