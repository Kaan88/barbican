//! The neutral history (spec 3.0). Every provider reads and writes these entries, so a
//! conversation can switch provider mid-way:
//!
//! ```text
//! { role: "user", text }
//! { role: "assistant", text, toolCalls: [{ id, name, args }], raw }
//! { role: "tool", results: [{ id, name, content, isError }] }
//! ```
//!
//! `raw` keeps what a provider needs to replay its own turn (Anthropic's content blocks, thinking
//! blocks and signatures included, which the API wants back unchanged).
use super::redact::Redactor;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    User { text: String },
    Assistant(AssistantTurn),
    Tool { results: Vec<ToolResult> },
}

/// One model turn: the visible text, the tool calls it asked for, and the provider's raw form.
#[derive(Clone, Debug, PartialEq)]
pub struct AssistantTurn {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub raw: Raw,
}

/// `raw.provider` and what comes with it.
#[derive(Clone, Debug, PartialEq)]
pub enum Raw {
    /// `{provider: "anthropic", content}`: the content blocks as the API sent them.
    Anthropic { content: Vec<Value> },
    /// `{provider: "openai"}`
    OpenAi,
    /// `{provider: "claude", claudeSession}`: Claude on this computer.
    Claude { session: Option<String> },
    /// `{provider: "local"}`: written by the agent loop itself (the step-limit message).
    Local,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// The parsed arguments (`{}` when the service sent none, or sent JSON that did not parse).
    pub args: Value,
    /// The arguments were not valid JSON; the agent loop answers the call with an error.
    pub invalid: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    pub id: String,
    pub name: String,
    pub content: String,
    pub is_error: bool,
}

/// One model turn and why it ended (`finish_reason` or `stop_reason`).
#[derive(Clone, Debug, PartialEq)]
pub struct ChatOutcome {
    pub turn: AssistantTurn,
    pub stop_reason: Option<String>,
}

/// A tool offered to the model: `{ name, description, parameters }` with a JSON Schema.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

impl Entry {
    pub(super) fn check_numeric(&self, redactor: &Redactor) -> Result<(), super::ProviderError> {
        if !redactor.has_keys() { return Ok(()); }
        let check_text = |text: &str| redactor.check_numeric(&Value::String(text.into()));
        match self {
            Self::User { text } => check_text(text)?,
            Self::Assistant(turn) => {
                check_text(&turn.text)?;
                for call in &turn.tool_calls { redactor.check_numeric(&call.args)?; }
                if let Raw::Anthropic { content } = &turn.raw {
                    for block in content { redactor.check_numeric(block)?; }
                }
            }
            Self::Tool { results } => {
                for result in results { check_text(&result.content)?; }
            }
        }
        Ok(())
    }

    pub(super) fn redact(&mut self, redactor: &Redactor) {
        match self {
            Self::User { text } => *text = redactor.scrub_text(text),
            Self::Assistant(turn) => {
                turn.text = redactor.scrub_text(&turn.text);
                for call in &mut turn.tool_calls {
                    redact_tool_identity(redactor, &mut call.id, &mut call.name);
                    redactor.scrub(&mut call.args, &|_| false, true);
                }
                match &mut turn.raw {
                    Raw::Anthropic { content } => content.retain_mut(|block| {
                        if matches!(block["type"].as_str(), Some("thinking" | "redacted_thinking")) {
                            // A signed provider block cannot be replayed after modification.
                            !redactor.outgoing_body(&mut block.clone())
                        } else {
                            redactor.outgoing_body(block);
                            true
                        }
                    }),
                    Raw::Claude { session } if session.as_ref().is_some_and(|id| redactor.contains_key(id)) => *session = None,
                    _ => {}
                }
            }
            Self::Tool { results } => {
                for result in results {
                    redact_tool_identity(redactor, &mut result.id, &mut result.name);
                    result.content = redactor.scrub_text(&result.content);
                }
            }
        }
    }

    pub(super) fn redacted(mut self, redactor: &Redactor) -> Self {
        self.redact(redactor);
        self
    }
}

fn redact_tool_identity(redactor: &Redactor, id: &mut String, name: &mut String) {
    *id = redactor.outgoing(id);
    if super::tools::find(name).is_none() { *name = redactor.outgoing(name); }
}
