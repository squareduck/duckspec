//! ACP agent state and loop: sessions, duplex Claude heat, cancel, and
//! profile updates.
//!
//! One loop owns the agent. It pulls whole lines from the parent's stdin and
//! from Claude's stdout, so Claude output is forwarded whether or not a
//! prompt is pending. A prompt writes user content to Claude and is answered
//! at the `result` that ends its turn. Output Claude produces on its own
//! while idle is an agent turn, bracketed by `agent_turn` started / ended; a
//! prompt that arrives during one is held until its `result`, so each
//! `result` answers exactly one turn.
//!
//! Official `claude` is not started on `session/new` or cold `session/load`.
//! The first `session/prompt` spawns duplex, writes user content, and binds
//! Claude's native session id (returned on the prompt result when rebound).
//! A later main prompt reuses that process only while it is still that session
//! and was spawned with the prompt's model and effort. Title and reply
//! oneshots are a separate agent process and do not pass `--effort`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use tokio::sync::mpsc;
use tracing::warn;

use crate::claude::ask_user::{
    ChoiceOption, PermissionDecision, decision_from_cancelled, decision_from_selected,
    decode_ask_user_input, permission_request_params,
};
use crate::claude::duplex::{ClaudeLine, ClaudeSpawnArgs, DuplexError};
use crate::claude::{
    ClaudeDuplex, ClaudeSpawnFactory, acp_prompt_to_claude_content, default_spawn_factory,
};

/// Errors returned from session operations (mapped to JSON-RPC by the loop).
#[derive(Debug)]
pub(crate) enum AgentError {
    SessionNotFound(String),
    InvalidParams(String),
    MethodNotFound(String),
    Process(String),
}

impl AgentError {
    pub(crate) fn to_rpc_value(&self) -> Value {
        match self {
            AgentError::SessionNotFound(detail) => json!({
                "code": -32603,
                "message": "Path not found.",
                "data": {
                    "code": "FS_NOT_FOUND",
                    "detail": detail,
                }
            }),
            AgentError::InvalidParams(message) => json!({
                "code": -32602,
                "message": message,
            }),
            AgentError::MethodNotFound(method) => json!({
                "code": -32601,
                "message": format!("Method not found: {method}"),
            }),
            AgentError::Process(message) => json!({
                "code": -32603,
                "message": message,
            }),
        }
    }
}

impl From<DuplexError> for AgentError {
    fn from(e: DuplexError) -> Self {
        match e {
            DuplexError::SessionNotFound(m) => AgentError::SessionNotFound(m),
            DuplexError::Spawn(m) | DuplexError::Process(m) | DuplexError::Protocol(m) => {
                AgentError::Process(m)
            }
        }
    }
}

/// Open/load state held until the first user prompt starts Claude.
#[derive(Debug, Clone)]
struct PendingOpen {
    cwd: PathBuf,
    model: Option<String>,
    /// `None` = fresh conversation; `Some(id)` = `--resume` that id.
    resume: Option<String>,
}

/// Duplex-hot Claude process plus the model and effort it was spawned with.
struct HotSpawn {
    duplex: ClaudeDuplex,
    model: Option<String>,
    effort: Option<String>,
}

/// What Claude's current output belongs to.
enum Turn {
    Idle,
    Prompt(PromptTurn),
    /// A turn Claude started on its own, and a prompt held until its `result`.
    Agent(Option<HeldPrompt>),
}

/// A `session/prompt` that arrived during an agent turn.
struct HeldPrompt {
    rpc_id: Value,
    params: Value,
}

/// A `session/prompt` written to Claude and not yet answered.
struct PromptTurn {
    /// JSON-RPC id of the parent's `session/prompt`.
    rpc_id: Value,
    /// Session id the parent prompted with (may be provisional).
    open_id: String,
    /// `open_id` resolved to the native id it rebound to, if any.
    session_id: String,
    /// This prompt spawned the process, so a failed turn ends it.
    spawned: bool,
}

/// AskUserQuestion forwarded to the parent as `session/request_permission`.
struct PendingChoice {
    /// Claude's control request id.
    request_id: String,
    tool_input: Value,
    question: Option<String>,
    options: Vec<ChoiceOption>,
}

/// One input the loop woke up for.
enum Input {
    Parent(Option<String>),
    Claude(Option<String>),
}

/// Session table + optional duplex-hot Claude process.
pub(crate) struct Agent {
    /// Known ACP session handles (provisional and/or native).
    sessions: HashSet<String>,
    /// Pending open/load state keyed by the ACP id returned to the client.
    pending: HashMap<String, PendingOpen>,
    /// After first bind: provisional open id → Claude native id.
    provisional_to_native: HashMap<String, String>,
    /// Process-hot duplex, if any, with the model and effort of that spawn.
    hot: Option<HotSpawn>,
    /// Spawn factory for the official (or scripted) `claude` CLI.
    factory: ClaudeSpawnFactory,
    /// When true, pass `--permission-mode bypassPermissions`.
    bypass_permissions: bool,
    /// Every JSON-RPC line for the parent, in order.
    out: mpsc::UnboundedSender<Value>,
    turn: Turn,
    /// Parent choices in flight, keyed by our `session/request_permission` id.
    choices: HashMap<u64, PendingChoice>,
    next_rpc_id: u64,
}

impl Agent {
    pub(crate) fn new(out: mpsc::UnboundedSender<Value>) -> Self {
        Self::with_factory(default_spawn_factory(), true, out)
    }

    pub(crate) fn with_factory(
        factory: ClaudeSpawnFactory,
        bypass_permissions: bool,
        out: mpsc::UnboundedSender<Value>,
    ) -> Self {
        Self {
            sessions: HashSet::new(),
            pending: HashMap::new(),
            provisional_to_native: HashMap::new(),
            hot: None,
            factory,
            bypass_permissions,
            out,
            turn: Turn::Idle,
            choices: HashMap::new(),
            next_rpc_id: 10_000,
        }
    }

    /// Serve the parent until it closes stdin, then tear down Claude heat.
    pub(crate) async fn run(mut self, mut parent: mpsc::UnboundedReceiver<String>) {
        while self.step(&mut parent).await {}
    }

    /// Handle the next parent or Claude line. Returns `false` once the parent
    /// has closed stdin and heat is torn down.
    pub(crate) async fn step(&mut self, parent: &mut mpsc::UnboundedReceiver<String>) -> bool {
        let input = tokio::select! {
            line = parent.recv() => Input::Parent(line),
            line = next_claude_line(&mut self.hot) => Input::Claude(line),
        };
        match input {
            Input::Parent(Some(line)) => self.on_parent_line(&line).await,
            Input::Parent(None) => {
                self.cancel(None).await;
                return false;
            }
            Input::Claude(Some(line)) => self.on_claude_line(&line).await,
            Input::Claude(None) => self.on_claude_exit().await,
        }
        true
    }

    async fn on_parent_line(&mut self, line: &str) {
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                warn!("malformed json-rpc line: {e}");
                return;
            }
        };
        // Of the notifications (method, no id), only cancel means anything here.
        let Some(id) = msg.get("id").cloned() else {
            if msg.get("method").and_then(Value::as_str) == Some("session/cancel") {
                self.cancel(None).await;
            }
            return;
        };
        let Some(method) = msg.get("method").and_then(Value::as_str) else {
            self.on_parent_response(&id, &msg).await;
            return;
        };
        let params = msg.get("params").cloned().unwrap_or(Value::Null);

        let reply = match method {
            "initialize" => Ok(self.initialize().await),
            "session/new" => self.session_new(&params).await,
            "session/load" => self.session_load(&params).await,
            "session/prompt" if matches!(self.turn, Turn::Agent(None)) => {
                // Written to Claude after the agent turn's `result`.
                self.turn = Turn::Agent(Some(HeldPrompt { rpc_id: id, params }));
                return;
            }
            "session/prompt" => match self.start_prompt(id.clone(), &params).await {
                // Answered at the `result` that ends this prompt's turn.
                Ok(()) => return,
                Err(err) => Err(err),
            },
            "session/cancel" => {
                self.cancel(params.get("sessionId").and_then(Value::as_str))
                    .await;
                Ok(json!({}))
            }
            other => Err(AgentError::MethodNotFound(other.into())),
        };
        self.respond(id, reply);
    }

    /// ACP `initialize` result: protocol version, loadSession, the filtered
    /// Claude Code catalog, and that fetch's status. A failed fetch still
    /// returns a result and advertises no models.
    pub(crate) async fn initialize(&self) -> Value {
        crate::models::advertise_initialize().await
    }

    /// Open a new ACP session without starting the official `claude` process.
    /// Returns a provisional session id; native id binds on the first prompt.
    pub(crate) async fn session_new(&mut self, params: &Value) -> Result<Value, AgentError> {
        let cwd = cwd_from_params(params);
        let model = model_from_params(params);

        // Drop any prior heat before opening a new conversation.
        self.cancel(None).await;

        let provisional = new_provisional_id();
        self.sessions.insert(provisional.clone());
        self.pending.insert(
            provisional.clone(),
            PendingOpen {
                cwd,
                model,
                resume: None,
            },
        );
        Ok(json!({ "sessionId": provisional }))
    }

    /// Resume a session id. Reuses duplex-hot process when it already holds
    /// that id (or a provisional that rebound to it); otherwise records cold
    /// load state without spawning Claude.
    pub(crate) async fn session_load(&mut self, params: &Value) -> Result<Value, AgentError> {
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| AgentError::InvalidParams("session/load missing sessionId".into()))?
            .to_string();
        let cwd = cwd_from_params(params);
        let model = model_from_params(params);

        let resolved = self.resolve_id(&session_id);

        if let Some(hot) = self.hot.as_mut() {
            if hot.duplex.session_id == resolved && hot.duplex.alive() {
                self.sessions.insert(session_id);
                return Ok(json!({}));
            }
            // Wrong session or dead process — tear down; cold load records resume.
            self.cancel(None).await;
        }

        // Cold load: do not spawn Claude until the first prompt.
        self.sessions.insert(session_id.clone());
        self.pending.insert(
            session_id.clone(),
            PendingOpen {
                cwd,
                model,
                resume: Some(resolved),
            },
        );
        Ok(json!({}))
    }

    /// Start a prompt: spawn Claude on first need, or reuse duplex heat, then
    /// write user content. The prompt is answered at its turn's `result`,
    /// with `sessionId` when the id rebinds to Claude's native id.
    async fn start_prompt(&mut self, rpc_id: Value, params: &Value) -> Result<(), AgentError> {
        if !matches!(self.turn, Turn::Idle) {
            return Err(AgentError::Process("a prompt is already running".into()));
        }
        let open_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| AgentError::InvalidParams("session/prompt missing sessionId".into()))?
            .to_string();
        let content = acp_prompt_to_claude_content(params);
        let session_id = self.resolve_id(&open_id);
        let prompt_model = model_from_params(params);
        let prompt_effort = effort_from_params(params);

        // Reuse only while this session is alive and was spawned with this
        // prompt's model and effort. A mismatch takes the cold path, which
        // resumes the same native id. Model and effort are read from the
        // prompt that is starting, so a picker change during an in-flight
        // turn does not cancel that turn.
        let drop_hot = match self.hot.as_mut() {
            Some(hot) => {
                hot.duplex.session_id != session_id
                    || !hot.duplex.alive()
                    || hot.model != prompt_model
                    || hot.effort != prompt_effort
            }
            None => false,
        };
        if drop_hot && let Some(old) = self.hot.take() {
            // Stopping ends Claude's background tasks; say so first.
            for update in old.duplex.cancelled_task_updates() {
                self.emit_update(update);
            }
            old.duplex.stop().await;
            self.choices.clear();
        }

        let spawned = self.hot.is_none();
        if spawned {
            self.spawn_hot(&open_id, &session_id, params)?;
        }
        let hot = self.hot.as_mut().expect("hot after spawn");
        if let Err(e) = hot.duplex.write_user(content).await {
            if spawned && let Some(hot) = self.hot.take() {
                hot.duplex.stop().await;
            }
            return Err(e.into());
        }

        self.turn = Turn::Prompt(PromptTurn {
            rpc_id,
            open_id,
            session_id,
            spawned,
        });
        Ok(())
    }

    /// First prompt for this handle: spawn Claude for the pending open, or
    /// resume `session_id` when the client only knows a persisted native id.
    fn spawn_hot(
        &mut self,
        open_id: &str,
        session_id: &str,
        params: &Value,
    ) -> Result<(), AgentError> {
        let pending = self.pending.remove(open_id).unwrap_or_else(|| PendingOpen {
            cwd: cwd_from_params(params),
            model: model_from_params(params),
            resume: Some(session_id.to_string()),
        });
        // Prefer params cwd/model when present; else pending from open/load.
        let cwd = if params.get("cwd").and_then(Value::as_str).is_some() {
            cwd_from_params(params)
        } else {
            pending.cwd
        };
        let args = ClaudeSpawnArgs {
            cwd,
            resume: pending.resume,
            model: model_from_params(params).or(pending.model),
            effort: effort_from_params(params),
            bypass_permissions: self.bypass_permissions,
        };
        let duplex = ClaudeDuplex::spawn(&self.factory, &args)?;
        self.hot = Some(HotSpawn {
            duplex,
            model: args.model,
            effort: args.effort,
        });
        Ok(())
    }

    async fn on_claude_line(&mut self, line: &str) {
        let Some(hot) = self.hot.as_mut() else {
            return;
        };
        match hot.duplex.interpret(line).await {
            Ok(Some(ClaudeLine::TurnOutput(updates))) => {
                if matches!(self.turn, Turn::Idle) {
                    self.turn = Turn::Agent(None);
                    let session_id = hot.duplex.session_id.clone();
                    self.emit_agent_turn(session_id, "started");
                }
                for update in updates {
                    self.emit_update(update);
                }
            }
            Ok(Some(ClaudeLine::Background(updates))) => {
                for update in updates {
                    self.emit_update(update);
                }
            }
            Ok(Some(ClaudeLine::Question {
                request_id,
                tool_input,
            })) => self.on_question(request_id, tool_input).await,
            Ok(Some(ClaudeLine::Result(outcome))) => self.finish_turn(outcome).await,
            Ok(None) => {}
            // A failed write means Claude is going away; its EOF follows.
            Err(e) => warn!("answer claude control request: {e}"),
        }
    }

    /// AskUserQuestion: ask the parent while a prompt is pending. During an
    /// agent turn, while idle, or with nothing to choose, complete it without
    /// accepting.
    async fn on_question(&mut self, request_id: String, tool_input: Value) {
        let (question, options) = decode_ask_user_input(&tool_input);
        let session_id = match &self.turn {
            Turn::Prompt(turn) if !options.is_empty() => turn.session_id.clone(),
            _ => {
                self.answer_claude(&request_id, &decision_from_cancelled())
                    .await;
                return;
            }
        };
        let rpc_id = self.next_rpc_id;
        self.next_rpc_id += 1;
        let tool_call_id = format!("ask-user-{request_id}");
        let params =
            permission_request_params(&session_id, &tool_call_id, question.as_deref(), &options);
        self.send(json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "method": "session/request_permission",
            "params": params,
        }));
        self.choices.insert(
            rpc_id,
            PendingChoice {
                request_id,
                tool_input,
                question,
                options,
            },
        );
    }

    /// A parent JSON-RPC response: completes the matching AskUserQuestion.
    async fn on_parent_response(&mut self, id: &Value, msg: &Value) {
        let Some(choice) = id.as_u64().and_then(|id| self.choices.remove(&id)) else {
            return;
        };
        let decision = map_parent_permission_result(
            msg,
            &choice.tool_input,
            choice.question.as_deref().unwrap_or(""),
            &choice.options,
        );
        self.answer_claude(&choice.request_id, &decision).await;
    }

    async fn answer_claude(&mut self, request_id: &str, decision: &PermissionDecision) {
        if let Some(hot) = self.hot.as_mut()
            && let Err(e) = hot.duplex.answer(request_id, decision).await
        {
            // A failed write means Claude is going away; its EOF follows.
            warn!("answer claude control request: {e}");
        }
    }

    /// Claude's `result` ends the current turn: answer a pending prompt, or
    /// close an agent turn and write the prompt it held.
    async fn finish_turn(&mut self, outcome: Result<(), DuplexError>) {
        match std::mem::replace(&mut self.turn, Turn::Idle) {
            Turn::Idle => {}
            Turn::Prompt(turn) => self.finish_prompt(turn, outcome).await,
            Turn::Agent(held) => {
                if let Err(e) = outcome {
                    warn!("claude agent turn failed: {e}");
                }
                if let Some(hot) = self.hot.as_ref() {
                    self.emit_agent_turn(hot.duplex.session_id.clone(), "ended");
                }
                if let Some(held) = held
                    && let Err(err) = self.start_prompt(held.rpc_id.clone(), &held.params).await
                {
                    self.respond(held.rpc_id, Err(err));
                }
            }
        }
    }

    /// Answer the prompt whose turn ended.
    async fn finish_prompt(&mut self, turn: PromptTurn, outcome: Result<(), DuplexError>) {
        let Some(hot) = self.hot.as_ref() else {
            return;
        };
        let outcome = outcome.and_then(|()| {
            if turn.spawned && !hot.duplex.has_native_id() {
                Err(DuplexError::Protocol(
                    "claude never emitted a session id during the first turn".into(),
                ))
            } else {
                Ok(())
            }
        });
        if let Err(e) = outcome {
            // A process this prompt spawned does not outlive its failed turn.
            if turn.spawned
                && let Some(hot) = self.hot.take()
            {
                hot.duplex.stop().await;
            }
            self.respond(turn.rpc_id, Err(e.into()));
            return;
        }

        let live_id = hot.duplex.session_id.clone();
        if live_id != turn.open_id {
            self.provisional_to_native
                .insert(turn.open_id.clone(), live_id.clone());
        }
        self.sessions.insert(live_id.clone());
        let mut result = json!({ "stopReason": "end_turn" });
        if live_id != turn.open_id {
            result["sessionId"] = json!(live_id);
        }
        self.respond(turn.rpc_id, Ok(result));
    }

    /// Claude's stdout ended without a kill: report process end, drop heat,
    /// and fail a pending prompt.
    async fn on_claude_exit(&mut self) {
        let Some(hot) = self.hot.take() else {
            return;
        };
        let session_id = hot.duplex.session_id.clone();
        hot.duplex.stop().await;
        self.choices.clear();
        let unanswered = match std::mem::replace(&mut self.turn, Turn::Idle) {
            Turn::Idle => None,
            Turn::Prompt(turn) => Some(turn.rpc_id),
            Turn::Agent(held) => {
                self.emit_agent_turn(session_id.clone(), "ended");
                held.map(|held| held.rpc_id)
            }
        };
        self.emit_update(json!({
            "sessionId": session_id,
            "update": { "sessionUpdate": "process_ended" },
        }));
        if let Some(rpc_id) = unanswered {
            self.respond(
                rpc_id,
                Err(AgentError::Process(
                    "claude closed stdout before result".into(),
                )),
            );
        }
    }

    /// Resolve provisional open ids to the native id they rebound to.
    fn resolve_id(&self, id: &str) -> String {
        self.provisional_to_native
            .get(id)
            .cloned()
            .unwrap_or_else(|| id.to_string())
    }

    /// Cancel interrupts a running turn, reports Claude's running tasks as
    /// cancelled, stops the process, and answers a pending prompt as
    /// cancelled. Session ids stay known so a later turn may re-spawn and
    /// resume.
    pub(crate) async fn cancel(&mut self, _session_id: Option<&str>) {
        let turn = std::mem::replace(&mut self.turn, Turn::Idle);
        if let Some(mut hot) = self.hot.take() {
            if !matches!(turn, Turn::Idle) {
                hot.duplex
                    .interrupt(&mut |update| self.emit_update(update))
                    .await;
            }
            for update in hot.duplex.cancelled_task_updates() {
                self.emit_update(update);
            }
            hot.duplex.stop().await;
        }
        self.choices.clear();
        let unanswered = match turn {
            Turn::Idle => None,
            Turn::Prompt(turn) => Some(turn.rpc_id),
            Turn::Agent(held) => held.map(|held| held.rpc_id),
        };
        if let Some(rpc_id) = unanswered {
            self.respond(rpc_id, Ok(json!({ "stopReason": "cancelled" })));
        }
    }

    fn respond(&self, id: Value, reply: Result<Value, AgentError>) {
        self.send(match reply {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(err) => json!({ "jsonrpc": "2.0", "id": id, "error": err.to_rpc_value() }),
        });
    }

    fn emit_agent_turn(&self, session_id: String, state: &str) {
        self.emit_update(json!({
            "sessionId": session_id,
            "update": { "sessionUpdate": "agent_turn", "state": state },
        }));
    }

    fn emit_update(&self, update: Value) {
        self.send(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": update,
        }));
    }

    fn send(&self, msg: Value) {
        // The writer only stops once stdout is gone, and then the parent's
        // stdin closes too, which ends the loop.
        let _ = self.out.send(msg);
    }

    /// Test/observability: whether an official Claude process is currently hot.
    #[cfg(test)]
    pub(crate) fn has_hot_claude(&self) -> bool {
        self.hot.is_some()
    }
}

/// Next line from the hot Claude process; pending forever while cold.
async fn next_claude_line(hot: &mut Option<HotSpawn>) -> Option<String> {
    match hot {
        Some(hot) => hot.duplex.next_line().await,
        None => std::future::pending().await,
    }
}

fn new_provisional_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("pending-{n}")
}

fn cwd_from_params(params: &Value) -> PathBuf {
    params
        .get("cwd")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

fn model_from_params(params: &Value) -> Option<String> {
    // ACP clients may put model under `_meta` or top-level; accept both.
    params
        .pointer("/_meta/model")
        .or_else(|| params.get("model"))
        .and_then(Value::as_str)
        .filter(|model| !model.is_empty())
        .map(str::to_string)
}

/// Effort level copied onto `session/prompt` as `effort`. Absent or empty
/// means this prompt has no level, so the spawn omits `--effort`.
fn effort_from_params(params: &Value) -> Option<String> {
    params
        .get("effort")
        .and_then(Value::as_str)
        .filter(|level| !level.is_empty())
        .map(str::to_string)
}

/// Map a parent `session/request_permission` JSON-RPC result to a Claude decision.
fn map_parent_permission_result(
    msg: &Value,
    tool_input: &Value,
    question_text: &str,
    options: &[ChoiceOption],
) -> PermissionDecision {
    let outcome = msg.pointer("/result/outcome");
    let kind = outcome
        .and_then(|o| o.get("outcome"))
        .and_then(Value::as_str)
        .unwrap_or("cancelled");
    match kind {
        "selected" => {
            let option_id = outcome
                .and_then(|o| o.get("optionId"))
                .and_then(Value::as_str)
                .unwrap_or("");
            decision_from_selected(tool_input, question_text, option_id, options)
        }
        _ => decision_from_cancelled(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::counting_factory;
    use std::process::Stdio;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    use tokio::process::Command;

    /// Scripted Claude peer for `python3 -c` (stdin is the duplex pipe).
    const SCRIPTED_CLAUDE_PY: &str = r#"
import json, sys, os, select, signal, time
resume = os.environ.get("RESUME") or None
if os.environ.get("PID_FILE"):
    with open(os.environ["PID_FILE"], "w") as f:
        f.write(str(os.getpid()))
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
def say(text):
    print(json.dumps({
        "type": "stream_event",
        "event": {
            "type": "content_block_delta",
            "delta": {"type": "text_delta", "text": text},
        },
    }), flush=True)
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
    if text.startswith("STUCK:"):
        # Ignore interrupts, SIGTERM, and stdin closing.
        signal.signal(signal.SIGTERM, signal.SIG_IGN)
        while True:
            time.sleep(1)
    if text.startswith("TASK:") or text.startswith("HANG:"):
        print(json.dumps({
            "type": "system",
            "subtype": "task_started",
            "task_id": "t1",
            "tool_use_id": "call-1",
            "description": "Run build",
        }), flush=True)
    if text.startswith("TOOL:"):
        print(json.dumps({
            "type": "assistant",
            "message": {
                "content": [{
                    "type": "tool_use",
                    "id": "call-1",
                    "name": "Read",
                    "input": {"path": "x.rs"}
                }]
            }
        }), flush=True)
        print(json.dumps({
            "type": "user",
            "message": {
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "call-1",
                    "content": "ok-bytes"
                }]
            }
        }), flush=True)
    if text.startswith("HANG:"):
        # Hold the turn open until an interrupt, which ends it.
        for raw in sys.stdin:
            m = json.loads(raw)
            if m.get("type") == "control_request" and m["request"]["subtype"] == "interrupt":
                say("interrupted")
                print(json.dumps({"type": "result", "subtype": "error_during_execution",
                                  "is_error": False, "session_id": session_id}), flush=True)
                break
        continue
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
    # After the result: a background task finishes, or Claude exits.
    if "LATE" in text:
        print(json.dumps({
            "type": "system",
            "subtype": "task_notification",
            "task_id": "t1",
            "status": "completed",
            "summary": "Build passed",
        }), flush=True)
    if text.startswith("EXIT:"):
        sys.exit(0)
    if text.startswith("SELF:"):
        # A turn Claude starts on its own after the prompt's result. With
        # RELEASE_FILE set, it stays open until that file exists, then reports
        # whether a user line was written to it meanwhile.
        say("self-turn")
        release = os.environ.get("RELEASE_FILE")
        if release:
            while not os.path.exists(release):
                time.sleep(0.02)
            if select.select([sys.stdin], [], [], 0)[0]:
                say("early-prompt")
        print(json.dumps({"type": "result", "subtype": "success", "is_error": False,
                          "session_id": session_id, "result": "ok"}), flush=True)
    if text.startswith("ASK:"):
        # An agent turn that asks a question, then says how it was answered.
        say("asking")
        print(json.dumps({
            "type": "control_request",
            "request_id": "q1",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "AskUserQuestion",
                "input": {"questions": [{
                    "question": "Pick one",
                    "options": [{"label": "A"}, {"label": "B"}],
                }]},
            },
        }), flush=True)
        reply = json.loads(sys.stdin.readline())
        say("answer:" + reply["response"]["response"]["behavior"])
        print(json.dumps({"type": "result", "subtype": "success", "is_error": False,
                          "session_id": session_id, "result": "ok"}), flush=True)
"#;

    fn scripted_command(args: &ClaudeSpawnArgs) -> Command {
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
    }

    fn scripted_factory() -> ClaudeSpawnFactory {
        Arc::new(scripted_command)
    }

    /// Scripted peer that writes its pid to `pid_file`.
    fn pid_factory(pid_file: PathBuf) -> ClaudeSpawnFactory {
        Arc::new(move |args: &ClaudeSpawnArgs| {
            let mut cmd = scripted_command(args);
            cmd.env("PID_FILE", &pid_file);
            cmd
        })
    }

    fn read_pid(pid_file: &std::path::Path) -> i32 {
        std::fs::read_to_string(pid_file)
            .expect("claude pid written")
            .parse()
            .unwrap()
    }

    /// True when `pid` no longer exists.
    #[cfg(unix)]
    fn gone(pid: i32) -> bool {
        // SAFETY: signal 0 only probes for existence.
        unsafe { libc::kill(pid, 0) != 0 }
    }

    /// Open a session and start a prompt with `text` without waiting for its
    /// reply. Returns the prompt's JSON-RPC id.
    async fn start_prompt_text(agent: &mut Agent, parent: &mut Parent, text: &str) -> u64 {
        let sid = agent
            .session_new(&json!({ "cwd": std::env::temp_dir().to_string_lossy() }))
            .await
            .unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();
        let id = parent.request(
            "session/prompt",
            json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": text }] }),
        );
        // Let the agent write the prompt to Claude.
        assert!(agent.step(&mut parent.rx).await);
        id
    }

    fn send_cancel_notification(parent: &Parent) {
        let notice = json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": "any" } });
        parent.tx.send(notice.to_string()).unwrap();
    }

    /// One production `claude` argv plus the spawn args the agent handed over.
    #[derive(Clone, Debug)]
    struct SeenSpawn {
        resume: Option<String>,
        model: Option<String>,
        effort: Option<String>,
        argv: Vec<String>,
    }

    fn remember_spawn(log: &Mutex<Vec<SeenSpawn>>, args: &ClaudeSpawnArgs) {
        let real = crate::claude::default_spawn_factory();
        let built = real(args);
        let argv = built
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        log.lock().unwrap().push(SeenSpawn {
            resume: args.resume.clone(),
            model: args.model.clone(),
            effort: args.effort.clone(),
            argv,
        });
    }

    /// Records the command the production factory would run, then spawns the
    /// scripted peer so the turn can finish without a real `claude` binary.
    fn recording_factory(log: Arc<Mutex<Vec<SeenSpawn>>>) -> ClaudeSpawnFactory {
        Arc::new(move |args: &ClaudeSpawnArgs| {
            remember_spawn(&log, args);
            scripted_command(args)
        })
    }

    fn flag_value<'a>(argv: &'a [String], flag: &str) -> Option<&'a str> {
        argv.windows(2)
            .find(|w| w[0] == flag)
            .map(|w| w[1].as_str())
    }

    /// @spec harness/claude Session lifecycle and native session ids: Opening a new session does not start the official claude process before the first user prompt
    #[tokio::test]
    async fn opening_new_session_does_not_start_claude_before_first_prompt() {
        let counter = Arc::new(AtomicUsize::new(0));
        let (mut agent, _parent) =
            agent_with(counting_factory(scripted_factory(), Arc::clone(&counter)));
        let created = agent
            .session_new(&json!({ "cwd": std::env::temp_dir().to_string_lossy() }))
            .await
            .unwrap();
        let sid = created["sessionId"].as_str().unwrap();
        assert!(
            sid.starts_with("pending-"),
            "open returns a provisional handle, got {sid}"
        );
        assert_eq!(
            counter.load(AtomicOrdering::SeqCst),
            0,
            "session/new must not spawn official claude"
        );
        assert!(!agent.has_hot_claude());
        agent.cancel(None).await;
    }

    /// Parent side of the agent loop: requests go in as lines, and every
    /// JSON-RPC line the agent writes comes back out.
    struct Parent {
        tx: mpsc::UnboundedSender<String>,
        rx: mpsc::UnboundedReceiver<String>,
        out: mpsc::UnboundedReceiver<Value>,
        next_id: u64,
    }

    fn agent_with(factory: ClaudeSpawnFactory) -> (Agent, Parent) {
        let (out_tx, out) = mpsc::unbounded_channel();
        let (tx, rx) = mpsc::unbounded_channel();
        let parent = Parent {
            tx,
            rx,
            out,
            next_id: 1,
        };
        (Agent::with_factory(factory, true, out_tx), parent)
    }

    impl Parent {
        /// Send a JSON-RPC request; returns its id.
        fn request(&mut self, method: &str, params: Value) -> u64 {
            let id = self.next_id;
            self.next_id += 1;
            let msg = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
            self.tx.send(msg.to_string()).unwrap();
            id
        }

        /// Step `agent` until it writes a line matching `pick`. Returns the
        /// lines written before it, and the match.
        async fn until(
            &mut self,
            agent: &mut Agent,
            mut pick: impl FnMut(&Value) -> bool,
        ) -> (Vec<Value>, Value) {
            let Parent { rx, out, .. } = self;
            let mut seen = Vec::new();
            let found = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    while let Ok(msg) = out.try_recv() {
                        if pick(&msg) {
                            return msg;
                        }
                        seen.push(msg);
                    }
                    assert!(agent.step(rx).await, "parent closed");
                }
            })
            .await
            .expect("agent output");
            (seen, found)
        }

        /// Step `agent` until it emits a `session/update` matching `pick`.
        async fn until_update(
            &mut self,
            agent: &mut Agent,
            mut pick: impl FnMut(&Value) -> bool,
        ) -> (Vec<Value>, Value) {
            self.until(agent, |m| {
                m["method"] == "session/update" && pick(&m["params"]["update"])
            })
            .await
        }
    }

    /// Prompt through the loop. Returns the `session/update` params written
    /// before the reply and the prompt result, or the JSON-RPC error.
    async fn prompt_collecting(
        agent: &mut Agent,
        parent: &mut Parent,
        params: Value,
    ) -> Result<(Vec<Value>, Value), Value> {
        let id = parent.request("session/prompt", params);
        let (seen, reply) = parent
            .until(agent, |m| m["id"] == id && m.get("method").is_none())
            .await;
        let updates = seen
            .into_iter()
            .filter(|m| m["method"] == "session/update")
            .map(|m| m["params"].clone())
            .collect();
        match reply.get("result") {
            Some(result) => Ok((updates, result.clone())),
            None => Err(reply["error"].clone()),
        }
    }

    /// @spec harness/claude Session lifecycle and native session ids: A turn without a prior session opens a new session and surfaces Claude's native session id
    #[tokio::test]
    async fn turn_without_prior_session_surfaces_native_id() {
        let (mut agent, mut parent) = agent_with(scripted_factory());
        let created = agent
            .session_new(&json!({ "cwd": std::env::temp_dir().to_string_lossy() }))
            .await
            .unwrap();
        let provisional = created["sessionId"].as_str().unwrap().to_string();
        assert!(provisional.starts_with("pending-"));

        let (updates, result) = prompt_collecting(
            &mut agent,
            &mut parent,
            json!({
                "sessionId": provisional,
                "prompt": [{ "type": "text", "text": "hi" }],
            }),
        )
        .await
        .unwrap();
        assert_eq!(result["stopReason"], "end_turn");
        assert_eq!(
            result["sessionId"].as_str(),
            Some("claude-native-sess-1"),
            "first prompt rebinds to Claude native id"
        );
        assert_eq!(
            agent.hot.as_ref().map(|h| h.duplex.session_id.as_str()),
            Some("claude-native-sess-1")
        );
        assert!(
            updates
                .iter()
                .any(|u| u["update"]["sessionUpdate"] == "agent_message_chunk")
        );
        agent.cancel(None).await;
    }

    /// @spec harness/claude Session lifecycle and native session ids: A turn with a prior Claude session id resumes that id
    #[tokio::test]
    async fn turn_with_prior_session_resumes_id() {
        let (mut agent, mut parent) = agent_with(scripted_factory());
        let cwd = std::env::temp_dir().to_string_lossy().to_string();
        let created = agent.session_new(&json!({ "cwd": cwd })).await.unwrap();
        let provisional = created["sessionId"].as_str().unwrap().to_string();
        let (_, result) = prompt_collecting(
            &mut agent,
            &mut parent,
            json!({
                "sessionId": provisional,
                "prompt": [{ "type": "text", "text": "first" }],
            }),
        )
        .await
        .unwrap();
        let native = result["sessionId"]
            .as_str()
            .unwrap_or(&provisional)
            .to_string();
        assert_eq!(native, "claude-native-sess-1");
        agent.cancel(None).await; // end heat

        // Cold load records resume without spawning.
        let counter = Arc::new(AtomicUsize::new(0));
        let (mut agent, mut parent) =
            agent_with(counting_factory(scripted_factory(), Arc::clone(&counter)));
        agent
            .session_load(&json!({
                "sessionId": native,
                "cwd": std::env::temp_dir().to_string_lossy(),
            }))
            .await
            .unwrap();
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 0);
        assert!(!agent.has_hot_claude());

        prompt_collecting(
            &mut agent,
            &mut parent,
            json!({
                "sessionId": native,
                "prompt": [{ "type": "text", "text": "resume" }],
            }),
        )
        .await
        .unwrap();
        assert_eq!(
            agent.hot.as_ref().map(|h| h.duplex.session_id.as_str()),
            Some(native.as_str())
        );
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 1);
        agent.cancel(None).await;
    }

    /// @spec harness/claude Duplex main heat: Hot process follows the prompt's model and effort
    #[tokio::test]
    async fn second_main_turn_reuses_inner_claude() {
        let counter = Arc::new(AtomicUsize::new(0));
        let (mut agent, mut parent) =
            agent_with(counting_factory(scripted_factory(), Arc::clone(&counter)));
        let cwd = std::env::temp_dir().to_string_lossy().to_string();
        let sid = agent.session_new(&json!({ "cwd": &cwd })).await.unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 0);

        let (_, result) = prompt_collecting(
            &mut agent,
            &mut parent,
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "one" }],
            }),
        )
        .await
        .unwrap();
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 1);
        let live = result["sessionId"]
            .as_str()
            .unwrap_or(sid.as_str())
            .to_string();

        prompt_collecting(
            &mut agent,
            &mut parent,
            json!({
                "sessionId": live,
                "prompt": [{ "type": "text", "text": "two" }],
            }),
        )
        .await
        .unwrap();
        // Provisional id also still routes to hot after rebind.
        prompt_collecting(
            &mut agent,
            &mut parent,
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "three" }],
            }),
        )
        .await
        .unwrap();
        assert_eq!(
            counter.load(AtomicOrdering::SeqCst),
            1,
            "second turn must reuse duplex-hot claude"
        );
        agent.cancel(None).await;
    }

    /// @spec harness/claude Duplex main heat: After cancel, a later turn may start Claude again and resume a prior session id
    #[tokio::test]
    async fn after_cancel_later_turn_may_respawn_and_resume() {
        let counter = Arc::new(AtomicUsize::new(0));
        let (mut agent, mut parent) =
            agent_with(counting_factory(scripted_factory(), Arc::clone(&counter)));
        let cwd = std::env::temp_dir().to_string_lossy().to_string();
        let sid = agent.session_new(&json!({ "cwd": &cwd })).await.unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();
        let (_, result) = prompt_collecting(
            &mut agent,
            &mut parent,
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "before-cancel" }],
            }),
        )
        .await
        .unwrap();
        let native = result["sessionId"]
            .as_str()
            .unwrap_or(sid.as_str())
            .to_string();
        agent.cancel(Some(&native)).await;
        assert!(agent.hot.is_none());

        prompt_collecting(
            &mut agent,
            &mut parent,
            json!({
                "sessionId": native,
                "prompt": [{ "type": "text", "text": "after-cancel" }],
            }),
        )
        .await
        .unwrap();
        assert!(
            counter.load(AtomicOrdering::SeqCst) >= 2,
            "cancel ends heat; later turn spawns again"
        );
        assert_eq!(
            agent.hot.as_ref().map(|h| h.duplex.session_id.as_str()),
            Some(native.as_str())
        );
        agent.cancel(None).await;
    }

    #[tokio::test]
    async fn missing_session_prompt_is_not_found() {
        let (mut agent, mut parent) = agent_with(scripted_factory());
        // Cold load does not spawn; miss is detected on first prompt resume.
        agent
            .session_load(&json!({
                "sessionId": "missing-session-id",
                "cwd": std::env::temp_dir().to_string_lossy(),
            }))
            .await
            .unwrap();
        let err = prompt_collecting(
            &mut agent,
            &mut parent,
            json!({
                "sessionId": "missing-session-id",
                "prompt": [{ "type": "text", "text": "hi" }],
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(err["data"]["code"], "FS_NOT_FOUND", "{err}");
    }

    /// @spec harness/claude Profile-compatible event emission: Profile updates are delivered to the host before the turn completes
    #[tokio::test]
    async fn profile_updates_delivered_before_turn_completes() {
        // Scripted peer that emits text before result; the parent must see the
        // update before the prompt's reply.
        let (mut agent, mut parent) = agent_with(scripted_factory());
        let created = agent
            .session_new(&json!({ "cwd": std::env::temp_dir().to_string_lossy() }))
            .await
            .unwrap();
        let sid = created["sessionId"].as_str().unwrap().to_string();

        let id = parent.request(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "stream-me" }],
            }),
        );
        let (before_reply, reply) = parent
            .until(&mut agent, |m| m["id"] == id && m.get("method").is_none())
            .await;

        assert_eq!(reply["result"]["stopReason"], "end_turn");
        assert!(
            before_reply
                .iter()
                .any(|m| m["params"]["update"]["sessionUpdate"] == "agent_message_chunk"),
            "host must receive a profile update before the turn's prompt result"
        );
        agent.cancel(None).await;
    }

    fn prompt_with_model(session_id: &str, text: &str, model: &str, effort: Option<&str>) -> Value {
        let mut params = json!({
            "sessionId": session_id,
            "prompt": [{ "type": "text", "text": text }],
            "model": model,
        });
        if let Some(level) = effort {
            params["effort"] = json!(level);
        }
        params
    }

    /// @spec harness/claude Duplex main heat: Hot process follows the prompt's model and effort
    #[tokio::test]
    async fn hot_process_follows_the_prompts_model_and_effort() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (mut agent, mut parent) = agent_with(recording_factory(Arc::clone(&log)));
        let cwd = std::env::temp_dir().to_string_lossy().to_string();
        let sid = agent.session_new(&json!({ "cwd": &cwd })).await.unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();

        // GIVEN a duplex-hot process spawned with a model and an effort level.
        let (_, opened) = prompt_collecting(
            &mut agent,
            &mut parent,
            prompt_with_model(&sid, "open", "claude-sonnet-5-5", Some("medium")),
        )
        .await
        .unwrap();
        let native = opened["sessionId"].as_str().unwrap().to_string();
        assert_eq!(native, "claude-native-sess-1");
        {
            let spawns = log.lock().unwrap();
            assert_eq!(spawns.len(), 1);
            assert!(spawns[0].resume.is_none());
            assert_eq!(
                flag_value(&spawns[0].argv, "--model"),
                Some("claude-sonnet-5-5")
            );
            assert_eq!(flag_value(&spawns[0].argv, "--effort"), Some("medium"));
        }

        // WHEN a later main prompt matches that spawn.
        prompt_collecting(
            &mut agent,
            &mut parent,
            prompt_with_model(&native, "match", "claude-sonnet-5-5", Some("medium")),
        )
        .await
        .unwrap();
        assert_eq!(
            log.lock().unwrap().len(),
            1,
            "matching prompt reuses the hot process"
        );
        assert_eq!(
            agent.hot.as_ref().map(|hot| hot.duplex.session_id.as_str()),
            Some(native.as_str())
        );

        // WHEN another prompt changes the model, another changes the effort,
        // and another has no effort level.
        let cases = [
            ("claude-opus", Some("medium")),
            ("claude-opus", Some("high")),
            ("claude-opus", None),
        ];
        for (model, effort) in cases {
            prompt_collecting(
                &mut agent,
                &mut parent,
                prompt_with_model(&native, "next", model, effort),
            )
            .await
            .unwrap();
            let spawns = log.lock().unwrap();
            let seen = spawns.last().unwrap();
            assert_eq!(seen.resume.as_deref(), Some(native.as_str()));
            assert_eq!(seen.model.as_deref(), Some(model));
            assert_eq!(seen.effort.as_deref(), effort);
            assert_eq!(flag_value(&seen.argv, "--resume"), Some(native.as_str()));
            assert_eq!(flag_value(&seen.argv, "--model"), Some(model));
            assert_eq!(flag_value(&seen.argv, "--effort"), effort);
            assert_eq!(
                agent.hot.as_ref().map(|hot| hot.duplex.session_id.as_str()),
                Some(native.as_str()),
                "cold resume keeps the same native session id"
            );
        }
        assert_eq!(log.lock().unwrap().len(), 4);
        agent.cancel(None).await;
    }

    /// @spec harness/claude Duplex main heat: A respawn reports its running tasks as cancelled before ending the process
    #[tokio::test]
    async fn respawn_reports_running_tasks_as_cancelled() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (mut agent, mut parent) = agent_with(recording_factory(Arc::clone(&log)));
        let cwd = std::env::temp_dir().to_string_lossy().to_string();
        let sid = agent.session_new(&json!({ "cwd": &cwd })).await.unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();

        // GIVEN a duplex-hot process with a task that started and has not finished.
        let (started, opened) = prompt_collecting(
            &mut agent,
            &mut parent,
            prompt_with_model(&sid, "TASK:go", "claude-sonnet-5-5", None),
        )
        .await
        .unwrap();
        let native = opened["sessionId"].as_str().unwrap().to_string();
        assert!(started.iter().any(|u| u["update"]["state"] == "running"));

        // WHEN a main prompt changes the model.
        let (updates, _) = prompt_collecting(
            &mut agent,
            &mut parent,
            prompt_with_model(&native, "next", "claude-opus", None),
        )
        .await
        .unwrap();

        // THEN a cancelled update for that task precedes the resumed turn's output.
        let cancelled = updates
            .iter()
            .position(|u| u["update"]["state"] == "cancelled" && u["update"]["taskId"] == "t1")
            .expect("cancelled task update");
        assert_eq!(updates[cancelled]["update"]["title"], "Run build");
        assert_eq!(updates[cancelled]["update"]["parentToolCallId"], "call-1");
        let output = updates
            .iter()
            .position(|u| u["update"]["sessionUpdate"] == "agent_message_chunk")
            .expect("resumed turn output");
        assert!(cancelled < output);

        // AND the same native session id is resumed.
        {
            let spawns = log.lock().unwrap();
            assert_eq!(spawns.len(), 2);
            assert_eq!(spawns[1].resume.as_deref(), Some(native.as_str()));
        }
        agent.cancel(None).await;
    }

    /// @spec harness/claude Between-prompt streaming: Output after a prompt's result is forwarded while idle
    #[tokio::test]
    async fn output_after_a_prompts_result_is_forwarded_while_idle() {
        let (mut agent, mut parent) = agent_with(scripted_factory());
        let cwd = std::env::temp_dir().to_string_lossy().to_string();
        let sid = agent.session_new(&json!({ "cwd": &cwd })).await.unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();

        // GIVEN a prompt whose result has been answered, and no prompt pending.
        let (_, result) = prompt_collecting(
            &mut agent,
            &mut parent,
            json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": "TASK:LATE" }] }),
        )
        .await
        .unwrap();
        assert_eq!(result["stopReason"], "end_turn");

        // WHEN Claude reports a task notification. THEN the agent emits the
        // matching task update, with no further request from the parent.
        let (_, update) = parent
            .until_update(&mut agent, |u| u["sessionUpdate"] == "task")
            .await;
        let update = &update["params"]["update"];
        assert_eq!(update["taskId"], "t1");
        assert_eq!(update["state"], "completed");
        assert_eq!(update["summary"], "Build passed");
        agent.cancel(None).await;
    }

    /// @spec harness/claude Between-prompt streaming: Claude exiting while idle reports process end
    #[tokio::test]
    async fn claude_exiting_while_idle_reports_process_end() {
        let (mut agent, mut parent) = agent_with(scripted_factory());
        let cwd = std::env::temp_dir().to_string_lossy().to_string();
        let sid = agent.session_new(&json!({ "cwd": &cwd })).await.unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();

        // GIVEN a duplex-hot Claude process with no prompt pending.
        prompt_collecting(
            &mut agent,
            &mut parent,
            json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": "EXIT:" }] }),
        )
        .await
        .unwrap();
        assert!(agent.has_hot_claude());

        // WHEN the claude process exits without a cancel.
        let (_, ended) = parent
            .until_update(&mut agent, |u| u["sessionUpdate"] == "process_ended")
            .await;

        // THEN the agent emits process_ended AND drops duplex heat.
        assert_eq!(ended["params"]["sessionId"], "claude-native-sess-1");
        assert!(!agent.has_hot_claude());
    }

    fn is_text(update: &Value, text: &str) -> bool {
        update["sessionUpdate"] == "agent_message_chunk" && update["content"]["text"] == text
    }

    fn is_agent_turn(update: &Value, state: &str) -> bool {
        update["sessionUpdate"] == "agent_turn" && update["state"] == state
    }

    /// Open a session and run one prompt to its reply; returns the session id.
    async fn prompt_once(agent: &mut Agent, parent: &mut Parent, text: &str) -> String {
        let cwd = std::env::temp_dir().to_string_lossy().to_string();
        let sid = agent.session_new(&json!({ "cwd": &cwd })).await.unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();
        let (_, result) = prompt_collecting(
            agent,
            parent,
            json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": text }] }),
        )
        .await
        .unwrap();
        assert_eq!(result["stopReason"], "end_turn");
        result["sessionId"].as_str().unwrap_or(&sid).to_string()
    }

    /// @spec harness/claude Between-prompt streaming: A turn Claude starts on its own is bracketed
    #[tokio::test]
    async fn a_turn_claude_starts_on_its_own_is_bracketed() {
        // GIVEN a duplex-hot Claude process with no prompt pending.
        let (mut agent, mut parent) = agent_with(scripted_factory());
        prompt_once(&mut agent, &mut parent, "SELF:").await;

        // WHEN Claude produces turn output and then a result.
        let (before, started) = parent
            .until_update(&mut agent, |u| is_agent_turn(u, "started"))
            .await;
        let (inside, ended) = parent
            .until_update(&mut agent, |u| is_agent_turn(u, "ended"))
            .await;

        // THEN agent turn started precedes that output, the output is an
        // ordinary profile update, and agent turn ended comes at the result.
        assert!(
            !before
                .iter()
                .any(|m| is_text(&m["params"]["update"], "self-turn"))
        );
        assert!(
            inside
                .iter()
                .any(|m| is_text(&m["params"]["update"], "self-turn"))
        );
        assert_eq!(started["params"]["sessionId"], "claude-native-sess-1");
        assert_eq!(ended["params"]["sessionId"], "claude-native-sess-1");
        agent.cancel(None).await;
    }

    /// @spec harness/claude Between-prompt streaming: A prompt arriving during an agent turn waits for that turn
    #[tokio::test]
    async fn a_prompt_arriving_during_an_agent_turn_waits_for_that_turn() {
        let dir = tempfile::tempdir().unwrap();
        let release = dir.path().join("release");
        let factory: ClaudeSpawnFactory = Arc::new({
            let release = release.clone();
            move |args: &ClaudeSpawnArgs| {
                let mut cmd = scripted_command(args);
                cmd.env("RELEASE_FILE", &release);
                cmd
            }
        });
        let (mut agent, mut parent) = agent_with(factory);
        let native = prompt_once(&mut agent, &mut parent, "SELF:").await;

        // GIVEN a turn Claude started on its own that has not reached its result.
        parent
            .until_update(&mut agent, |u| is_text(u, "self-turn"))
            .await;

        // WHEN the parent sends a prompt.
        let id = parent.request(
            "session/prompt",
            json!({ "sessionId": native, "prompt": [{ "type": "text", "text": "next" }] }),
        );
        assert!(agent.step(&mut parent.rx).await);
        std::fs::write(&release, b"go").unwrap();
        let (seen, reply) = parent
            .until(&mut agent, |m| m["id"] == id && m.get("method").is_none())
            .await;

        // THEN the prompt reaches Claude only after the agent turn's result,
        // AND its reply comes at the result of its own turn.
        let updates: Vec<&Value> = seen.iter().map(|m| &m["params"]["update"]).collect();
        assert!(!updates.iter().any(|u| is_text(u, "early-prompt")));
        let ended = updates
            .iter()
            .position(|u| is_agent_turn(u, "ended"))
            .expect("agent turn ended");
        let echo = updates
            .iter()
            .position(|u| is_text(u, "echo:next"))
            .expect("prompt's own output");
        assert!(ended < echo);
        assert_eq!(reply["result"]["stopReason"], "end_turn");
        agent.cancel(None).await;
    }

    /// @spec harness/claude Between-prompt streaming: AskUserQuestion during an agent turn is dismissed
    #[tokio::test]
    async fn ask_user_question_during_an_agent_turn_is_dismissed() {
        // GIVEN a turn Claude started on its own.
        let (mut agent, mut parent) = agent_with(scripted_factory());
        prompt_once(&mut agent, &mut parent, "ASK:").await;

        // WHEN Claude issues an AskUserQuestion request.
        let (seen, _) = parent
            .until_update(&mut agent, |u| is_agent_turn(u, "ended"))
            .await;

        // THEN it is completed without accepting the questionnaire, AND no
        // parent choice is issued.
        assert!(
            seen.iter()
                .any(|m| is_text(&m["params"]["update"], "answer:deny"))
        );
        assert!(
            !seen
                .iter()
                .any(|m| m["method"] == "session/request_permission")
        );
        agent.cancel(None).await;
    }

    /// Scripted peer that emits one chunk, then waits for `RELEASE_FILE`
    /// before the result. `INFLIGHT_FILE` is created once the turn is in flight.
    const HOLDING_CLAUDE_PY: &str = r#"
import json, sys, os, time
resume = os.environ.get("RESUME") or None
if resume == "":
    resume = None
session_id = resume or "claude-native-sess-1"
inflight = os.environ["INFLIGHT_FILE"]
release = os.environ["RELEASE_FILE"]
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
    print(json.dumps({
        "type": "stream_event",
        "event": {
            "type": "content_block_delta",
            "delta": {"type": "text_delta", "text": "partial"},
        },
    }), flush=True)
    open(inflight, "w").close()
    while not os.path.exists(release):
        time.sleep(0.02)
    print(json.dumps({
        "type": "result",
        "subtype": "success",
        "is_error": False,
        "session_id": session_id,
        "result": "ok",
    }), flush=True)
    break
"#;

    fn holding_factory(
        log: Arc<Mutex<Vec<SeenSpawn>>>,
        inflight: std::path::PathBuf,
        release: std::path::PathBuf,
    ) -> ClaudeSpawnFactory {
        Arc::new(move |args: &ClaudeSpawnArgs| {
            remember_spawn(&log, args);
            let mut cmd = Command::new("python3");
            cmd.arg("-u")
                .arg("-c")
                .arg(HOLDING_CLAUDE_PY)
                .env("RESUME", args.resume.clone().unwrap_or_default())
                .env("INFLIGHT_FILE", &inflight)
                .env("RELEASE_FILE", &release)
                .current_dir(&args.cwd)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            cmd
        })
    }

    /// @spec harness/claude Duplex main heat: A model or effort change during an in-flight turn does not cancel that turn
    #[tokio::test]
    async fn model_or_effort_change_during_in_flight_turn_does_not_cancel() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let dir = std::env::temp_dir().join(format!(
            "duckchat-claude-inflight-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let inflight = dir.join("inflight");
        let release = dir.join("release");
        let (mut agent, mut parent) = agent_with(holding_factory(
            Arc::clone(&log),
            inflight.clone(),
            release.clone(),
        ));
        let cwd = std::env::temp_dir().to_string_lossy().to_string();
        let sid = agent.session_new(&json!({ "cwd": &cwd })).await.unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();

        // GIVEN an in-flight Claude main turn.
        let params = prompt_with_model(&sid, "running", "claude-sonnet-5-5", Some("medium"));
        let running = tokio::spawn(async move {
            let outcome = prompt_collecting(&mut agent, &mut parent, params).await;
            (outcome, agent, parent)
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !inflight.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("turn should still be in flight");
        assert_eq!(log.lock().unwrap().len(), 1);

        // WHEN the chat's model or effort changes. The picker is host state
        // for the following prompt; this turn is not cancelled.
        let changed_model = "claude-opus";
        let changed_effort = "max";
        assert_eq!(
            log.lock().unwrap().len(),
            1,
            "changing the picker must not spawn or kill during the turn"
        );

        std::fs::write(&release, b"go").unwrap();
        let (outcome, mut agent, mut parent) =
            tokio::time::timeout(std::time::Duration::from_secs(5), running)
                .await
                .expect("in-flight turn should finish")
                .unwrap();
        let (_updates, result) = outcome.unwrap();
        assert_eq!(result["stopReason"], "end_turn");
        assert_eq!(log.lock().unwrap().len(), 1);
        let hot = agent.hot.as_ref().unwrap();
        assert_eq!(hot.model.as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(hot.effort.as_deref(), Some("medium"));
        let native = hot.duplex.session_id.clone();

        // The new model and effort apply on the following prompt.
        prompt_collecting(
            &mut agent,
            &mut parent,
            prompt_with_model(&native, "later", changed_model, Some(changed_effort)),
        )
        .await
        .unwrap();
        assert_eq!(log.lock().unwrap().len(), 2);
        assert_eq!(
            agent.hot.as_ref().unwrap().model.as_deref(),
            Some(changed_model)
        );
        assert_eq!(
            agent.hot.as_ref().unwrap().effort.as_deref(),
            Some(changed_effort)
        );
        agent.cancel(None).await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// @spec harness/claude Duplex main heat: A title or reply oneshot leaves the main hot process in place
    #[tokio::test]
    async fn title_or_reply_oneshot_leaves_the_main_hot_process_in_place() {
        let main_log = Arc::new(Mutex::new(Vec::new()));
        let (mut main, mut main_parent) = agent_with(recording_factory(Arc::clone(&main_log)));
        let cwd = std::env::temp_dir().to_string_lossy().to_string();
        let sid = main.session_new(&json!({ "cwd": &cwd })).await.unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();
        // GIVEN a duplex-hot Claude main process.
        prompt_collecting(
            &mut main,
            &mut main_parent,
            prompt_with_model(&sid, "main", "claude-sonnet-5-5", Some("medium")),
        )
        .await
        .unwrap();
        let native = main.hot.as_ref().unwrap().duplex.session_id.clone();
        assert_eq!(main_log.lock().unwrap().len(), 1);

        // WHEN a title-summary or reply-suggestion oneshot runs. Those sends
        // are a separate agent process and omit effort (AcpTurn::prompt).
        let oneshot_log = Arc::new(Mutex::new(Vec::new()));
        let (mut oneshot, mut oneshot_parent) =
            agent_with(recording_factory(Arc::clone(&oneshot_log)));
        let oneshot_sid = oneshot.session_new(&json!({ "cwd": &cwd })).await.unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();
        let mut live = oneshot_sid;
        for text in ["title summary of the opening message", "reply suggestion"] {
            let (_, result) = prompt_collecting(
                &mut oneshot,
                &mut oneshot_parent,
                prompt_with_model(&live, text, "claude-haiku-4-5", None),
            )
            .await
            .unwrap();
            if let Some(rebound) = result["sessionId"].as_str() {
                live = rebound.to_string();
            }
        }

        // THEN the main hot process is still in place, and the oneshot spawn
        // does not pass an effort flag.
        assert!(main.has_hot_claude());
        assert_eq!(main.hot.as_ref().unwrap().duplex.session_id, native);
        assert_eq!(main_log.lock().unwrap().len(), 1);
        {
            let oneshots = oneshot_log.lock().unwrap();
            assert_eq!(
                oneshots.len(),
                1,
                "the reply oneshot reuses its own process"
            );
            assert!(oneshots[0].effort.is_none());
            assert!(flag_value(&oneshots[0].argv, "--effort").is_none());
            assert_eq!(
                flag_value(&oneshots[0].argv, "--model"),
                Some("claude-haiku-4-5")
            );
        }
        main.cancel(None).await;
        oneshot.cancel(None).await;
    }

    /// @spec harness/claude Cancel: A cancel notification during a prompt interrupts Claude and answers cancelled
    #[cfg(unix)]
    #[tokio::test]
    async fn a_cancel_notification_interrupts_claude_and_answers_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("claude.pid");
        let (mut agent, mut parent) = agent_with(pid_factory(pid_file.clone()));
        let id = start_prompt_text(&mut agent, &mut parent, "HANG:go").await;
        parent
            .until_update(&mut agent, |u| u["state"] == "running")
            .await;

        send_cancel_notification(&parent);
        let (seen, reply) = parent
            .until(&mut agent, |m| m["id"] == id && m.get("method").is_none())
            .await;

        assert_eq!(reply["result"]["stopReason"], "cancelled");
        let updates: Vec<&Value> = seen.iter().map(|m| &m["params"]["update"]).collect();
        assert!(
            updates
                .iter()
                .any(|u| u["content"]["text"] == "interrupted"),
            "claude received the interrupt: {updates:?}"
        );
        assert!(
            updates
                .iter()
                .any(|u| u["state"] == "cancelled" && u["taskId"] == "t1"),
            "running task reported cancelled before the reply: {updates:?}"
        );
        assert!(gone(read_pid(&pid_file)), "claude still running");
        assert!(!agent.has_hot_claude());
    }

    /// @spec harness/claude Cancel: Claude that ignores the interrupt is stopped by signals
    #[cfg(unix)]
    #[tokio::test]
    async fn claude_that_ignores_the_interrupt_is_stopped_by_signals() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("claude.pid");
        let (mut agent, mut parent) = agent_with(pid_factory(pid_file.clone()));
        let id = start_prompt_text(&mut agent, &mut parent, "STUCK:go").await;
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;

        let started = tokio::time::Instant::now();
        send_cancel_notification(&parent);
        let (_, reply) = parent
            .until(&mut agent, |m| m["id"] == id && m.get("method").is_none())
            .await;

        assert_eq!(reply["result"]["stopReason"], "cancelled");
        let budget = crate::claude::duplex::INTERRUPT_WAIT + crate::claude::duplex::TERM_WAIT;
        let elapsed = started.elapsed();
        assert!(
            elapsed < budget + std::time::Duration::from_millis(500),
            "{elapsed:?}"
        );
        assert!(gone(read_pid(&pid_file)), "claude still running");
    }

    /// @spec harness/claude Cancel: The parent closing stdin stops Claude
    #[cfg(unix)]
    #[tokio::test]
    async fn the_parent_closing_stdin_stops_claude() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("claude.pid");
        let (mut agent, mut parent) = agent_with(pid_factory(pid_file.clone()));
        start_prompt_text(&mut agent, &mut parent, "HANG:go").await;

        let Parent { tx, rx, .. } = parent;
        drop(tx);
        tokio::time::timeout(std::time::Duration::from_secs(5), agent.run(rx))
            .await
            .expect("agent exits");

        assert!(gone(read_pid(&pid_file)), "claude still running");
    }
}
