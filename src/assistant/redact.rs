//! Credential handling for provider messages and model lists.
use std::ops::Range;

const MIN_PREFIX: usize = 16;

pub(super) struct Redactor {
    keys: Vec<String>,
}

impl Redactor {
    pub fn new<'a>(keys: impl IntoIterator<Item = &'a str>) -> Self {
        let mut keys: Vec<String> = keys.into_iter().map(str::trim).filter(|key| !key.is_empty()).map(String::from).collect();
        keys.sort_unstable();
        keys.dedup();
        Self { keys }
    }

    pub fn contains_key(&self, text: &str) -> bool {
        self.keys.iter().any(|key| text.contains(key))
    }

    fn hits(&self, text: &str, prefixes: bool) -> Vec<Range<usize>> {
        let mut hits = Vec::new();
        for key in &self.keys {
            let prefix = if prefixes { key.char_indices().nth(MIN_PREFIX).map_or(key.len(), |(i, _)| i) } else { key.len() };
            let first = key.chars().next().unwrap().len_utf8();
            let mut at = 0;
            while let Some(found) = text[at..].find(&key[..prefix]) {
                let start = at + found;
                let mut end = start + prefix;
                end += key[prefix..].chars().zip(text[end..].chars())
                    .take_while(|(a, b)| a == b).map(|(c, _)| c.len_utf8()).sum::<usize>();
                hits.push(start..end);
                at = start + first;
            }
        }
        hits
    }

    fn redact(&self, text: &str, prefixes: bool, preferred_mask: &str) -> String {
        let mut hits = self.hits(text, prefixes);
        if hits.is_empty() { return text.into(); }
        let mask = [preferred_mask, "•••", "***", "███", ""].into_iter().find(|mask| !self.contains_key(mask)).unwrap();
        hits.sort_unstable_by_key(|r| r.start);
        let (mut out, mut end) = (String::new(), 0);
        for hit in hits {
            if end == 0 || hit.start > end {
                out.push_str(&text[end..hit.start]);
                out.push_str(mask);
            }
            end = end.max(hit.end);
        }
        out.push_str(&text[end..]);
        // A mask can itself complete an overlapping credential containing a mask character.
        if self.hits(&out, prefixes).is_empty() { out } else { mask.into() }
    }

    /// Display messages hide full keys and any provider echo of a prefix of 16 characters or more.
    pub fn text(&self, text: &str) -> String { self.redact(text, true, "•••") }

    /// Model names only hide exact occurrences of a configured key.
    pub fn model_name(&self, name: &str) -> String { self.redact(name, false, "•••") }

    pub(super) fn outgoing(&self, text: &str) -> String {
        self.redact(text, false, "[redacted key]")
    }

    pub(super) fn outgoing_body(&self, body: &mut serde_json::Value) -> bool {
        !self.keys.is_empty() && self.scrub(body, &|_| false, true)
    }

    pub(super) fn scrub(&self, value: &mut serde_json::Value, secret_field: &impl Fn(&str) -> bool, embedded_json: bool) -> bool {
        use serde_json::Value;
        match value {
            Value::String(text) => {
                if embedded_json && text.trim_start().starts_with(['{', '[']) {
                    if let Ok(mut nested) = serde_json::from_str(text) {
                        if self.scrub(&mut nested, secret_field, false) {
                            *text = nested.to_string();
                            return true;
                        }
                    }
                }
                let safe = self.outgoing(text);
                let changed = safe != *text;
                *text = safe;
                changed
            }
            Value::Array(values) => values.iter_mut().fold(false, |changed, value| {
                self.scrub(value, secret_field, embedded_json) || changed
            }),
            Value::Object(fields) => {
                let mut changed = false;
                for (key, mut value) in std::mem::take(fields) {
                    if secret_field(&key) {
                        changed = true;
                        continue;
                    }
                    let safe = self.outgoing(&key);
                    changed |= safe != key;
                    changed |= self.scrub(&mut value, secret_field, embedded_json);
                    fields.insert(safe, value);
                }
                changed
            }
            _ => false,
        }
    }

    pub fn json_text(&self, text: &str) -> String {
        use serde_json::Value;
        fn scrub(redactor: &Redactor, value: &mut Value) -> bool {
            match value {
                Value::String(text) => {
                    let safe = redactor.text(text);
                    if safe == *text { return false; }
                    *text = safe;
                    true
                }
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
            if scrub(self, &mut value) { return self.text(&value.to_string()); }
        }
        self.text(text)
    }
}

#[cfg(test)]
#[test]
fn messages_hide_short_keys_and_long_prefixes_while_models_only_hide_full_keys() {
    let r = Redactor::new(["αβγδεζηθικλμνξοπρστυ", " ollama ", "aba", "", "q"]);
    assert_eq!(r.text("ollama, q, ababa, αβγδεζηθικλμνξοπρσ, αβγδεζηθικλμνξο, βγδεζηθικλμνξοπρσ"),
        "•••, •••, •••, •••, αβγδεζηθικλμνξο, βγδεζηθικλμνξοπρσ");
    assert_eq!(r.model_name("Claude (ollama, αβγδεζηθικλμνξοπρσ)"), "Claude (•••, αβγδεζηθικλμνξοπρσ)");
    assert!(!r.contains_key("αβγδεζηθικλμνξοπρσ"));
    assert!(r.contains_key("claude-ollama"));
}
