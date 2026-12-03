//! Match overlapping eight-character fragments of real credentials in provider responses.
use std::{collections::HashSet, ops::Range};

const MIN_FRAGMENT: usize = 8;
const MIN_SECRET: usize = 16;
const PUBLIC_NAMES: &[&str] = &["openai", "openai-compatible", "anthropic", "ollama", "lmstudio",
    "openrouter", "claude", "claude code", "claude on this computer"];

pub(super) struct Redactor {
    fragments: HashSet<String>,
    complete: Vec<String>,
}

fn windows(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    text.char_indices().map(|(i, _)| i).zip(
        text.char_indices().map(|(i, _)| i).chain(std::iter::once(text.len())).skip(MIN_FRAGMENT),
    ).map(|(start, end)| start..end)
}

impl Redactor {
    pub fn new<'a>(keys: impl IntoIterator<Item = &'a str>) -> Self {
        let mut this = Self { fragments: HashSet::new(), complete: vec![] };
        for key in keys {
            let key = key.trim();
            if key.chars().count() < MIN_SECRET || PUBLIC_NAMES.iter().any(|name| name.eq_ignore_ascii_case(key)) {
                continue;
            }
            this.complete.push(key.into());
            this.fragments.extend(windows(key).filter_map(|r| {
                let part = &key[r];
                // Common provider names can also occur as a fragment of a longer key.
                (!PUBLIC_NAMES.iter().any(|name| name.contains(&part.to_ascii_lowercase()))).then(|| part.into())
            }));
        }
        this
    }

    fn fragments_in<'a>(&'a self, text: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
        windows(text).filter(|r| self.fragments.contains(&text[r.clone()]))
    }

    pub fn contains(&self, text: &str) -> bool {
        self.complete.iter().any(|key| text.contains(key))
            || (!self.fragments.is_empty() && self.fragments_in(text).next().is_some())
    }

    pub fn text(&self, text: &str) -> String {
        if self.complete.is_empty() { return text.into(); }
        let mut hits: Vec<_> = self.fragments_in(text).collect();
        for key in &self.complete { hits.extend(text.match_indices(key).map(|(i, s)| i..i + s.len())); }
        hits.sort_unstable_by_key(|r| r.start);
        let (mut out, mut end) = (String::new(), 0);
        for hit in hits {
            if end == 0 || hit.start > end {
                out.push_str(&text[end..hit.start]);
                out.push_str("•••");
            }
            end = end.max(hit.end);
        }
        out.push_str(&text[end..]);
        out
    }

    pub fn json_text(&self, text: &str) -> String {
        use serde_json::Value;
        fn scrub(redactor: &Redactor, value: &mut Value) -> bool {
            match value {
                Value::String(text) if redactor.contains(text) => { *text = redactor.text(text); true }
                Value::Array(values) => values.iter_mut().fold(false, |changed, value| scrub(redactor, value) || changed),
                Value::Object(map) => {
                    let mut changed = false;
                    for (key, mut value) in std::mem::take(map) {
                        let safe = redactor.text(&key);
                        changed |= safe != key;
                        changed |= scrub(redactor, &mut value);
                        map.insert(safe, value);
                    }
                    changed
                }
                _ => false,
            }
        }
        if let Ok(mut value) = serde_json::from_str(text) {
            if scrub(self, &mut value) { return value.to_string(); }
        }
        self.text(text)
    }
}

#[cfg(test)]
#[test]
fn full_keys_and_overlapping_fragments_are_redacted() {
    let r = Redactor::new(["αβγδεζηθικλμνξοπ", "xy", "qrstuvwxyz-94720", "openrouter-939075"]);
    assert_eq!(r.text("αβγδεζηθικλ then δεζηθικλ and qrstuvwx or xyx"), "••• then ••• and ••• or xyx");
    assert!(r.contains("found γδεζηθικ"));
    assert!(!r.contains("γδεζηθι"));
    let short = Redactor::new(["ollama", "local-provider", "test-key"]);
    assert_eq!(short.text("ollama and local-provider got test-key"), "ollama and local-provider got test-key");
    assert!(!r.contains("openrouter"));
    assert!(!Redactor::new(["OpenAI-compatible"]).contains("OpenAI-compatible"));
}
