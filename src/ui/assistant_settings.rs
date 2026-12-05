use crate::assistant::{
    config::{self, Actions, Kind, Settings},
    sse::Cancel,
};
use crate::ui_types::SettingRow;
use mdshared_ui::settings::Value;
use std::time::Duration;

pub const SAVE: &str = "ai.save";
pub const MODELS: &str = "ai.fetch-models";
pub(super) const KEY_REENTRY: &str = "Re-enter this key. The saved key has no verified address.";
pub const TEST_TIMEOUT: Duration = Duration::from_secs(30);
pub const SERVICES: [Kind; 3] = [Kind::OpenAi, Kind::Anthropic, Kind::Claude];
const ACTIONS: [Actions; 3] = [Actions::Off, Actions::Ask, Actions::Auto];
const EFFORT: [&str; 5] = ["", "low", "medium", "high", "max"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check { Connection(Kind), Models }

impl Check {
    pub fn of(key: &str) -> Option<Self> {
        if key == MODELS { Some(Self::Models) }
        else { Kind::parse(key.strip_prefix("ai.test.")?).map(Self::Connection) }
    }

    pub fn starting(self) -> &'static str {
        match self {
            Self::Connection(Kind::Claude) => "Looking for Claude Code…",
            Self::Connection(_) => "Testing…",
            Self::Models => "Asking Anthropic…",
        }
    }

    pub fn run(self, form: &mut Settings, cancel: &Cancel, progress: &mut dyn FnMut(String),
        approval: Option<&mut dyn FnMut(&std::path::Path) -> bool>) -> (String, bool) {
        let valid = match self {
            Self::Connection(Kind::OpenAi) => validate_url("OpenAI-compatible", &form.openai_base_url),
            Self::Connection(Kind::Claude) => Ok(()),
            Self::Connection(Kind::Anthropic) | Self::Models => validate_url("Anthropic", &form.anthropic_base_url),
        };
        if let Err(e) = valid { return (form.redact(&e), false); }
        let (message, ok) = match self {
            Self::Models => config::refresh_models(form, cancel),
            Self::Connection(kind) => {
                // A connection test checks the model typed into this service's field.
                form.default_provider = kind;
                form.hidden_models.clear();
                if kind == Kind::Claude {
                    config::test_connection_progress(form, kind, cancel, progress, approval)
                } else {
                    config::test_connection(form, kind, cancel)
                }
            }
        };
        let message = if !ok && cancel.timed_out() { "The test timed out. Check the service and try again." } else { &message };
        (form.redact(message), ok)
    }
}

pub fn key_test(key: &str) -> Option<&'static str> {
    match key {
        "ai.openaiKey" => Some("ai.test.openai"),
        "ai.anthropicKey" => Some("ai.test.anthropic"),
        _ => None,
    }
}

pub fn for_file() -> Settings {
    Settings::load_from(&config::read_file().unwrap_or_default(), &|_| None)
}

pub fn validate(form: &Settings) -> Result<(), String> {
    validate_url("OpenAI-compatible", &form.openai_base_url)?;
    validate_url("Anthropic", &form.anthropic_base_url)
}

fn validate_url(service: &str, base: &str) -> Result<(), String> {
    if base.is_empty() { return Ok(()); }
    let valid = reqwest::Url::parse(base).ok().is_some_and(|url| {
        matches!(url.scheme(), "http" | "https") && url.has_host()
            && url.username().is_empty() && url.password().is_none()
            && url.query().is_none() && url.fragment().is_none()
    });
    if !valid {
        return Err(format!("Enter an HTTP or HTTPS API address for {service} without credentials, a query or a fragment."));
    }
    crate::assistant::http::check_url(base).map(|_| ()).map_err(|error| format!("{service} API address. {}", error.message))
}

pub fn edit(form: &mut Settings, key: &str, value: Value) -> bool {
    match (key, value) {
        ("ai.openaiBaseUrl", Value::Text(v)) => form.set_openai_base_url(&v),
        ("ai.anthropicBaseUrl", Value::Text(v)) => form.set_anthropic_base_url(&v),
        ("ai.openaiKey", Value::Text(v)) => form.set_key(Kind::OpenAi, &v),
        ("ai.anthropicKey", Value::Text(v)) => form.set_key(Kind::Anthropic, &v),
        ("ai.openaiModel", Value::Text(v)) => form.openai_model = v.trim().into(),
        ("ai.anthropicModel", Value::Text(v)) => form.anthropic_model = v.trim().into(),
        ("ai.claudeModel", Value::Text(v)) => form.claude_model = v.trim().into(),
        ("ai.claudePath", Value::Text(v)) => form.claude_path = v.trim().into(),
        ("ai.instructions", Value::Text(v)) => form.instructions = v.trim().into(),
        ("ai.prompts", Value::Text(v)) => form.prompts = v.trim().into(),
        ("ai.translateTo", Value::Text(v)) => form.translate_to = v.trim().into(),
        ("ai.claudeLocal", Value::Bool(v)) => form.claude_local = v,
        ("ai.lookups", Value::Bool(v)) => form.lookups = v,
        ("ai.visible", Value::Bool(v)) => form.hidden = !v,
        ("ai.memory", Value::Bool(v)) => form.memory = v,
        ("ai.defaultProvider", Value::Choice(i)) if i < SERVICES.len() => form.default_provider = SERVICES[i],
        ("ai.actions", Value::Choice(i)) if i < ACTIONS.len() => form.actions = ACTIONS[i],
        ("ai.effort", Value::Choice(i)) if i < EFFORT.len() => form.effort = EFFORT[i].into(),
        (k, Value::Bool(on)) if k.starts_with("ai.show-model.") => {
            let model = &k["ai.show-model.".len()..];
            form.hidden_models.retain(|old| old != model);
            if !on { form.hidden_models.push(model.into()); }
        }
        _ => return false,
    }
    true
}

fn row(kind: &str, key: &str, label: &str, desc: &str, text: &str) -> SettingRow {
    SettingRow { kind: kind.into(), key: key.into(), label: label.into(), desc: desc.into(), text: text.into(), ..Default::default() }
}

pub fn rows(s: &Settings) -> Vec<SettingRow> {
    let section = |label, desc| row("section", "", label, desc, "");
    let text = |key, label, desc, value| row("text", key, label, desc, value);
    let lines = |key, label, desc, value| row("textarea", key, label, desc, value);
    let action = |key, label, desc, btn| row("button", key, label, desc, btn);
    let password = |key, desc, value| row("password", key, "API key", desc, value);
    let toggle = |key, label, desc, on| SettingRow { on, ..row("toggle", key, label, desc, "") };
    let choice = |key, label, desc, options: &[&str], index: usize| SettingRow {
        options: options.iter().map(|o| (*o).into()).collect(), index: index as i32,
        ..row("select", key, label, desc, "")
    };
    let model_rows = |service, models: Vec<crate::assistant::anthropic::ModelInfo>, chosen: &str| {
        let mut models = models;
        if !models.iter().any(|m| m.id == chosen) {
            models.insert(0, crate::assistant::anthropic::ModelInfo { id: chosen.into(), name: chosen.into() });
        }
        let mut seen = std::collections::HashSet::new();
        models.into_iter().filter(|m| seen.insert(m.id.clone())).map(|m| {
            let id = config::hidden_key(service, &m.id);
            let label = if m.name.is_empty() { &m.id } else { &m.name };
            SettingRow { on: !s.hidden_models.contains(&id), ..row("model", &format!("ai.show-model.{id}"), label, &m.id, "") }
        }).collect::<Vec<_>>()
    };
    let note = "Uncheck models to hide them. If every model is unchecked, the default is offered.";
    let exe = if cfg!(windows) { "Path to claude.exe" } else { "Path to claude" };
    let store = format!("Stored in {}. Ctrl+Shift+U shows or hides the key.", crate::platform::keystore_name());
    let key_note = |kind, normal: &str| {
        if s.key_needs_reentry(kind) {
            KEY_REENTRY.to_owned()
        } else { normal.to_owned() }
    };
    let mut rows = vec![
        section("OpenAI-compatible service", "OpenAI, Ollama, LM Studio, OpenRouter or any service that speaks the Chat Completions API."),
        text("ai.openaiBaseUrl", "API address", "Include /v1. For Ollama use http://localhost:11434/v1. Leave blank to disable.", &s.openai_base_url),
        password("ai.openaiKey", &key_note(Kind::OpenAi, &format!("{store} Ollama needs no key.")), if s.key_needs_reentry(Kind::OpenAi) { "" } else { &s.openai_key }),
        text("ai.openaiModel", "Model", "For example, gpt-4o-mini or qwen2.5:7b on Ollama.", &s.openai_model),
        section("Anthropic", "Connect to the Messages API or a compatible gateway."),
        text("ai.anthropicBaseUrl", "API address", "https://api.anthropic.com/v1", &s.anthropic_base_url),
        password("ai.anthropicKey", &key_note(Kind::Anthropic, &store), if s.key_needs_reentry(Kind::Anthropic) { "" } else { &s.anthropic_key }),
        text("ai.anthropicModel", "Model", "For example, claude-haiku-5-5 or claude-sonnet-5-5.", &s.anthropic_model),
        section("Anthropic models in the panel’s menu", note),
        action(MODELS, "Anthropic model list", "", "Get the list from Anthropic"),
    ];
    let fallback = |v: &str, default: &'static str| if v.is_empty() { default.to_string() } else { v.to_string() };
    let anthropic = fallback(&s.anthropic_model, config::DEFAULT_ANTHROPIC_MODEL);
    rows.extend(model_rows("anthropic", config::anthropic_models(s), &anthropic));
    let claude = fallback(&s.claude_model, config::DEFAULT_CLAUDE_MODEL);
    rows.extend([
        section("Claude on this computer", "Uses the installed Claude Code app and its login. No API key is needed."),
        toggle("ai.claudeLocal", "Use Claude on this computer", "", s.claude_local),
        text("ai.claudeModel", "Model", "Any model Claude Code accepts. Down shows suggestions.", &s.claude_model),
        text("ai.claudePath", exe, "Optional. Leave blank to find Claude Code automatically.", &s.claude_path),
        action("ai.test.claude", "Claude Code connection", "", "Test"),
        section("Claude Code models in the panel’s menu", note),
    ]);
    rows.extend(model_rows("claude", config::CLAUDE_MODELS.iter().map(|(id, name)| {
        crate::assistant::anthropic::ModelInfo { id: (*id).into(), name: (*name).into() }
    }).collect(), &claude));
    rows.extend([
        section("Assistant", ""),
        choice("ai.defaultProvider", "Default service", "Used when several services are set up.", &SERVICES.map(Kind::label), SERVICES.iter().position(|k| *k == s.default_provider).unwrap_or(0)),
        lines("ai.instructions", "Instructions for the assistant", "Added to every request. Include your tone, sign-off, language and anything the assistant should know.", &s.instructions),
        choice("ai.effort", "Effort", "How long supported Claude models may think before answering.", &["Model default", "Low", "Medium", "High", "Max"], EFFORT.iter().position(|e| *e == s.effort).unwrap_or(0)),
        text("ai.translateTo", "Translate to", "Default language for translation.", &s.translate_to),
        toggle("ai.lookups", "Let the assistant look things up", "Includes mail, calendar and contacts.", s.lookups),
        choice("ai.actions", "Actions", "Sending and deleting always ask for approval.", &["Off", "Ask first", "Automatic"], ACTIONS.iter().position(|a| *a == s.actions).unwrap_or(1)),
        lines("ai.prompts", "Saved prompts", "One per line, as Name: what to ask. They appear in the assistant’s Actions menu.", &s.prompts),
        toggle("ai.visible", "Show the AI assistant", "Open it from the message menu or with Ctrl+Shift+Y.", !s.hidden),
        toggle("ai.memory", "Remember notes for later chats", "Notes are stored on this PC for the active account.", s.memory),
    ]);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::fake::{FakeServer, Reply};

    #[test]
    fn settings_explain_that_an_originless_key_needs_reentry() {
        let settings = Settings::load_from(&serde_json::json!({"assistant": {"openaiBaseUrl": "https://example.test/v1"}}),
            &|name| (name == "ai-openai-key").then(|| "synthetic-old-key".into()));
        let row = rows(&settings).into_iter().find(|row| row.key == "ai.openaiKey").unwrap();
        assert!(row.desc.contains("Re-enter") && row.desc.contains("no verified address"));
        assert!(row.text.is_empty());
    }

    #[test]
    fn settings_test_button_checks_unsaved_values_and_times_out() {
        let server = FakeServer::start(vec![
            Reply::stream(200, vec![b"data: {\"choices\":[{\"delta\":{\"content\":\"OK\"}}]}\n\ndata: [DONE]\n\n".to_vec()]),
            Reply::json(401, r#"{"error":{"message":"bad key"}}"#),
            Reply::json(200, "{}").after(500),
        ]);
        let mut form = Settings { openai_base_url: server.base.clone(), openai_model: "unsaved".into(), ..Settings::default() };
        let button = Check::Connection(Kind::OpenAi);
        assert_eq!(button.run(&mut form, &Cancel::new(), &mut |_| {}, None), ("Works (unsaved said: OK).".into(), true));
        assert_eq!(button.run(&mut form, &Cancel::new(), &mut |_| {}, None), ("401: bad key".into(), false));
        let cancel = Cancel::new().with_timeout(Duration::from_millis(250));
        assert!(button.run(&mut form, &cancel, &mut |_| {}, None).0.contains("timed out"));
        assert_eq!(server.requests().len(), 3);
        form.openai_base_url = "https://provider.invalid/v1".into();
        assert_eq!(button.run(&mut form, &Cancel::new(), &mut |_| {}, None).0, "Provider tests require a loopback address.");
    }

    #[test]
    fn settings_validate_and_persist_with_only_keystore_keys() {
        let _guard = crate::settings::TEST_FILES.lock().unwrap_or_else(|e| e.into_inner());
        let path = crate::config_dir().join("settings.json");
        let _ = std::fs::remove_file(&path);
        let mut s = Settings::default();
        for url in ["file:///test", "http://127.0.0.1/v1?secret=x", "https://user:pass@127.0.0.1/v1"] {
            edit(&mut s, "ai.openaiBaseUrl", Value::Text(url.into()));
            assert!(validate(&s).is_err());
        }
        for (key, val) in [
            ("ai.openaiBaseUrl", Value::Text(" http://127.0.0.1:9999/v1/// ".into())),
            ("ai.openaiKey", Value::Text("  test-key ".into())),
            ("ai.claudeModel", Value::Text("other-claude".into())),
            ("ai.claudePath", Value::Text("C:/test/bin/claude.exe".into())),
            ("ai.instructions", Value::Text("Use a brief sign-off.".into())),
            ("ai.defaultProvider", Value::Choice(2)),
            ("ai.actions", Value::Choice(0)),
            ("ai.show-model.claude:default", Value::Bool(false)),
        ] { assert!(edit(&mut s, key, val)); }
        validate(&s).unwrap();
        s.save().unwrap();
        assert_eq!(s, Settings::load());
        assert!(s.openai_base_url.ends_with("/v1"));
        assert!(!config::read_file().unwrap().to_string().contains("test-key"));
        let server = FakeServer::start(vec![Reply::json(200, r#"{"data":[{"id":"claude-preview","display_name":"Preview"},{"id":"other","display_name":"Other"}],"has_more":false}"#)]);
        s.anthropic_base_url = format!("{}/v1", server.base);
        s.set_key(Kind::Anthropic, "temporary-model-list-key");
        s.instructions = "This edit has not been saved.".into();
        assert_eq!(Check::Models.run(&mut s, &Cancel::new(), &mut |_| {}, None), ("1 models.".into(), true));
        s.save_model_menu().unwrap();
        let saved = Settings::load();
        assert_eq!(saved.anthropic_model_list[0].id, "claude-preview");
        assert_eq!(saved.instructions, "Use a brief sign-off.");
        assert!(saved.anthropic_key.is_empty());
        assert_eq!(server.requests()[0].path, "/v1/models?limit=100");
        std::fs::remove_file(path).unwrap();
        crate::secrets::delete(config::OPENAI_SECRET);
    }
}
