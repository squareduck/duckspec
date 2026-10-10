//! ACP agent state: sessions, process-hot app-server, prompt orchestration.
//!
//! `session/new` always opens a Codex thread immediately so the ACP session id
//! is the real `thread.id`. One app-server child stays process-hot across main
//! turns until cancel stops it. Parent lines keep arriving while a turn
//! streams, so a `session/cancel` (or the parent closing stdin) interrupts the
//! turn instead of waiting for it to finish.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;

use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::codex::ask_user::{
    UserInputDecision, decision_from_parent_result, decode_user_input, merge_answers,
    permission_request_params,
};
use crate::codex::{
    AppServer, AppServerError, CodexSpawnFactory, TurnStreamEvent, acp_prompt_to_turn_input,
    default_spawn_factory, map_notification,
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

impl From<AppServerError> for AgentError {
    fn from(e: AppServerError) -> Self {
        match e {
            AppServerError::SessionNotFound(m) => AgentError::SessionNotFound(m),
            AppServerError::Spawn(m) | AppServerError::Process(m) | AppServerError::Protocol(m) => {
                AgentError::Process(m)
            }
        }
    }
}

/// Whole parent stdin lines, fed by the main loop's reader task. `None` from
/// `recv` means the parent closed stdin.
pub(crate) type ParentLines = mpsc::UnboundedReceiver<String>;

/// Session table + optional process-hot app-server.
pub(crate) struct Agent {
    /// Known ACP session handles (Codex thread ids).
    sessions: HashSet<String>,
    /// Process-hot app-server, if any.
    hot: Option<AppServer>,
    /// Spawn factory for official (or scripted) `codex app-server`.
    factory: CodexSpawnFactory,
    /// In-flight `(thread_id, turn_id)` so cancel can interrupt it.
    in_flight: Option<(String, String)>,
    /// Parent messages that arrived mid-turn, handled once the turn ends.
    deferred: VecDeque<String>,
}

impl Agent {
    pub(crate) fn new() -> Self {
        Self::with_factory(default_spawn_factory())
    }

    pub(crate) fn with_factory(factory: CodexSpawnFactory) -> Self {
        Self {
            sessions: HashSet::new(),
            hot: None,
            factory,
            in_flight: None,
            deferred: VecDeque::new(),
        }
    }

    /// The oldest parent line deferred during a turn, to dispatch before
    /// reading stdin again.
    pub(crate) fn next_deferred(&mut self) -> Option<String> {
        self.deferred.pop_front()
    }

    /// Test helper: factory that counts app-server spawns.
    #[cfg(test)]
    pub(crate) fn with_counting_factory(
        factory: CodexSpawnFactory,
        counter: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> Self {
        Self::with_factory(crate::codex::counting_factory(factory, counter))
    }

    #[cfg(test)]
    pub(crate) fn has_hot_app_server(&mut self) -> bool {
        self.hot.as_mut().is_some_and(|h| h.alive())
    }

    /// ACP `initialize` result: protocol version, loadSession, and models from
    /// live `model/list` (via a short-lived app-server). Empty when discovery
    /// fails so the host does not offer unusable Codex models.
    pub(crate) async fn initialize(&self) -> Value {
        let live = crate::models::discover_live_models(&self.factory).await;
        if let Err(ref e) = live {
            tracing::warn!("codex model live discovery failed, advertising no models: {e}");
        }
        let models = crate::models::resolve_advertised_models(live);
        crate::models::initialize_result(&models)
    }

    /// Open a new session: ensure heat, `thread/start`, return thread id.
    pub(crate) async fn session_new(&mut self, params: &Value) -> Result<Value, AgentError> {
        let cwd = cwd_from_params(params);
        let model = model_from_params(params);

        self.ensure_hot().await?;
        let hot = self.hot.as_mut().expect("ensure_hot leaves hot set");
        let thread_id = hot
            .thread_start(&cwd.to_string_lossy(), model.as_deref())
            .await?;
        self.sessions.insert(thread_id.clone());
        Ok(json!({ "sessionId": thread_id }))
    }

    /// Resume a session: ensure heat, `thread/resume`, missing → session-not-found.
    pub(crate) async fn session_load(&mut self, params: &Value) -> Result<Value, AgentError> {
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| AgentError::InvalidParams("session/load missing sessionId".into()))?
            .to_string();
        self.ensure_hot().await?;
        let hot = self.hot.as_mut().expect("ensure_hot leaves hot set");
        match hot.thread_resume(&session_id).await {
            Ok(id) => {
                self.sessions.insert(id);
                Ok(json!({}))
            }
            Err(e) if e.is_session_not_found() => Err(AgentError::SessionNotFound(e.to_string())),
            Err(e) => Err(e.into()),
        }
    }

    /// Run a prompt on an existing session id (thread id).
    ///
    /// `parent` / `write_acp` bridge mid-turn `item/tool/requestUserInput` to
    /// parent `session/request_permission` (product options) and carry a
    /// mid-turn `session/cancel`.
    pub(crate) async fn run_prompt<W>(
        &mut self,
        params: &Value,
        on_update: &mut (dyn FnMut(Value) + Send),
        parent: &mut ParentLines,
        write_acp: &mut W,
    ) -> Result<Value, AgentError>
    where
        W: FnMut(Value) -> Result<(), AgentError> + Send,
    {
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| AgentError::InvalidParams("session/prompt missing sessionId".into()))?
            .to_string();
        let model = model_from_params(params);
        let mut turn_input = acp_prompt_to_turn_input(params);

        // Ensure heat; if we had to respawn, rejoin the thread before turning.
        let hot_alive = self.hot.as_mut().is_some_and(|h| h.alive());
        let need_resume = !hot_alive || !self.sessions.contains(&session_id);
        self.ensure_hot().await?;
        if need_resume || !self.sessions.contains(&session_id) {
            let hot = self.hot.as_mut().expect("hot after ensure");
            match hot.thread_resume(&session_id).await {
                Ok(id) => {
                    self.sessions.insert(id);
                }
                Err(e) if e.is_session_not_found() => {
                    turn_input.cleanup();
                    return Err(AgentError::SessionNotFound(e.to_string()));
                }
                Err(e) => {
                    turn_input.cleanup();
                    return Err(e.into());
                }
            }
        } else {
            self.sessions.insert(session_id.clone());
        }

        let result = self
            .run_turn_stream(
                &session_id,
                turn_input.blocks.clone(),
                model.as_deref(),
                on_update,
                parent,
                write_acp,
            )
            .await;
        turn_input.cleanup();
        result
    }

    async fn run_turn_stream<W>(
        &mut self,
        session_id: &str,
        input: Vec<Value>,
        model: Option<&str>,
        on_update: &mut (dyn FnMut(Value) + Send),
        parent: &mut ParentLines,
        write_acp: &mut W,
    ) -> Result<Value, AgentError>
    where
        W: FnMut(Value) -> Result<(), AgentError> + Send,
    {
        let hot = self.hot.as_mut().expect("hot after ensure");
        let turn_id = match hot.turn_start(session_id, input, model).await {
            Ok(id) => id,
            Err(e) => {
                self.in_flight = None;
                return Err(e.into());
            }
        };
        self.in_flight = Some((session_id.to_string(), turn_id.clone()));
        let mut next_parent_id = 10_000u64;

        let outcome = loop {
            let event = tokio::select! {
                event = hot.next_stream_event() => event,
                line = parent.recv() => {
                    match mid_turn_line(line, write_acp, &mut self.deferred) {
                        MidTurn::Cancel => break Ok(None),
                        MidTurn::Handled | MidTurn::Response(_) => continue,
                    }
                }
            };
            match event {
                Ok(TurnStreamEvent::UserInput(need)) => {
                    let decision = service_parent_choice(
                        &need.params,
                        session_id,
                        parent,
                        write_acp,
                        &mut self.deferred,
                        &mut next_parent_id,
                    )
                    .await;
                    let (decision, cancelled) = match decision {
                        Ok(Some(d)) => (d, false),
                        Ok(None) => (UserInputDecision::Cancelled, true),
                        Err(e) => break Err(e),
                    };
                    if let Err(e) = hot.complete_user_input(&need.rpc_id, &decision).await {
                        break Err(e.into());
                    }
                    if cancelled {
                        break Ok(None);
                    }
                }
                Ok(TurnStreamEvent::Notification(ev)) => {
                    for update in map_notification(&ev, session_id) {
                        on_update(update);
                    }
                    if ev.get("method").and_then(Value::as_str) == Some("turn/completed") {
                        let completed_id = ev
                            .pointer("/params/turn/id")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if completed_id == turn_id || completed_id.is_empty() {
                            break Ok(Some(json!({ "stopReason": "end_turn" })));
                        }
                    }
                }
                Err(e) => break Err(e.into()),
            }
        };
        match outcome {
            Ok(Some(result)) => {
                self.in_flight = None;
                Ok(result)
            }
            Ok(None) => {
                self.stop_hot(&mut |ev| {
                    for update in map_notification(&ev, session_id) {
                        on_update(update);
                    }
                })
                .await;
                Ok(json!({ "stopReason": "cancelled" }))
            }
            Err(e) => {
                self.in_flight = None;
                Err(e)
            }
        }
    }

    /// Cancel outside a streaming turn (idle notification, parent EOF): stop
    /// the app-server, interrupting a tracked turn first.
    pub(crate) async fn cancel(&mut self, _session_id: Option<&str>) {
        self.stop_hot(&mut |_| {}).await;
    }

    /// End process heat: interrupt the in-flight turn (if any), then stop the
    /// app-server.
    async fn stop_hot(&mut self, on_notification: &mut (dyn FnMut(Value) + Send)) {
        let in_flight = self.in_flight.take();
        if let Some(mut hot) = self.hot.take() {
            if let Some((thread_id, turn_id)) = in_flight {
                hot.interrupt_turn(&thread_id, &turn_id, on_notification)
                    .await;
            }
            hot.stop().await;
        }
    }

    async fn ensure_hot(&mut self) -> Result<(), AgentError> {
        let dead = match self.hot.as_mut() {
            Some(h) => !h.alive(),
            None => true,
        };
        if dead {
            if let Some(old) = self.hot.take() {
                old.stop().await;
            }
            self.in_flight = None;
            let server = AppServer::connect(&self.factory).await?;
            self.hot = Some(server);
            // Process restart: prior in-memory session membership is invalid
            // until re-resumed/started on the new process.
            self.sessions.clear();
        }
        Ok(())
    }
}

fn cwd_from_params(params: &Value) -> PathBuf {
    params
        .get("cwd")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

fn model_from_params(params: &Value) -> Option<String> {
    params
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// What a parent line seen mid-turn means for the turn.
enum MidTurn {
    /// `session/cancel`, or the parent closed stdin.
    Cancel,
    /// A response (`id`, no `method`) for the caller to match.
    Response(Value),
    /// Deferred until the turn ends, or dropped as malformed.
    Handled,
}

/// Sort a parent line seen mid-turn. The request form of `session/cancel` is
/// acknowledged; any other host message is deferred so it is still handled,
/// in order, once the turn ends.
fn mid_turn_line<W>(
    line: Option<String>,
    write_acp: &mut W,
    deferred: &mut VecDeque<String>,
) -> MidTurn
where
    W: FnMut(Value) -> Result<(), AgentError> + Send,
{
    let Some(line) = line else {
        return MidTurn::Cancel;
    };
    let Ok(msg) = serde_json::from_str::<Value>(&line) else {
        return MidTurn::Handled;
    };
    match msg.get("method").and_then(Value::as_str) {
        Some("session/cancel") => {
            if let Some(id) = msg.get("id") {
                let _ = write_acp(json!({ "jsonrpc": "2.0", "id": id, "result": {} }));
            }
            MidTurn::Cancel
        }
        Some(_) => {
            deferred.push_back(line);
            MidTurn::Handled
        }
        None => MidTurn::Response(msg),
    }
}

/// Issue parent `session/request_permission` for each question and merge
/// answers. Any declined question declines the whole questionnaire; a cancel
/// returns `None` so the caller stops the turn.
async fn service_parent_choice<W>(
    user_input_params: &Value,
    session_id: &str,
    parent: &mut ParentLines,
    write_acp: &mut W,
    deferred: &mut VecDeque<String>,
    next_id: &mut u64,
) -> Result<Option<UserInputDecision>, AgentError>
where
    W: FnMut(Value) -> Result<(), AgentError> + Send,
{
    let questions = decode_user_input(user_input_params);
    if questions.is_empty() {
        return Ok(Some(UserInputDecision::Cancelled));
    }
    let tool_call_id = user_input_params
        .get("itemId")
        .and_then(Value::as_str)
        .unwrap_or("user-input");

    let mut parts: Vec<Value> = Vec::with_capacity(questions.len());
    for q in &questions {
        let call_id = format!("{tool_call_id}:{}", q.id);
        let perm_params =
            permission_request_params(session_id, &call_id, q.question.as_deref(), &q.options);

        let req_id = *next_id;
        *next_id += 1;
        let request = json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": "session/request_permission",
            "params": perm_params,
        });
        write_acp(request)?;

        // Read parent lines until the response for this request id.
        let decision = loop {
            let msg = match mid_turn_line(parent.recv().await, write_acp, deferred) {
                MidTurn::Cancel => return Ok(None),
                MidTurn::Handled => continue,
                MidTurn::Response(msg) => msg,
            };
            let id_match = match msg.get("id") {
                Some(Value::Number(n)) => n.as_u64() == Some(req_id),
                Some(Value::String(s)) => s.parse::<u64>().ok() == Some(req_id),
                _ => false,
            };
            if !id_match {
                continue;
            }
            if let Some(result) = msg.get("result") {
                break decision_from_parent_result(result, &q.id, &q.options);
            }
            // Parent error → decline questionnaire.
            break UserInputDecision::Cancelled;
        };

        match decision {
            UserInputDecision::Cancelled => return Ok(Some(UserInputDecision::Cancelled)),
            UserInputDecision::Accepted { answers } => parts.push(answers),
        }
    }

    Ok(Some(UserInputDecision::Accepted {
        answers: merge_answers(parts),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::CodexSpawnFactory;
    use std::process::Stdio;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    use tokio::process::Command;

    /// Scripted `codex` peer: argv is ignored; speaks App Server JSON-RPC on stdio.
    const SCRIPTED_CODEX_PY: &str = r#"
import json, os, signal, sys, time

if os.environ.get("PID_FILE"):
    with open(os.environ["PID_FILE"], "w") as f:
        f.write(str(os.getpid()))

def reply(id, result):
    print(json.dumps({"id": id, "result": result}), flush=True)

def err(id, message):
    print(json.dumps({"id": id, "error": {"code": -32600, "message": message}}), flush=True)

threads = set()
turn_n = 0
policy_rejected = False
# (thread id, turn id) of a turn held open until interrupted.
hanging = None

def say(tid, turn_id, text):
    print(json.dumps({
        "method": "item/agentMessage/delta",
        "params": {"threadId": tid, "turnId": turn_id, "itemId": "msg-x", "delta": text},
    }), flush=True)

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    try:
        msg = json.loads(line)
    except Exception:
        continue
    method = msg.get("method")
    mid = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        reply(mid, {
            "userAgent": "fake-codex",
            "codexHome": "/tmp",
            "platformFamily": "unix",
            "platformOs": "macos",
        })
    elif method == "initialized":
        pass
    elif method == "model/list":
        reply(mid, {
            "data": [
                {"id": "gpt-5.4", "displayName": "GPT-5.4", "hidden": False},
                {"id": "gpt-5.4-mini", "displayName": "GPT-5.4-Mini", "hidden": False},
            ],
            "nextCursor": None,
        })
    elif method == "thread/start":
        tid = f"thread-{len(threads)+1}"
        threads.add(tid)
        thread = {
            "id": tid,
            "sessionId": tid,
            "cliVersion": "0",
            "createdAt": 0,
            "updatedAt": 0,
            "cwd": params.get("cwd") or "/tmp",
            "ephemeral": False,
            "modelProvider": "openai",
            "preview": "",
            "source": "test",
            "status": {"type": "idle"},
            "turns": [],
        }
        reply(mid, {
            "thread": thread,
            "model": params.get("model") or "gpt-test",
            "modelProvider": "openai",
            "cwd": thread["cwd"],
            "approvalPolicy": "never",
            "approvalsReviewer": "user",
            "sandbox": {"type": "dangerFullAccess"},
        })
        print(json.dumps({"method": "thread/started", "params": {"thread": thread}}), flush=True)
    elif method == "thread/resume":
        tid = params.get("threadId") or ""
        if tid == "missing-session-id" or tid.startswith("missing-"):
            err(mid, f"no rollout found for thread id {tid}")
            continue
        threads.add(tid)
        thread = {
            "id": tid,
            "sessionId": tid,
            "cliVersion": "0",
            "createdAt": 0,
            "updatedAt": 0,
            "cwd": "/tmp",
            "ephemeral": False,
            "modelProvider": "openai",
            "preview": "",
            "source": "test",
            "status": {"type": "idle"},
            "turns": [],
        }
        reply(mid, {
            "thread": thread,
            "model": "gpt-test",
            "modelProvider": "openai",
            "cwd": "/tmp",
            "approvalPolicy": "never",
            "approvalsReviewer": "user",
            "sandbox": {"type": "dangerFullAccess"},
        })
    elif method == "turn/start":
        turn_n += 1
        tid = params.get("threadId") or ""
        inputs = params.get("input") or []
        if (not policy_rejected
                and any(block.get("text") == "reject-policy" for block in inputs if isinstance(block, dict))):
            policy_rejected = True
            err(mid, "sandbox policy rejected")
            continue
        turn_id = f"turn-{turn_n}"
        turn = {"id": turn_id, "items": [], "status": "inProgress"}
        reply(mid, {"turn": turn})
        print(json.dumps({
            "method": "turn/started",
            "params": {"threadId": tid, "turn": turn},
        }), flush=True)
        texts = [b.get("text") for b in inputs if isinstance(b, dict)]
        if "STUCK" in texts:
            # Ignore interrupts, SIGTERM, and stdin closing.
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
            while True:
                time.sleep(1)
        if "HANG" in texts or "ASK" in texts:
            hanging = (tid, turn_id)
            if "ASK" in texts:
                print(json.dumps({
                    "id": 900,
                    "method": "item/tool/requestUserInput",
                    "params": {"threadId": tid, "turnId": turn_id, "itemId": "ask-1",
                               "questions": [{"id": "q1", "question": "Pick",
                                              "options": [{"label": "A"}, {"label": "B"}]}]},
                }), flush=True)
            continue
        # Stream assistant text before completion so profile updates are live.
        print(json.dumps({
            "method": "item/agentMessage/delta",
            "params": {
                "threadId": tid,
                "turnId": turn_id,
                "itemId": "msg-1",
                "delta": json.dumps(params.get("sandboxPolicy")),
            },
        }), flush=True)
        print(json.dumps({
            "method": "thread/tokenUsage/updated",
            "params": {
                "threadId": tid,
                "turnId": turn_id,
                "tokenUsage": {
                    "last": {
                        "inputTokens": 1,
                        "cachedInputTokens": 0,
                        "outputTokens": 1,
                        "reasoningOutputTokens": 0,
                        "totalTokens": 2,
                    },
                    "total": {
                        "inputTokens": 1,
                        "cachedInputTokens": 0,
                        "outputTokens": 1,
                        "reasoningOutputTokens": 0,
                        "totalTokens": 2,
                    },
                },
            },
        }), flush=True)
        turn_done = {"id": turn_id, "items": [], "status": "completed"}
        print(json.dumps({
            "method": "turn/completed",
            "params": {"threadId": tid, "turn": turn_done},
        }), flush=True)
    elif method == "turn/interrupt":
        reply(mid, {})
        if hanging:
            tid, turn_id = hanging
            hanging = None
            say(tid, turn_id, "interrupted")
            print(json.dumps({
                "method": "turn/completed",
                "params": {"threadId": tid,
                           "turn": {"id": turn_id, "items": [], "status": "interrupted"}},
            }), flush=True)
    elif mid == 900:
        # The host's answer to the user-input request.
        tid, turn_id = hanging
        say(tid, turn_id, "user-input:" + ("declined" if "error" in msg else "accepted"))
    elif mid is not None:
        err(mid, f"unknown method {method}")
"#;

    fn scripted_command() -> Command {
        let mut cmd = Command::new("python3");
        cmd.arg("-u")
            .arg("-c")
            .arg(SCRIPTED_CODEX_PY)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        cmd
    }

    fn scripted_factory() -> CodexSpawnFactory {
        Arc::new(scripted_command)
    }

    /// Scripted app-server that writes its pid to `pid_file`.
    fn pid_factory(pid_file: std::path::PathBuf) -> CodexSpawnFactory {
        Arc::new(move || {
            let mut cmd = scripted_command();
            cmd.env("PID_FILE", &pid_file);
            cmd
        })
    }

    /// True once the process in `pid_file` no longer exists.
    #[cfg(unix)]
    fn gone(pid_file: &std::path::Path) -> bool {
        let pid: i32 = std::fs::read_to_string(pid_file).unwrap().parse().unwrap();
        // SAFETY: signal 0 only probes for existence.
        unsafe { libc::kill(pid, 0) != 0 }
    }

    fn cancel_notification() -> String {
        json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": "any" } })
            .to_string()
    }

    /// Run a prompt whose parent lines come from `parent`; every line the
    /// agent writes to the parent goes to `written`.
    async fn prompt_with_parent(
        agent: &mut Agent,
        session_id: &str,
        text: &str,
        parent: &mut ParentLines,
        written: mpsc::UnboundedSender<Value>,
    ) -> (Result<Value, AgentError>, Vec<Value>) {
        let mut updates = Vec::new();
        let mut sink = |u: Value| updates.push(u);
        let mut write = |m: Value| -> Result<(), AgentError> {
            let _ = written.send(m);
            Ok(())
        };
        let result = agent
            .run_prompt(
                &json!({
                    "sessionId": session_id,
                    "prompt": [{ "type": "text", "text": text }],
                }),
                &mut sink,
                parent,
                &mut write,
            )
            .await;
        (result, updates)
    }

    async fn prompt_with_updates(
        agent: &mut Agent,
        session_id: &str,
        text: &str,
    ) -> Result<(Value, Vec<Value>), AgentError> {
        // The sender stays alive so the parent never reads as closed.
        let (_parent_tx, mut parent) = mpsc::unbounded_channel();
        let (written, _) = mpsc::unbounded_channel();
        let (result, updates) =
            prompt_with_parent(agent, session_id, text, &mut parent, written).await;
        Ok((result?, updates))
    }

    async fn prompt_ok(agent: &mut Agent, session_id: &str, text: &str) -> Value {
        prompt_with_updates(agent, session_id, text)
            .await
            .unwrap()
            .0
    }

    fn sandbox_policy(updates: &[Value]) -> Value {
        let text = updates
            .iter()
            .find_map(|update| {
                update
                    .pointer("/update/content/text")
                    .and_then(Value::as_str)
            })
            .expect("scripted app-server emits sandbox policy as assistant text");
        serde_json::from_str(text).expect("sandbox policy JSON")
    }

    /// Profile updates are delivered while the turn runs (not only after stop).
    #[tokio::test]
    async fn profile_updates_stream_during_turn() {
        let mut agent = Agent::with_factory(scripted_factory());
        let sid = agent
            .session_new(&json!({ "cwd": std::env::temp_dir().to_string_lossy() }))
            .await
            .unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();

        let saw_before_return = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let returned = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&saw_before_return);
        let done = Arc::clone(&returned);
        let mut sink = move |u: Value| {
            if u["update"]["sessionUpdate"] == "agent_message_chunk" {
                assert!(
                    !done.load(AtomicOrdering::SeqCst),
                    "session/update must arrive before prompt result"
                );
                flag.store(true, AtomicOrdering::SeqCst);
            }
        };
        let (_parent_tx, mut parent) = mpsc::unbounded_channel();
        let mut write = |_m: Value| -> Result<(), AgentError> { Ok(()) };
        let result = agent
            .run_prompt(
                &json!({
                    "sessionId": sid,
                    "prompt": [{ "type": "text", "text": "stream-me" }],
                }),
                &mut sink,
                &mut parent,
                &mut write,
            )
            .await
            .unwrap();
        returned.store(true, AtomicOrdering::SeqCst);
        assert_eq!(result["stopReason"], "end_turn");
        assert!(
            saw_before_return.load(AtomicOrdering::SeqCst),
            "expected live agent_message_chunk during turn"
        );
        agent.cancel(None).await;
    }

    #[tokio::test]
    async fn initialize_advertises_models_from_model_list() {
        let agent = Agent::with_factory(scripted_factory());
        let init = agent.initialize().await;
        let available = init
            .pointer("/_meta/modelState/availableModels")
            .and_then(Value::as_array)
            .expect("availableModels");
        assert!(
            !available.is_empty(),
            "initialize must advertise models, got {init}"
        );
        assert_eq!(available[0]["modelId"], "gpt-5.4");
        assert_eq!(available[0]["name"], "GPT-5.4");
        assert_eq!(available[1]["modelId"], "gpt-5.4-mini");
        // Discovery uses a short-lived process and must not leave heat.
        // (initialize takes &self; heat is only via session_new path)
    }

    /// Agent binary is up; official app-server spawn fails → no models advertised,
    /// and a session open fails with a process error (typed, not panic).
    ///
    /// @spec harness/openai-codex Graceful unavailability: A missing agent or backend yields no models and a turn error
    #[tokio::test]
    async fn backend_down_initialize_advertises_no_models() {
        let factory: CodexSpawnFactory = Arc::new(|| {
            let mut cmd = Command::new("/nonexistent/codex-app-server-does-not-exist");
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            cmd
        });
        let mut agent = Agent::with_factory(factory);
        let init = agent.initialize().await;
        let available = init
            .pointer("/_meta/modelState/availableModels")
            .and_then(Value::as_array)
            .expect("availableModels array present even when empty");
        assert!(
            available.is_empty(),
            "missing backend must not advertise curated models, got {init}"
        );
        let open = agent
            .session_new(&json!({ "cwd": std::env::temp_dir().to_string_lossy() }))
            .await;
        assert!(
            matches!(open, Err(AgentError::Process(_))),
            "missing backend must fail the turn with a typed process error, got {open:?}"
        );
    }

    /// @spec harness/openai-codex Session lifecycle and thread ids: A turn without a prior session opens a new session and surfaces a Codex thread id
    #[tokio::test]
    async fn turn_without_prior_session_surfaces_thread_id() {
        let mut agent = Agent::with_factory(scripted_factory());
        let created = agent
            .session_new(&json!({ "cwd": std::env::temp_dir().to_string_lossy() }))
            .await
            .unwrap();
        let sid = created["sessionId"].as_str().unwrap().to_string();
        assert!(
            sid.starts_with("thread-"),
            "session/new must surface Codex thread id, got {sid}"
        );

        let result = prompt_ok(&mut agent, &sid, "hi").await;
        assert_eq!(result["stopReason"], "end_turn");
        assert!(agent.has_hot_app_server());
        agent.cancel(None).await;
    }

    /// @spec harness/openai-codex Session lifecycle and thread ids: A turn with a prior session id resumes that id
    #[tokio::test]
    async fn turn_with_prior_session_resumes_id() {
        let mut agent = Agent::with_factory(scripted_factory());
        let cwd = std::env::temp_dir().to_string_lossy().to_string();
        let created = agent.session_new(&json!({ "cwd": cwd })).await.unwrap();
        let sid = created["sessionId"].as_str().unwrap().to_string();
        prompt_ok(&mut agent, &sid, "first").await;
        agent.cancel(None).await;
        assert!(!agent.has_hot_app_server());

        // Cold load + prompt rejoin the same thread id.
        let mut agent = Agent::with_factory(scripted_factory());
        agent
            .session_load(&json!({
                "sessionId": &sid,
                "cwd": std::env::temp_dir().to_string_lossy(),
            }))
            .await
            .unwrap();
        prompt_ok(&mut agent, &sid, "resume").await;
        agent.cancel(None).await;
    }

    /// @spec harness/openai-codex Session lifecycle and thread ids: A failed load of a missing session surfaces session-not-found
    #[tokio::test]
    async fn failed_load_of_missing_session_is_not_found() {
        let mut agent = Agent::with_factory(scripted_factory());
        let err = agent
            .session_load(&json!({
                "sessionId": "missing-session-id",
                "cwd": std::env::temp_dir().to_string_lossy(),
            }))
            .await
            .unwrap_err();
        assert!(
            matches!(err, AgentError::SessionNotFound(_)),
            "expected SessionNotFound, got {err:?}"
        );
        let rpc = err.to_rpc_value();
        assert_eq!(rpc["data"]["code"], "FS_NOT_FOUND");
        agent.cancel(None).await;
    }

    /// @spec harness/openai-codex Full local access: Every turn receives full local access
    #[tokio::test]
    async fn every_turn_receives_full_local_access() {
        let mut agent = Agent::with_factory(scripted_factory());
        let sid = agent
            .session_new(&json!({ "cwd": std::env::temp_dir().to_string_lossy() }))
            .await
            .unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();

        for text in ["first", "second"] {
            let (_, updates) = prompt_with_updates(&mut agent, &sid, text).await.unwrap();
            assert_eq!(
                sandbox_policy(&updates),
                json!({ "type": "dangerFullAccess" })
            );
        }
        agent.cancel(None).await;
    }

    /// @spec harness/openai-codex Full local access: A resumed session reapplies full local access after restart
    #[tokio::test]
    async fn resumed_session_reapplies_full_local_access_after_restart() {
        let mut agent = Agent::with_factory(scripted_factory());
        let sid = agent
            .session_new(&json!({ "cwd": std::env::temp_dir().to_string_lossy() }))
            .await
            .unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();

        prompt_ok(&mut agent, &sid, "first").await;
        agent.cancel(Some(&sid)).await;
        assert!(!agent.has_hot_app_server());

        agent
            .session_load(&json!({
                "sessionId": &sid,
                "cwd": std::env::temp_dir().to_string_lossy(),
            }))
            .await
            .unwrap();
        let (_, resumed_updates) = prompt_with_updates(&mut agent, &sid, "resumed")
            .await
            .unwrap();
        assert_eq!(
            sandbox_policy(&resumed_updates),
            json!({ "type": "dangerFullAccess" })
        );
        agent.cancel(None).await;
    }

    /// @spec harness/openai-codex Full local access: A rejected full-access policy does not trigger a fallback
    #[tokio::test]
    async fn rejected_full_access_policy_does_not_trigger_fallback() {
        let mut agent = Agent::with_factory(scripted_factory());
        let sid = agent
            .session_new(&json!({ "cwd": std::env::temp_dir().to_string_lossy() }))
            .await
            .unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();

        let result = prompt_with_updates(&mut agent, &sid, "reject-policy").await;

        assert!(
            matches!(result, Err(AgentError::Process(ref message)) if message.contains("sandbox policy rejected")),
            "the first policy rejection must surface without a retry: {result:?}"
        );
        agent.cancel(None).await;
    }

    /// @spec harness/openai-codex App-server process heat: A second main turn reuses the app-server process when hot
    #[tokio::test]
    async fn second_main_turn_reuses_app_server() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut agent = Agent::with_counting_factory(scripted_factory(), Arc::clone(&counter));
        let cwd = std::env::temp_dir().to_string_lossy().to_string();
        let sid = agent.session_new(&json!({ "cwd": &cwd })).await.unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(counter.load(AtomicOrdering::SeqCst), 1);

        prompt_ok(&mut agent, &sid, "one").await;
        prompt_ok(&mut agent, &sid, "two").await;
        assert_eq!(
            counter.load(AtomicOrdering::SeqCst),
            1,
            "second turn must reuse process-hot app-server"
        );
        agent.cancel(None).await;
    }

    /// @spec harness/openai-codex App-server process heat: After cancel, a later turn may spawn again and resume a prior session id
    #[tokio::test]
    async fn after_cancel_later_turn_may_respawn_and_resume() {
        let counter = Arc::new(AtomicUsize::new(0));
        let mut agent = Agent::with_counting_factory(scripted_factory(), Arc::clone(&counter));
        let cwd = std::env::temp_dir().to_string_lossy().to_string();
        let sid = agent.session_new(&json!({ "cwd": &cwd })).await.unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string();
        prompt_ok(&mut agent, &sid, "before-cancel").await;
        agent.cancel(Some(&sid)).await;
        assert!(!agent.has_hot_app_server());

        prompt_ok(&mut agent, &sid, "after-cancel").await;
        assert!(
            counter.load(AtomicOrdering::SeqCst) >= 2,
            "cancel ends heat; later turn spawns again"
        );
        assert!(agent.has_hot_app_server());
        agent.cancel(None).await;
    }

    /// Open a session on `agent` and return its id.
    async fn open_session(agent: &mut Agent) -> String {
        agent
            .session_new(&json!({ "cwd": std::env::temp_dir().to_string_lossy() }))
            .await
            .unwrap()["sessionId"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn update_texts(updates: &[Value]) -> Vec<String> {
        updates
            .iter()
            .filter_map(|u| u.pointer("/update/content/text").and_then(Value::as_str))
            .map(str::to_string)
            .collect()
    }

    /// @spec harness/openai-codex Cancel: A cancel notification during a turn interrupts Codex and answers cancelled
    #[cfg(unix)]
    #[tokio::test]
    async fn a_cancel_notification_interrupts_codex_and_answers_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("codex.pid");
        let mut agent = Agent::with_factory(pid_factory(pid_file.clone()));
        let sid = open_session(&mut agent).await;
        let (parent_tx, mut parent) = mpsc::unbounded_channel();
        let (written, _) = mpsc::unbounded_channel();

        let ((result, updates), ()) = tokio::join!(
            prompt_with_parent(&mut agent, &sid, "HANG", &mut parent, written),
            async {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                parent_tx.send(cancel_notification()).unwrap();
            }
        );

        assert_eq!(result.unwrap()["stopReason"], "cancelled");
        assert!(
            update_texts(&updates).contains(&"interrupted".to_string()),
            "codex received turn/interrupt: {updates:?}"
        );
        assert!(gone(&pid_file), "app-server still running");
        assert!(!agent.has_hot_app_server());
    }

    #[tokio::test]
    async fn a_parent_request_mid_turn_is_deferred_until_the_turn_ends() {
        let mut agent = Agent::with_factory(scripted_factory());
        let sid = open_session(&mut agent).await;
        let (parent_tx, mut parent) = mpsc::unbounded_channel();
        let (written, _) = mpsc::unbounded_channel();
        let load = json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "session/load",
            "params": { "sessionId": sid },
        })
        .to_string();

        let ((result, _), ()) = tokio::join!(
            prompt_with_parent(&mut agent, &sid, "HANG", &mut parent, written),
            async {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                parent_tx.send(load.clone()).unwrap();
                parent_tx.send(cancel_notification()).unwrap();
            }
        );

        assert_eq!(result.unwrap()["stopReason"], "cancelled");
        assert_eq!(agent.next_deferred(), Some(load));
        assert_eq!(agent.next_deferred(), None);
    }

    /// @spec harness/openai-codex Cancel: A cancel during a structured question ends the questionnaire and the turn
    #[cfg(unix)]
    #[tokio::test]
    async fn a_cancel_during_a_structured_question_ends_questionnaire_and_turn() {
        let mut agent = Agent::with_factory(scripted_factory());
        let sid = open_session(&mut agent).await;
        let (parent_tx, mut parent) = mpsc::unbounded_channel();
        let (written, mut written_rx) = mpsc::unbounded_channel();

        let ((result, updates), ()) = tokio::join!(
            prompt_with_parent(&mut agent, &sid, "ASK", &mut parent, written),
            async {
                let request = written_rx.recv().await.expect("permission request");
                assert_eq!(request["method"], "session/request_permission");
                parent_tx.send(cancel_notification()).unwrap();
            }
        );

        assert_eq!(result.unwrap()["stopReason"], "cancelled");
        assert!(
            update_texts(&updates).contains(&"user-input:declined".to_string()),
            "questionnaire completed as cancelled: {updates:?}"
        );
    }

    /// @spec harness/openai-codex Cancel: An app-server that ignores the interrupt is stopped by signals
    #[cfg(unix)]
    #[tokio::test]
    async fn an_app_server_that_ignores_the_interrupt_is_stopped_by_signals() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("codex.pid");
        let mut agent = Agent::with_factory(pid_factory(pid_file.clone()));
        let sid = open_session(&mut agent).await;
        let (parent_tx, mut parent) = mpsc::unbounded_channel();
        let (written, _) = mpsc::unbounded_channel();

        let cancelled_at = std::sync::Mutex::new(None);
        let ((result, _), ()) = tokio::join!(
            prompt_with_parent(&mut agent, &sid, "STUCK", &mut parent, written),
            async {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                *cancelled_at.lock().unwrap() = Some(tokio::time::Instant::now());
                parent_tx.send(cancel_notification()).unwrap();
            }
        );

        assert_eq!(result.unwrap()["stopReason"], "cancelled");
        let elapsed = cancelled_at.lock().unwrap().unwrap().elapsed();
        let budget = crate::codex::INTERRUPT_WAIT + crate::codex::TERM_WAIT;
        assert!(
            elapsed < budget + std::time::Duration::from_millis(500),
            "{elapsed:?}"
        );
        assert!(gone(&pid_file), "app-server still running");
    }

    /// @spec harness/openai-codex Cancel: The parent closing stdin mid-turn stops Codex
    #[cfg(unix)]
    #[tokio::test]
    async fn the_parent_closing_stdin_mid_turn_stops_codex() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("codex.pid");
        let mut agent = Agent::with_factory(pid_factory(pid_file.clone()));
        let sid = open_session(&mut agent).await;
        let (parent_tx, mut parent) = mpsc::unbounded_channel::<String>();
        let (written, _) = mpsc::unbounded_channel();

        let ((result, _), ()) = tokio::join!(
            prompt_with_parent(&mut agent, &sid, "HANG", &mut parent, written),
            async move {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                drop(parent_tx);
            }
        );

        assert_eq!(result.unwrap()["stopReason"], "cancelled");
        assert!(gone(&pid_file), "app-server still running");
        // The main loop exits once the closed parent reads as `None`.
        assert!(parent.recv().await.is_none());
    }
}
