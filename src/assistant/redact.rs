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

    pub(super) const PROTOCOL_ERROR: &str =
        "A configured API key matches a provider protocol token. Replace the key in Settings.";

    fn protocol_value(field: &str, value: &serde_json::Value) -> bool {
        let Some(value) = value.as_str() else { return false };
        match field {
            "role" => matches!(value, "system" | "developer" | "user" | "assistant" | "tool" | "function"),
            "type" => matches!(value, "text" | "function" | "thinking" | "redacted_thinking" | "tool_use" | "tool_result"
                | "object" | "array" | "string" | "integer" | "number" | "boolean" | "null"),
            "protocolVersion" => true,
            "name" => value == super::bridge::NAME || super::tools::find(value).is_some(),
            _ => false,
        }
    }

    fn is_key(&self, text: &str) -> bool { self.keys.iter().any(|key| key == text) }

    pub(super) fn check_protocol(&self, value: &serde_json::Value) -> Result<(), super::error::ProviderError> {
        if self.keys.is_empty() || !self.protocol_collision(value, true) { return Ok(()); }
        Err(super::error::ProviderError::new(Self::PROTOCOL_ERROR))
    }

    fn protocol_collision(&self, value: &serde_json::Value, embedded_json: bool) -> bool {
        use serde_json::Value;
        match value {
            Value::Object(fields) => fields.iter().any(|(field, value)| {
                self.is_key(field) || self.keys.iter().any(|key| key.len() >= MIN_PREFIX && field.contains(key))
                    || (Self::protocol_value(field, value) && value.as_str().is_some_and(|v| self.is_key(v)))
                    || self.protocol_collision(value, embedded_json)
            }),
            Value::Array(values) => values.iter().any(|value| self.protocol_collision(value, embedded_json)),
            Value::String(text) if embedded_json && text.trim_start().starts_with(['{', '[']) => {
                serde_json::from_str(text).is_ok_and(|nested| self.protocol_collision(&nested, false))
            }
            _ => false,
        }
    }

    pub(super) fn contains_in_json(&self, value: &serde_json::Value) -> bool {
        use serde_json::Value;
        match value {
            Value::Object(fields) => fields.iter().any(|(key, value)| self.contains_key(key) || self.contains_in_json(value)),
            Value::Array(values) => values.iter().any(|value| self.contains_in_json(value)),
            Value::String(text) => self.contains_key(text) || (text.trim_start().starts_with(['{', '['])
                && serde_json::from_str(text).is_ok_and(|nested| self.contains_in_json(&nested))),
            _ => false,
        }
    }

    pub(super) fn outgoing_body(&self, body: &mut serde_json::Value) -> bool {
        !self.keys.is_empty() && self.scrub_value(body, &|_| false, true, true)
    }

    pub(super) fn scrub(&self, value: &mut serde_json::Value, secret_field: &impl Fn(&str) -> bool, embedded_json: bool) -> bool {
        self.scrub_value(value, secret_field, embedded_json, false)
    }

    fn scrub_value(&self, value: &mut serde_json::Value, secret_field: &impl Fn(&str) -> bool, embedded_json: bool, protect_protocol: bool) -> bool {
        use serde_json::Value;
        match value {
            Value::String(text) => {
                if embedded_json && text.trim_start().starts_with(['{', '[']) {
                    if let Ok(mut nested) = serde_json::from_str(text) {
                        if self.scrub_value(&mut nested, secret_field, false, false) {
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
                self.scrub_value(value, secret_field, embedded_json, protect_protocol) || changed
            }),
            Value::Object(fields) => {
                let before = fields.len();
                fields.retain(|name, _| !secret_field(name));
                let dropped = fields.len() != before;
                fields.iter_mut().fold(dropped, |changed, (field, value)| {
                    (!(protect_protocol && Self::protocol_value(field, value))
                        && self.scrub_value(value, secret_field, embedded_json, protect_protocol && field != "input")) || changed
                })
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
                    let before = map.len();
                    map.retain(|key, _| !redactor.contains_key(key));
                    let dropped = map.len() != before;
                    map.values_mut().fold(dropped, |changed, value| scrub(redactor, value) || changed)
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

#[cfg(test)]
#[test]
fn request_redaction_preserves_protocol_tokens_and_field_names() {
    use serde_json::json;
    let redactor = Redactor::new(["i", "sensitive-material"]);
    let mut body = json!({"max_tokens":25, "messages":[
        {"role":"assistant", "content":[{"type":"thinking", "thinking":"Keep i"},
            {"type":"text", "text":"sensitive-material"}]}
    ]});
    redactor.check_protocol(&body).unwrap();
    assert!(redactor.outgoing_body(&mut body));
    assert_eq!(body["max_tokens"], 25);
    assert_eq!(body["messages"][0]["content"][0]["type"], "thinking");
    assert_eq!(body["messages"][0]["content"][0]["thinking"], "Keep [redacted key]");
    assert_eq!(body["messages"][0]["content"][1]["text"], "[redacted key]");
    let nested = json!({"arguments": "{\"sensitive-material\": true}"});
    assert!(redactor.check_protocol(&nested).is_err());
}
