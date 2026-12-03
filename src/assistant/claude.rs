//! Claude Code's local provider (3.5). There is no Node helper or separate bridge installation.
use super::agent::Sink;
use super::bridge::{self, Server};
use super::claude_process::Process;
#[cfg(not(test))]
use super::claude_process::hidden;
use super::config::{Provider, Settings};
use super::history::{AssistantTurn, ChatOutcome, Entry, Raw};
use super::tools::{self, Ctx, Outcome};
use super::{Cancel, ProviderError, ToolCall};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{atomic::Ordering, mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(25);
const NOT_FOUND: &str = "Claude Code wasn't found. Set its executable path in the assistant settings.";

fn io_error(e: io::Error) -> ProviderError { ProviderError::new(format!("Could not run Claude Code: {e}")) }

fn find(path: &str) -> Result<PathBuf, ProviderError> {
    let explicit = Path::new(path.trim());
    #[cfg(test)]
    {
        // Unit tests may pass only our temporary CLI fixtures. A default or empty path
        // must never fall through to the account's real Claude Code installation.
        let allowed = explicit.parent().is_some_and(|dir| {
            dir.parent() == Some(std::env::temp_dir().as_path())
                && dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("mdmail-claude-"))
        });
        if !allowed { return Err(ProviderError::new(NOT_FOUND)); }
    }
    if explicit.is_file() { return explicit.canonicalize().map_err(io_error); }
    discover()
}

#[cfg(test)]
fn discover() -> Result<PathBuf, ProviderError> { Err(ProviderError::new(NOT_FOUND)) }

#[cfg(not(test))]
fn discover() -> Result<PathBuf, ProviderError> {
    let locator = if cfg!(windows) { "where.exe" } else { "which" };
    let mut command = Command::new(locator);
    if let Ok(out) = hidden(&mut command).arg("claude").output() {
        let stdout = String::from_utf8_lossy(&out.stdout);
        let candidates: Vec<_> = stdout.lines().map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from).filter(|p| p.is_file()).collect();
        let exe = candidates.iter().find(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")));
        if let Some(path) = exe.or_else(|| candidates.first()) { return path.canonicalize().map_err(io_error); }
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let name = if cfg!(windows) { "claude.exe" } else { "claude" };
    if let Some(path) = home.map(|p| PathBuf::from(p).join(".local").join("bin").join(name)).filter(|p| p.is_file()) {
        return path.canonicalize().map_err(io_error);
    }
    Err(ProviderError::new(NOT_FOUND))
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> io::Result<Self> {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        #[cfg(not(unix))]
        builder.recursive(false);
        for _ in 0..4 {
            let mut random = [0u8; 16];
            getrandom::getrandom(&mut random).map_err(|_| io::Error::other("Could not create a private temporary folder."))?;
            let key: String = random.iter().map(|b| format!("{b:02x}")).collect();
            let path = std::env::temp_dir().join(format!("mdmail-claude-{key}"));
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("Could not create a private temporary folder."))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

#[cfg(test)]
pub(super) struct TestScratch(Scratch);

#[cfg(test)]
impl TestScratch {
    pub fn new() -> Self { Self(Scratch::new().unwrap()) }
    pub fn path(&self) -> &Path { &self.0.0 }

    pub fn fake_cli(&self) -> PathBuf {
        #[cfg(windows)]
        let (file, script) = ("claude.cmd", r#"@echo off
if "%~1"=="--version" (
  echo test-cli 1.0
  exit /b 0
)
for %%A in (%*) do if "%%~A"=="--resume" goto resume
set "MDMAIL_TEST_STDIN=%~dp0stdin.txt"
powershell.exe -NoProfile -NonInteractive -Command "[IO.File]::WriteAllText($env:MDMAIL_TEST_STDIN, [Console]::In.ReadToEnd())"
type "%~dp0ok.jsonl"
exit /b 0
:resume
set "MDMAIL_TEST_STDIN=%~dp0resume.txt"
powershell.exe -NoProfile -NonInteractive -Command "[IO.File]::WriteAllText($env:MDMAIL_TEST_STDIN, [Console]::In.ReadToEnd())"
type "%~dp0fail.jsonl"
exit /b 1
"#);
        #[cfg(unix)]
        let (file, script) = ("claude", r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "test-cli 1.0"
  exit 0
fi
dir="$(dirname "$0")"
for arg do
  if [ "$arg" = "--resume" ]; then
    cat > "$dir/resume.txt"
    cat "$dir/fail.jsonl"
    exit 1
  fi
done
cat > "$dir/stdin.txt"
cat "$dir/ok.jsonl"
"#);
        let path = self.path().join(file);
        #[cfg(windows)]
        let script = script.replace('\n', "\r\n");
        fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        path
    }
}

fn base_command(path: &Path, scratch: &Scratch) -> io::Result<Command> {
    let cwd = scratch.0.join("cwd");
    fs::create_dir_all(&cwd)?;
    let mut c = Command::new(path);
    c.current_dir(cwd);
    // This provider uses the CLI's login. Do not pass an inherited API key, a gateway override,
    // or the surrounding agent's Claude session marker through to the child.
    for key in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_BASE_URL",
        "CLAUDE_CODE_OAUTH_TOKEN", "CLAUDE_CODE_USE_BEDROCK", "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY", "CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT"] {
        c.env_remove(key);
    }
    Ok(c)
}

pub fn ping(settings: &Settings, cancel: &Cancel) -> Result<(String, PathBuf), ProviderError> {
    if cancel.is_cancelled() { return Err(ProviderError::aborted()); }
    let path = find(&settings.claude_path)?;
    let version = ping_path(&path, cancel)?;
    Ok((version, path))
}

fn ping_path(path: &Path, cancel: &Cancel) -> Result<String, ProviderError> {
    let scratch = Scratch::new().map_err(io_error)?;
    let mut cmd = base_command(path, &scratch).map_err(io_error)?;
    cmd.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut process = Process::start(&mut cmd).map_err(io_error)?;
    let stdout = tail(process.child.stdout.take().ok_or_else(|| ProviderError::new("Claude Code stdout was not available."))?, 4000)?;
    let stderr = tail(process.child.stderr.take().ok_or_else(|| ProviderError::new("Claude Code stderr was not available."))?, 4000)?;
    let started = Instant::now();
    let status = loop {
        if cancel.is_cancelled() { return Err(ProviderError::aborted()); }
        if started.elapsed() >= Duration::from_secs(30) { return Err(ProviderError::new("Claude Code did not report its version within 30 seconds.")); }
        if let Some(status) = process.status().map_err(io_error)? { break status; }
        std::thread::sleep(POLL);
    };
    // Process exit closes its stdout. Joining here is bounded by the child tree's lifetime.
    drop(process);
    let version = stdout.finish();
    let stderr = stderr.finish();
    if !status.success() || version.trim().is_empty() {
        return Err(ProviderError::new(if stderr.trim().is_empty() { "Claude Code did not report its version.".into() } else { stderr }));
    }
    Ok(version.trim().to_owned())
}

fn transcript(history: &[Entry]) -> String {
    let mut out = vec![];
    // A provider reply or a tool result must not be able to close the transcript wrapper.
    let tag = regex::Regex::new(r"(?i)<(\s*)/(\s*)(user|assistant|tool_result)\b").expect("static transcript tag");
    let safe = |text: &str| tag.replace_all(text, "<${1}\\/${2}${3}").into_owned();
    for entry in history {
        match entry {
            Entry::User { text } => out.push(format!("<user>\n{}\n</user>", safe(text))),
            Entry::Assistant(a) => out.push(format!("<assistant>\n{}\n</assistant>", safe(&a.text))),
            Entry::Tool { results } => out.extend(results.iter().map(|r| {
                let name = r.name.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;");
                let text: String = r.content.chars().take(4000).collect();
                format!("<tool_result name=\"{name}\">\n{}\n</tool_result>", safe(&text))
            })),
        }
    }
    out.join("\n\n")
}

fn prompt(history: &[Entry], use_resume: bool) -> Result<(String, Option<String>), ProviderError> {
    let Some((Entry::User { text }, earlier)) = history.split_last() else {
        return Err(ProviderError::new("Claude Code needs a user message."));
    };
    if use_resume {
        if let Some(Entry::Assistant(AssistantTurn { raw: Raw::Claude { session: Some(session) }, .. })) = earlier.last() {
            if !session.is_empty() {
                return Ok((text.clone(), Some(session.clone())));
            }
        }
    }
    if earlier.is_empty() { return Ok((text.clone(), None)); }
    Ok((format!("Earlier in this conversation:\n\n{}\n\nThe user now says:\n{text}", transcript(earlier)), None))
}

struct ChildTail {
    bytes: Arc<Mutex<VecDeque<u8>>>,
    thread: std::thread::JoinHandle<()>,
}

impl ChildTail {
    fn contents(&self) -> String {
        let mut bytes = self.bytes.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(bytes.make_contiguous()).into_owned()
    }

    fn finish(self) -> String {
        // The child tree is gone at this point, but an unexpected inherited handle must
        // not keep a version check waiting indefinitely.
        let until = Instant::now() + Duration::from_millis(150);
        while !self.thread.is_finished() && Instant::now() < until { std::thread::sleep(POLL); }
        self.contents()
    }
}

fn append_tail(tail: &mut VecDeque<u8>, bytes: &[u8], limit: usize) {
    tail.extend(bytes);
    let excess = tail.len().saturating_sub(limit);
    tail.drain(..excess);
}

fn tail(mut input: impl Read + Send + 'static, limit: usize) -> Result<ChildTail, ProviderError> {
    let bytes = Arc::new(Mutex::new(VecDeque::new()));
    let output = bytes.clone();
    let thread = std::thread::Builder::new().name("assistant-claude-tail".into()).spawn(move || {
        let mut buffer = [0; 4096];
        while let Ok(n) = input.read(&mut buffer) {
            if n == 0 { break; }
            append_tail(&mut output.lock().unwrap_or_else(|e| e.into_inner()), &buffer[..n], limit);
        }
    }).map_err(io_error)?;
    Ok(ChildTail { bytes, thread })
}

#[derive(Default)]
struct Stream {
    text: String,
    session: Option<String>,
    result: Option<Value>,
    turns: usize,
    next_segment: bool,
    other: VecDeque<u8>,
}

impl Stream {
    fn line(&mut self, line: &str, sink: &mut dyn Sink) -> Result<(), ProviderError> {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            append_tail(&mut self.other, line.as_bytes(), 4000);
            return Ok(());
        };
        if self.session.is_none() {
            self.session = value["session_id"].as_str().map(str::to_owned);
        }
        match value["type"].as_str() {
            Some("stream_event") => {
                let event = &value["event"];
                match event["type"].as_str() {
                    Some("message_start") => {
                        if self.turns > 0 {
                            self.next_segment = !self.text.is_empty();
                            sink.turn_start();
                        }
                        self.turns += 1;
                    }
                    Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                        let text = event["delta"]["text"].as_str().unwrap_or_default();
                        if text.is_empty() { return Ok(()); }
                        if self.text.len().saturating_add(text.len()) > super::sse::MAX_EVENT { return Err(super::sse::too_large()); }
                        if self.next_segment { self.text.push_str("\n\n"); self.next_segment = false; }
                        self.text.push_str(text);
                        sink.text(text);
                    }
                    _ => {}
                }
            }
            Some("result") => self.result = Some(value),
            _ => {}
        }
        Ok(())
    }

    fn finish(mut self, status: Option<std::process::ExitStatus>, stderr: &str, sink: &mut dyn Sink) -> Result<ChatOutcome, ProviderError> {
        let mut diagnostics = String::from_utf8_lossy(self.other.make_contiguous()).into_owned();
        diagnostics.push_str(stderr);
        let tail: String = diagnostics.chars().rev().take(1500).collect::<Vec<_>>().into_iter().rev().collect();
        let result = self.result.ok_or_else(|| {
            let code = status.and_then(|s| s.code()).map_or_else(|| "unknown".into(), |c| c.to_string());
            let detail = if tail.trim().is_empty() { String::new() } else { format!(": {}", tail.trim()) };
            ProviderError::new(format!("Claude Code exited with code {code} without a result{detail}"))
        })?;
        let subtype = result["subtype"].as_str().unwrap_or_default();
        let failed = result["is_error"] == true || subtype != "success";
        let message = result["result"].as_str().unwrap_or_default();
        if self.text.is_empty() {
            if failed {
                let errors = result["errors"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("\n");
                let reason = [message, &errors, subtype, tail.trim(), "Claude Code reported an error."].into_iter().find(|r| !r.is_empty()).unwrap();
                return Err(ProviderError::new(reason));
            }
            self.text = message.to_owned();
            if !self.text.is_empty() { sink.text(&self.text); }
        }
        Ok(ChatOutcome { turn: AssistantTurn { text: self.text, tool_calls: vec![], raw: Raw::Claude { session: self.session } },
            stop_reason: (!subtype.is_empty()).then(|| subtype.into()) })
    }
}

fn command(path: &Path, scratch: &Scratch, system: &str, model: &str, effort: &str, session: Option<&str>, server: Option<&Server>) -> Result<Command, ProviderError> {
    let mut cmd = base_command(path, scratch).map_err(io_error)?;
    let system_file = scratch.0.join("system.txt");
    fs::write(&system_file, system).map_err(io_error)?;
    cmd.args(["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages",
        "--system-prompt-file"]).arg(system_file)
        .args(["--tools", "", "--setting-sources", "", "--disable-slash-commands", "--strict-mcp-config"]);
    if !model.is_empty() && model != "default" { cmd.args(["--model", model]); }
    if ["low", "medium", "high", "xhigh", "max"].contains(&effort) { cmd.args(["--effort", effort]); }
    if let Some(session) = session { cmd.args(["--resume", session]); }
    if let Some(server) = server {
        let config_file = scratch.0.join("mcp.json");
        let config = json!({"mcpServers": {(bridge::NAME): {"type": "stdio",
            "command": std::env::current_exe().map_err(io_error)?,
            "args": ["--ai-mcp-bridge", server.port.to_string(), server.token]}}});
        fs::write(&config_file, config.to_string()).map_err(io_error)?;
        cmd.arg("--mcp-config").arg(config_file).args(["--allowedTools", "mcp__mdmail"]);
    }
    cmd.env("MCP_TOOL_TIMEOUT", "3600000").env("MCP_TIMEOUT", "60000");
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    Ok(cmd)
}

fn run_child(cmd: &mut Command, prompt: String, server: Option<&Server>, cancel: &Cancel,
    steps: mpsc::Receiver<(ToolCall, Outcome)>, sink: &mut dyn Sink) -> Result<ChatOutcome, ProviderError> {
    if cancel.is_cancelled() { return Err(ProviderError::aborted()); }
    let mut process = Process::start(cmd).map_err(io_error)?;
    let pipe_error = || ProviderError::new("Could not open Claude Code's input and output.");
    let mut stdin = process.child.stdin.take().ok_or_else(pipe_error)?;
    let stderr = tail(process.child.stderr.take().ok_or_else(pipe_error)?, 4000)?;
    let mut stdout = BufReader::new(process.child.stdout.take().ok_or_else(pipe_error)?);
    let (tx, rx) = mpsc::sync_channel(32);
    std::thread::Builder::new().name("assistant-claude-out".into()).spawn(move || {
        let mut line = String::new();
        loop {
            match bridge::read_line(&mut stdout, &mut line) {
                Ok(true) => if tx.send(Ok(std::mem::take(&mut line))).is_err() { break; },
                Ok(false) => break,
                Err(e) => { let _ = tx.send(Err(e)); break; }
            }
        }
    }).map_err(io_error)?;
    std::thread::Builder::new().name("assistant-claude-in".into()).spawn(move || {
        let _ = stdin.write_all(prompt.as_bytes());
    }).map_err(io_error)?;
    let mut parsed = Stream::default();
    let mut last = Instant::now();
    let mut result_at = None;
    let mut status = None;
    let mut output_closed = false;
    loop {
        if cancel.is_cancelled() { return Err(ProviderError::aborted()); }
        for (call, o) in steps.try_iter() {
            sink.step(&call, &o);
            last = Instant::now();
        }
        if status.is_none() { status = process.status().map_err(io_error)?; }
        if (output_closed && status.is_some())
            || result_at.is_some_and(|at: Instant| at.elapsed() >= Duration::from_secs(2)) { break; }
        let active_tool = server.is_some_and(|s| s.busy.load(Ordering::Acquire));
        if active_tool { last = Instant::now(); }
        if last.elapsed() >= super::sse::IDLE { return Err(super::sse::idle_error(super::sse::IDLE)); }
        if output_closed { std::thread::sleep(POLL); continue; }
        match rx.recv_timeout(POLL) {
            Ok(Ok(line)) => {
                last = Instant::now();
                parsed.line(&line, sink)?;
                if parsed.result.is_some() && result_at.is_none() { result_at = Some(last); }
            }
            Ok(Err(e)) => return Err(io_error(e)),
            Err(mpsc::RecvTimeoutError::Disconnected) => output_closed = true,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    drop(process);
    let stderr = stderr.finish();
    parsed.finish(status, &stderr, sink)
}

struct Observed<'a> { sink: &'a mut dyn Sink, text: bool }

impl Sink for Observed<'_> {
    fn turn_start(&mut self) { self.sink.turn_start(); }
    fn text(&mut self, text: &str) { self.text |= !text.is_empty(); self.sink.text(text); }
    fn step(&mut self, call: &ToolCall, result: &Outcome) { self.sink.step(call, result); }
}

fn run_with_path(path: &Path, settings: &Settings, provider: &Provider, system: &str, history: &[Entry],
    tools_ctx: Option<&Ctx>, cancel: &Cancel, sink: &mut dyn Sink) -> Result<ChatOutcome, ProviderError> {
    let (mut text, mut resume) = prompt(history, true)?;
    let defs = tools_ctx.map(|ctx| tools::tools_for(&ctx.settings)).unwrap_or_default();
    loop {
        if cancel.is_cancelled() { return Err(ProviderError::aborted()); }
        let scratch = Scratch::new().map_err(io_error)?;
        let (tx, rx) = mpsc::channel();
        let server = match tools_ctx.filter(|_| !defs.is_empty()) {
            Some(ctx) => Some(Server::start(ctx, &defs, tx).map_err(io_error)?),
            None => None,
        };
        let mut cmd = command(path, &scratch, system, &provider.model, &settings.effort, resume.as_deref(), server.as_ref())?;
        let mut observed = Observed { sink, text: false };
        let result = run_child(&mut cmd, text, server.as_ref(), cancel, rx, &mut observed);
        let used_tool = server.as_ref().map(|s| s.used_tool.clone());
        let result = result.map_err(|mut e| {
            if let Some(server) = &server { e.message = e.message.replace(&server.token, "[redacted]"); }
            e
        });
        drop(server);
        let may_replay = !observed.text && !used_tool.is_some_and(|s| s.load(Ordering::Acquire));
        if result.as_ref().err().is_some_and(|e| {
            let msg = e.message.to_ascii_lowercase();
            !e.is_aborted() && ["session", "conversation", "resume"].iter().any(|word| msg.contains(word))
        }) && resume.is_some() && may_replay {
            (text, resume) = prompt(history, false)?;
            continue;
        }
        return result;
    }
}

pub fn run(settings: &Settings, provider: &Provider, system: &str, history: &[Entry],
    ctx: Option<&Ctx>, cancel: &Cancel, sink: &mut dyn Sink) -> Result<ChatOutcome, ProviderError> {
    if cancel.is_cancelled() { return Err(ProviderError::aborted()); }
    let path = find(&settings.claude_path)?;
    run_with_path(&path, settings, provider, system, history, ctx, cancel, sink)
}

pub fn complete(settings: &Settings, provider: &Provider, system: &str, history: &[Entry],
    cancel: &Cancel, on_text: &mut dyn FnMut(&str)) -> Result<ChatOutcome, ProviderError> {
    struct TextOnly<'a>(&'a mut dyn FnMut(&str));
    impl Sink for TextOnly<'_> {
        fn text(&mut self, text: &str) { (self.0)(text); }
        fn step(&mut self, _: &ToolCall, _: &Outcome) {}
    }
    run(settings, provider, system, history, None, cancel, &mut TextOnly(on_text))
}
