//! Long-lived duplex `claude` child: spawn, write, interpret output, stop.
//!
//! A pump reads Claude's stdout into whole lines; the agent loop pulls them
//! with [`ClaudeDuplex::next_line`] and turns each into a [`ClaudeLine`].

use std::path::PathBuf;
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::mpsc;

use super::ask_user::{
    self, ASK_USER_QUESTION, PermissionDecision, decision_from_cancelled, encode_control_response,
    parse_control_permission,
};
use super::map::claude_line_to_updates;
use super::protocol::ProtocolMsg;
use super::spawn::build_claude_command;
use super::tasks::RunningTasks;
use crate::pump;

/// Session id held until a fresh process reports its native id.
const UNBOUND_SESSION: &str = "pending-claude";

/// How long an interrupted turn may take to reach its `result`.
pub(crate) const INTERRUPT_WAIT: Duration = Duration::from_millis(1500);
/// How long Claude may take to exit after SIGTERM before SIGKILL. With
/// [`INTERRUPT_WAIT`] this stays below the host's cancel grace (3 s).
pub(crate) const TERM_WAIT: Duration = Duration::from_millis(500);

/// Arguments used when spawning an inner Claude process.
#[derive(Debug, Clone)]
pub struct ClaudeSpawnArgs {
    pub cwd: PathBuf,
    pub resume: Option<String>,
    pub model: Option<String>,
    /// Effort level for `--effort`. `None` omits the flag.
    pub effort: Option<String>,
    pub bypass_permissions: bool,
}

/// Factory for Claude child processes. Production uses the real CLI; tests
/// inject a scripted peer and can count spawns.
pub type ClaudeSpawnFactory = Arc<dyn Fn(&ClaudeSpawnArgs) -> Command + Send + Sync>;

/// Default factory: login-shell wrap of official `claude` (or `DUCKCHAT_CLAUDE_BIN`).
pub fn default_spawn_factory() -> ClaudeSpawnFactory {
    Arc::new(|args: &ClaudeSpawnArgs| {
        build_claude_command(
            &args.cwd,
            args.resume.as_deref(),
            args.model.as_deref(),
            args.effort.as_deref(),
            args.bypass_permissions,
        )
    })
}

/// A counting factory wrapping an inner factory (tests).
#[cfg(test)]
pub fn counting_factory(
    inner: ClaudeSpawnFactory,
    counter: Arc<AtomicUsize>,
) -> ClaudeSpawnFactory {
    Arc::new(move |args: &ClaudeSpawnArgs| {
        counter.fetch_add(1, Ordering::SeqCst);
        inner(args)
    })
}

/// One duplex-hot Claude Code process.
pub struct ClaudeDuplex {
    child: Child,
    stdin: ChildStdin,
    /// Whole stdout lines from the pump; closes when Claude's stdout ends.
    lines: mpsc::UnboundedReceiver<String>,
    /// Claude Code native session id (ACP sessionId).
    pub session_id: String,
    /// Tasks this process started that have not reported a final state.
    tasks: RunningTasks,
}

/// What one Claude stdout line means to the agent loop.
pub enum ClaudeLine {
    /// Output of the main agent's turn: text, thinking, tool calls, usage.
    TurnOutput(Vec<Value>),
    /// Anything else: task lines, system lines, and subagent output (whose
    /// update list is empty).
    Background(Vec<Value>),
    /// An AskUserQuestion control request waiting for a decision.
    Question {
        request_id: String,
        tool_input: Value,
    },
    /// The `result` that ends Claude's current turn.
    Result(Result<(), DuplexError>),
}

#[derive(Debug)]
pub enum DuplexError {
    Spawn(String),
    Process(String),
    Protocol(String),
    SessionNotFound(String),
}

impl DuplexError {
    #[cfg(test)]
    pub fn is_session_not_found(&self) -> bool {
        matches!(self, DuplexError::SessionNotFound(_))
    }
}

impl std::fmt::Display for DuplexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DuplexError::Spawn(m)
            | DuplexError::Process(m)
            | DuplexError::Protocol(m)
            | DuplexError::SessionNotFound(m) => write!(f, "{m}"),
        }
    }
}

impl ClaudeDuplex {
    /// Spawn Claude and start pumping its stdout. Live `claude` only emits a
    /// session id after user content, so the caller writes the first prompt
    /// right away; a resume miss surfaces as an error `result`.
    pub fn spawn(
        factory: &ClaudeSpawnFactory,
        args: &ClaudeSpawnArgs,
    ) -> Result<Self, DuplexError> {
        let mut child = factory(args)
            .spawn()
            .map_err(|e| DuplexError::Spawn(format!("failed to spawn claude: {e}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| DuplexError::Process("no stdin on claude subprocess".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| DuplexError::Process("no stdout on claude subprocess".into()))?;

        Ok(Self {
            child,
            stdin,
            lines: pump::lines(stdout),
            // Prefer the requested resume id until the stream reports a native id.
            session_id: args
                .resume
                .clone()
                .unwrap_or_else(|| UNBOUND_SESSION.into()),
            tasks: RunningTasks::default(),
        })
    }

    /// Whether Claude has reported (or was resumed with) a native session id.
    pub fn has_native_id(&self) -> bool {
        self.session_id != UNBOUND_SESSION
    }

    /// Write one user message to Claude.
    pub async fn write_user(&mut self, content: Vec<Value>) -> Result<(), DuplexError> {
        self.write_claude_line(&json!({
            "type": "user",
            "message": { "role": "user", "content": content },
        }))
        .await
    }

    /// Next whole stdout line; `None` once Claude's stdout has ended.
    /// Cancel-safe, so it can sit in a `select!`.
    pub async fn next_line(&mut self) -> Option<String> {
        self.lines.recv().await
    }

    /// Interpret one stdout line. Ordinary tool permissions are allowed here
    /// without host UI; AskUserQuestion is handed to the caller.
    pub async fn interpret(&mut self, line: &str) -> Result<Option<ClaudeLine>, DuplexError> {
        // Prefer raw Value so control requests are not dropped by typed parse.
        let Ok(raw) = serde_json::from_str::<Value>(line) else {
            return Ok(None);
        };

        if let Some((request_id, tool_name, tool_input)) = parse_control_permission(&raw) {
            if tool_name == ASK_USER_QUESTION {
                // Host chips own the UI — do not emit tool_call Activity chrome.
                return Ok(Some(ClaudeLine::Question {
                    request_id,
                    tool_input,
                }));
            }
            // Ordinary tools: never park on host UI (bypass path).
            self.answer(&request_id, &ask_user::auto_allow_ordinary_tool())
                .await?;
            return Ok(None);
        }

        let Ok(msg) = serde_json::from_value::<ProtocolMsg>(raw) else {
            return Ok(None);
        };

        if let Some(sid) = msg.session_id() {
            self.session_id = sid.to_string();
        }

        if msg.is_error_result() {
            let err = msg
                .error_message()
                .unwrap_or_else(|| "claude result error".into());
            let err = if looks_like_missing_session(&err) {
                DuplexError::SessionNotFound(err)
            } else {
                DuplexError::Process(err)
            };
            return Ok(Some(ClaudeLine::Result(Err(err))));
        }
        if msg.is_result() {
            return Ok(Some(ClaudeLine::Result(Ok(()))));
        }

        self.tasks.observe(&msg);
        let updates = claude_line_to_updates(&msg, &self.session_id);
        Ok(Some(if msg.is_turn_output() {
            ClaudeLine::TurnOutput(updates)
        } else {
            ClaudeLine::Background(updates)
        }))
    }

    /// Complete a control request with `decision`.
    pub async fn answer(
        &mut self,
        request_id: &str,
        decision: &PermissionDecision,
    ) -> Result<(), DuplexError> {
        self.write_claude_line(&encode_control_response(request_id, decision))
            .await
    }

    /// Test helper: write one user message and stream updates until `result`,
    /// allowing every tool (no parent AskUserQuestion bridge).
    #[cfg(test)]
    pub async fn prompt(
        &mut self,
        content: Vec<Value>,
        on_update: &mut (dyn FnMut(Value) + Send),
    ) -> Result<(), DuplexError> {
        self.write_user(content).await?;
        while let Some(line) = self.next_line().await {
            match self.interpret(&line).await? {
                Some(ClaudeLine::TurnOutput(updates) | ClaudeLine::Background(updates)) => {
                    updates.into_iter().for_each(&mut *on_update)
                }
                Some(ClaudeLine::Question { request_id, .. }) => {
                    self.answer(&request_id, &ask_user::auto_allow_ordinary_tool())
                        .await?;
                }
                Some(ClaudeLine::Result(outcome)) => return outcome,
                None => {}
            }
        }
        Err(DuplexError::Process(
            "claude closed stdout before result".into(),
        ))
    }

    async fn write_claude_line(&mut self, msg: &Value) -> Result<(), DuplexError> {
        let mut line = serde_json::to_string(msg)
            .map_err(|e| DuplexError::Process(format!("encode claude line: {e}")))?;
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|e| DuplexError::Process(format!("write to claude stdin: {e}")))?;
        self.stdin
            .flush()
            .await
            .map_err(|e| DuplexError::Process(format!("flush claude stdin: {e}")))?;
        Ok(())
    }

    /// `cancelled` task updates for every task still running in this process.
    pub fn cancelled_task_updates(&self) -> Vec<Value> {
        self.tasks.cancelled_updates(&self.session_id)
    }

    /// Ask Claude to interrupt its current turn and drain until that turn's
    /// `result`, for up to [`INTERRUPT_WAIT`]. Output is still handed to
    /// `on_update`; questions are declined.
    pub async fn interrupt(&mut self, on_update: &mut (dyn FnMut(Value) + Send)) {
        let request = json!({
            "type": "control_request",
            "request_id": "duckchat-interrupt",
            "request": { "subtype": "interrupt" },
        });
        if self.write_claude_line(&request).await.is_err() {
            return;
        }
        let _ = tokio::time::timeout(INTERRUPT_WAIT, async {
            while let Some(line) = self.next_line().await {
                match self.interpret(&line).await {
                    Ok(Some(ClaudeLine::TurnOutput(updates) | ClaudeLine::Background(updates))) => {
                        updates.into_iter().for_each(&mut *on_update)
                    }
                    Ok(Some(ClaudeLine::Question { request_id, .. })) => {
                        let _ = self.answer(&request_id, &decision_from_cancelled()).await;
                    }
                    Ok(Some(ClaudeLine::Result(_))) | Err(_) => return,
                    Ok(None) => {}
                }
            }
        })
        .await;
    }

    /// End the inner Claude process: close its stdin and SIGTERM it so it can
    /// clean up its own tools, then SIGKILL after [`TERM_WAIT`]. Reaps it.
    pub async fn stop(self) {
        let Self {
            mut child, stdin, ..
        } = self;
        drop(stdin);
        #[cfg(unix)]
        if let Some(pid) = child.id() {
            // SAFETY: `kill` takes plain integers and has no memory preconditions.
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGTERM);
            }
        }
        if tokio::time::timeout(TERM_WAIT, child.wait()).await.is_err() {
            let _ = child.kill().await;
        }
        let _ = child.wait().await;
    }

    /// True while the child has not exited.
    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

fn looks_like_missing_session(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("no such")
        || lower.contains("not found")
        || lower.contains("no conversation found")
        || lower.contains("does not exist")
        || lower.contains("unknown session")
        || lower.contains("invalid session")
        || lower.contains("session not found")
        || lower.contains("could not find")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;

    /// Scripted Claude peer body for `python3 -c` (stdin stays the duplex pipe).
    const SCRIPTED_CLAUDE_PY: &str = r#"
import json, sys, os
resume = os.environ.get("RESUME") or None
if resume == "":
    resume = None
if resume == "missing-session-id":
    print(json.dumps({
        "type": "result",
        "is_error": True,
        "result": "No conversation found with session ID: missing-session-id",
    }), flush=True)
    sys.exit(1)
session_id = resume or "claude-native-sess-1"
print(json.dumps({
    "type": "system",
    "subtype": "init",
    "session_id": session_id,
    "model": "sonnet",
}), flush=True)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    try:
        msg = json.loads(line)
    except Exception:
        continue
    text = ""
    if msg.get("type") == "user":
        content = (msg.get("message") or {}).get("content") or []
        for b in content:
            if b.get("type") == "text":
                text += b.get("text") or ""
    print(json.dumps({
        "type": "stream_event",
        "event": {
            "type": "content_block_delta",
            "delta": {"type": "text_delta", "text": "echo:" + text},
        },
    }), flush=True)
    print(json.dumps({
        "type": "result",
        "subtype": "success",
        "is_error": False,
        "session_id": session_id,
        "result": "ok",
    }), flush=True)
"#;

    /// Factory that runs a scripted Claude peer (system init + per-user echo).
    fn scripted_factory() -> ClaudeSpawnFactory {
        Arc::new(|args: &ClaudeSpawnArgs| {
            let mut cmd = Command::new("python3");
            cmd.arg("-u")
                .arg("-c")
                .arg(SCRIPTED_CLAUDE_PY)
                .env("RESUME", args.resume.clone().unwrap_or_default())
                .current_dir(&args.cwd)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            cmd
        })
    }

    /// Spawn a duplex and run its first prompt (auto-allow, no parent bridge).
    async fn open(
        factory: &ClaudeSpawnFactory,
        resume: Option<&str>,
        text: &str,
        on_update: &mut (dyn FnMut(Value) + Send),
    ) -> Result<ClaudeDuplex, DuplexError> {
        let args = ClaudeSpawnArgs {
            cwd: std::env::temp_dir(),
            resume: resume.map(str::to_string),
            model: None,
            effort: None,
            bypass_permissions: true,
        };
        let mut duplex = ClaudeDuplex::spawn(factory, &args)?;
        duplex
            .prompt(vec![json!({"type":"text","text":text})], on_update)
            .await?;
        Ok(duplex)
    }

    #[tokio::test]
    async fn open_with_first_prompt_surfaces_native_session_id() {
        let factory = scripted_factory();
        let mut updates = Vec::new();
        let mut sink = |u: Value| updates.push(u);
        let duplex = open(&factory, None, "hi", &mut sink)
            .await
            .expect("open with first prompt");
        assert_eq!(duplex.session_id, "claude-native-sess-1");
        assert!(
            updates
                .iter()
                .any(|u| u["update"]["sessionUpdate"] == "agent_message_chunk")
        );
        duplex.stop().await;
    }

    #[tokio::test]
    async fn second_prompt_reuses_process() {
        let counter = Arc::new(AtomicUsize::new(0));
        let factory = counting_factory(scripted_factory(), Arc::clone(&counter));
        let mut u1 = Vec::new();
        let mut sink1 = |u: Value| u1.push(u);
        let mut duplex = open(&factory, None, "a", &mut sink1).await.unwrap();
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        assert!(
            u1.iter()
                .any(|u| u["update"]["content"]["text"] == "echo:a")
        );

        let mut u2 = Vec::new();
        let mut sink2 = |u: Value| u2.push(u);
        duplex
            .prompt(vec![json!({"type":"text","text":"b"})], &mut sink2)
            .await
            .unwrap();
        assert!(
            u2.iter()
                .any(|u| u["update"]["content"]["text"] == "echo:b")
        );
        assert_eq!(
            counter.load(Ordering::SeqCst),
            1,
            "duplex-hot must not re-spawn"
        );
        duplex.stop().await;
    }

    #[tokio::test]
    async fn missing_resume_is_session_not_found() {
        let factory = scripted_factory();
        let mut sink = |_u: Value| {};
        match open(&factory, Some("missing-session-id"), "hi", &mut sink).await {
            Err(e) => assert!(e.is_session_not_found(), "{e}"),
            Ok(_) => panic!("expected session-not-found for missing resume id"),
        }
    }
}
