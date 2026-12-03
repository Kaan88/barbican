//! Match full keys and overlapping eight-character fragments in untrusted provider text.
use std::{collections::HashSet, ops::Range};

const MIN_FRAGMENT: usize = 8;

pub(super) struct Redactor {
    fragments: HashSet<String>,
    short: Vec<String>,
}

fn windows(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    text.char_indices().map(|(i, _)| i).zip(
        text.char_indices().map(|(i, _)| i).chain(std::iter::once(text.len())).skip(MIN_FRAGMENT),
    ).map(|(start, end)| start..end)
}

impl Redactor {
    pub fn new<'a>(keys: impl IntoIterator<Item = &'a str>) -> Self {
        let mut this = Self { fragments: HashSet::new(), short: vec![] };
        for key in keys {
            let key = key.trim();
            if key.is_empty() { continue; }
            if key.chars().count() < MIN_FRAGMENT { this.short.push(key.into()); }
            else { this.fragments.extend(windows(key).map(|r| key[r].into())); }
        }
        this
    }

    fn fragments_in<'a>(&'a self, text: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
        windows(text).filter(|r| self.fragments.contains(&text[r.clone()]))
    }

    pub fn contains(&self, text: &str) -> bool {
        self.short.iter().any(|key| text.contains(key))
            || (!self.fragments.is_empty() && self.fragments_in(text).next().is_some())
    }

    pub fn text(&self, text: &str) -> String {
        let mut hits: Vec<_> = if self.fragments.is_empty() { vec![] } else { self.fragments_in(text).collect() };
        for key in &self.short {
            hits.extend(text.char_indices().filter_map(|(i, _)| text[i..].starts_with(key).then_some(i..i + key.len())));
        }
        if hits.is_empty() { return text.into(); }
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
    let r = Redactor::new(["αβγδεζηθικλ", "xy", "qrstuvwxyz"]);
    assert_eq!(r.text("αβγδεζηθικλ then δεζηθικλ and qrstuvwx or xyx"), "••• then ••• and ••• or •••x");
    assert!(r.contains("found γδεζηθικ"));
    assert!(!r.contains("γδεζηθι"));
}
