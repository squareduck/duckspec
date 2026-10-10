//! Shared process-hot main and oneshot ACP runtimes.
//!
//! Each runtime holds an optional long-lived [`AcpTurn`] child. `ensure_hot`
//! spawns + `initialize` once; subsequent work reuses the process. Every
//! teardown goes through [`AcpTurn::end`]; a dropped child (self-exit, dead
//! process) is swept by `AcpTurn`'s `Drop`. Oneshot rotates to a fresh ACP
//! session after each successful prompt (N=1) while keeping the process when
//! possible.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use futures::future::BoxFuture;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::cancel::CancelToken;
use crate::error::Error;
use crate::event::{AgentEvent, PendingUserChoices};
use crate::request::{TurnOutcome, TurnRequest};
use crate::runtime::{MainRuntime, OneshotKind, OneshotRuntime};

use super::event::map_update;
use super::launch::AgentLaunch;
use super::turn::{AcpModel, AcpTurn, CANCEL_GRACE};

/// Opens a fresh ACP transport (spawn + stdio). Production uses the real
/// launch; tests inject a scripted peer factory so process reuse is observable
/// without a live agent binary.
type OpenChild = Arc<dyn Fn() -> BoxFuture<'static, Result<AcpTurn, Error>> + Send + Sync>;

fn open_from_launch(launch: AgentLaunch, working_dir: PathBuf) -> OpenChild {
    Arc::new(move || {
        let launch = launch.clone();
        let cwd = working_dir.clone();
        Box::pin(async move { AcpTurn::spawn_with(&launch, &cwd).await })
    })
}

/// Main path: one warm agent process across turns.
pub struct AcpMainRuntime {
    open: OpenChild,
    working_dir: PathBuf,
    turn: Option<AcpTurn>,
    models: Vec<AcpModel>,
    /// Window of the model the last turn ran with, for idle usage events.
    context_window: Option<usize>,
}

impl AcpMainRuntime {
    pub fn new(launch: AgentLaunch, working_dir: &Path) -> Self {
        let working_dir = working_dir.to_path_buf();
        Self {
            open: open_from_launch(launch, working_dir.clone()),
            working_dir,
            turn: None,
            models: Vec::new(),
            context_window: None,
        }
    }

    /// Test seam: custom child opener (scripted peer) instead of a real spawn.
    #[cfg(test)]
    fn with_open(open: OpenChild, working_dir: PathBuf) -> Self {
        Self {
            open,
            working_dir,
            turn: None,
            models: Vec::new(),
            context_window: None,
        }
    }

    async fn drop_child(&mut self) {
        if let Some(mut turn) = self.turn.take() {
            turn.end(CANCEL_GRACE).await;
        }
        self.models.clear();
    }

    /// Drop the child after a failure, telling the host when the agent itself
    /// went away rather than the turn merely failing.
    async fn drop_child_reporting(&mut self, events: &mpsc::Sender<AgentEvent>) {
        let ended = self.turn.as_ref().is_some_and(AcpTurn::closed);
        self.drop_child().await;
        if ended {
            let _ = events.send(AgentEvent::ProcessEnded).await;
        }
    }

    fn clear_if_dead(&mut self) {
        if let Some(turn) = self.turn.as_mut()
            && !turn.process_alive()
        {
            self.turn = None;
            self.models.clear();
        }
    }
}

#[async_trait]
impl MainRuntime for AcpMainRuntime {
    async fn ensure_hot(&mut self) -> Result<(), Error> {
        self.clear_if_dead();
        if self.turn.is_some() {
            return Ok(());
        }
        let mut turn = (self.open)().await?;
        let init = turn.initialize().await?;
        self.models = init.models;
        self.turn = Some(turn);
        Ok(())
    }

    async fn run_turn(
        &mut self,
        req: TurnRequest,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancelToken,
        pending_choices: Arc<PendingUserChoices>,
    ) -> Result<TurnOutcome, Error> {
        self.ensure_hot().await?;

        let cwd = if req.working_dir.as_os_str().is_empty() {
            self.working_dir.clone()
        } else {
            req.working_dir.clone()
        };

        let session_id = {
            let turn = self
                .turn
                .as_mut()
                .ok_or_else(|| Error::Other("main runtime hot but no turn".into()))?;
            match turn.open(req.session_id.as_deref(), &cwd).await {
                Ok(sid) => sid,
                Err(e) => {
                    // I/O / protocol failure leaves us cold for the next attempt.
                    self.drop_child_reporting(&events).await;
                    return Err(e);
                }
            }
        };

        // Surface the session id before prompting so the caller can persist it
        // even if the turn is later interrupted. The worker re-emits it on a
        // successful outcome; both are idempotent for persistence.
        let _ = events
            .send(AgentEvent::SessionIdUpdated {
                session_id: session_id.clone(),
            })
            .await;

        let model = req.model.clone().unwrap_or_default();
        let context_window = self
            .models
            .iter()
            .find(|m| m.id == model)
            .and_then(|m| m.context_window);
        self.context_window = context_window;

        let content = assemble_content_from_request(&req);
        let result = {
            let turn = self
                .turn
                .as_mut()
                .ok_or_else(|| Error::Other("main runtime hot but no turn".into()))?;
            turn.prompt_events(
                &session_id,
                &content,
                &model,
                req.reasoning,
                req.effort.as_deref(),
                context_window,
                &events,
                &cancel,
                &pending_choices,
            )
            .await
        };

        // Drop any still-parked choices (turn ended or failed).
        pending_choices.cancel_all();

        match result {
            Ok(result) => match result.stop_reason.as_deref() {
                // `end_turn` (or an absent reason) is a clean completion; the
                // process stays hot for the next turn.
                Some("end_turn") | None => {
                    // Prefer an agent-rebound id (e.g. provisional → native) for
                    // persistence and resume.
                    let outcome_id = match result.session_id {
                        Some(rebound) if rebound != session_id => {
                            let _ = events
                                .send(AgentEvent::SessionIdUpdated {
                                    session_id: rebound.clone(),
                                })
                                .await;
                            rebound
                        }
                        Some(same) => same,
                        None => session_id,
                    };
                    Ok(TurnOutcome {
                        session_id: outcome_id,
                    })
                }
                Some(other) => {
                    self.drop_child().await;
                    Err(Error::Process(format!("agent stopped early: {other}")))
                }
            },
            Err(Error::Cancelled) => {
                // The prompt loop already asked the agent to stop and ended
                // the child, so the worker's completion follows teardown.
                self.turn = None;
                self.models.clear();
                Err(Error::Cancelled)
            }
            Err(e) => {
                self.drop_child_reporting(&events).await;
                Err(e)
            }
        }
    }

    async fn next_idle_event(&mut self) -> Option<AgentEvent> {
        let Some(turn) = self.turn.as_mut() else {
            return std::future::pending().await;
        };
        let event = turn.next_idle_event(self.context_window).await;
        if matches!(event, Some(AgentEvent::ProcessEnded)) {
            self.turn = None;
            self.models.clear();
        }
        event
    }

    async fn shutdown(&mut self) {
        self.drop_child().await;
    }
}

/// Oneshot path: warm process, fresh logical session every call (N=1).
pub struct AcpOneshotRuntime {
    open: OpenChild,
    working_dir: PathBuf,
    turn: Option<AcpTurn>,
    session_id: Option<String>,
    models: Vec<AcpModel>,
    /// Preferred model id for oneshot prompts (e.g. a cheap/fast title model).
    /// Falls back to the first advertised model when absent.
    preferred_model: Option<String>,
}

impl AcpOneshotRuntime {
    pub fn new(launch: AgentLaunch, working_dir: &Path) -> Self {
        Self::with_preferred_model(launch, working_dir, None)
    }

    /// Construct with an optional preferred oneshot model id.
    pub fn with_preferred_model(
        launch: AgentLaunch,
        working_dir: &Path,
        preferred_model: Option<String>,
    ) -> Self {
        let working_dir = working_dir.to_path_buf();
        Self {
            open: open_from_launch(launch, working_dir.clone()),
            working_dir,
            turn: None,
            session_id: None,
            models: Vec::new(),
            preferred_model,
        }
    }

    #[cfg(test)]
    fn with_open(open: OpenChild, working_dir: PathBuf) -> Self {
        Self {
            open,
            working_dir,
            turn: None,
            session_id: None,
            models: Vec::new(),
            preferred_model: None,
        }
    }

    async fn drop_child(&mut self) {
        if let Some(mut turn) = self.turn.take() {
            turn.end(CANCEL_GRACE).await;
        }
        self.session_id = None;
        self.models.clear();
    }

    fn clear_if_dead(&mut self) {
        if let Some(turn) = self.turn.as_mut()
            && !turn.process_alive()
        {
            self.turn = None;
            self.session_id = None;
            self.models.clear();
        }
    }

    async fn ensure_session(&mut self) -> Result<String, Error> {
        if let Some(sid) = self.session_id.clone() {
            return Ok(sid);
        }
        let turn = self
            .turn
            .as_mut()
            .ok_or_else(|| Error::Other("oneshot runtime has no process".into()))?;
        let sid = turn.open(None, &self.working_dir).await?;
        self.session_id = Some(sid.clone());
        Ok(sid)
    }

    fn pick_model(&self) -> Option<String> {
        pick_oneshot_model(self.preferred_model.as_deref(), &self.models)
    }
}

/// Select oneshot model from the advertise set.
///
/// 1. Exact preferred id if present
/// 2. Substring match (e.g. preferred `haiku` → `claude-haiku-4-5-…`)
/// 3. Cheap/fast default needles (haiku, then composer+fast, then fast)
/// 4. First advertised model
pub(crate) fn pick_oneshot_model(preferred: Option<&str>, models: &[AcpModel]) -> Option<String> {
    if models.is_empty() {
        return None;
    }
    if let Some(pref) = preferred {
        let pref = pref.trim();
        if !pref.is_empty() {
            if let Some(m) = models.iter().find(|m| m.id == pref) {
                return Some(m.id.clone());
            }
            let pref_l = pref.to_ascii_lowercase();
            if let Some(m) = models
                .iter()
                .find(|m| m.id.to_ascii_lowercase().contains(&pref_l))
            {
                return Some(m.id.clone());
            }
        }
    }
    default_oneshot_from_advertised(models)
}

/// Prefer cheap/fast advertised models when no usable preferred id was given.
fn default_oneshot_from_advertised(models: &[AcpModel]) -> Option<String> {
    models
        .iter()
        .find(|m| m.id.to_ascii_lowercase().contains("haiku"))
        .or_else(|| {
            models.iter().find(|m| {
                let id = m.id.to_ascii_lowercase();
                id.contains("composer") && id.contains("fast")
            })
        })
        .or_else(|| {
            models
                .iter()
                .find(|m| m.id.to_ascii_lowercase().contains("fast"))
        })
        .or_else(|| models.first())
        .map(|m| m.id.clone())
}

#[async_trait]
impl OneshotRuntime for AcpOneshotRuntime {
    async fn ensure_hot(&mut self) -> Result<(), Error> {
        self.clear_if_dead();
        if self.turn.is_none() {
            let mut turn = (self.open)().await?;
            let init = turn.initialize().await?;
            self.models = init.models;
            self.turn = Some(turn);
        }
        if self.session_id.is_none() {
            self.ensure_session().await?;
        }
        Ok(())
    }

    async fn prompt(&mut self, _model_hint: OneshotKind, text: String) -> Result<String, Error> {
        self.ensure_hot().await?;
        let session_id = self.ensure_session().await?;
        let model = self
            .pick_model()
            .ok_or_else(|| Error::Other("agent advertised no models for oneshot".into()))?;
        tracing::debug!(
            %model,
            preferred = ?self.preferred_model,
            "oneshot selected model"
        );
        let content = text_prompt_content(&text);

        // Cancel token is cooperative while prompt is polling; if the future is
        // abandoned (worker oneshot budget), the worker calls `shutdown` →
        // `drop_child` which ends ACP heat so the next `ensure_hot` can proceed.
        let cancel = CancelToken::new();
        let mut raw = String::new();
        let result = {
            let turn = self
                .turn
                .as_mut()
                .ok_or_else(|| Error::Other("oneshot runtime hot but no turn".into()))?;
            turn.prompt(
                &session_id,
                &content,
                &model,
                None,
                &mut |params| {
                    if let Some(AgentEvent::ContentDelta { text }) = map_update(params, None) {
                        raw.push_str(&text);
                    }
                },
                &cancel,
            )
            .await
        };

        match result {
            Ok(_) => Ok(raw),
            Err(e) => {
                self.drop_child().await;
                Err(e)
            }
        }
    }

    async fn rotate(&mut self) -> Result<(), Error> {
        // Prefer session/new on the live child; fall back to respawn.
        if let Some(turn) = self.turn.as_mut() {
            match turn.open(None, &self.working_dir).await {
                Ok(sid) => {
                    self.session_id = Some(sid);
                    return Ok(());
                }
                Err(_) => {
                    // Drop and re-hot below.
                }
            }
        }
        self.drop_child().await;
        self.ensure_hot().await
    }

    async fn shutdown(&mut self) {
        self.drop_child().await;
    }
}

/// Wrap a plain string as a single-block ACP text prompt (titles, etc.).
fn text_prompt_content(text: &str) -> Vec<Value> {
    vec![json!({ "type": "text", "text": text })]
}

/// Fold system additions + prompt, walk attach markers, and encode ACP content
/// blocks (text and image). Harness-neutral: every ACP-backed provider uses this
/// shape for `session/prompt`.
fn assemble_content_from_request(req: &TurnRequest) -> Vec<Value> {
    use crate::attach::{self, Segment};
    use base64::Engine as _;

    let text = {
        let mut parts: Vec<&str> = req
            .system_additions
            .iter()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .collect();
        parts.push(req.prompt.as_str());
        parts.join("\n\n")
    };
    attach::walk(&text, &req.attachments)
        .into_iter()
        .map(|segment| match segment {
            Segment::Text(t) => json!({ "type": "text", "text": t }),
            Segment::Image { media_type, bytes } => {
                let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                json!({
                    "type": "image",
                    "mimeType": media_type,
                    "data": data,
                })
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use serde_json::{Value, json};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex};
    use tokio::sync::mpsc;

    use super::*;
    use crate::request::{ReasoningMode, TurnRequest};

    /// Spawn-counting factory that opens a duplex fake ACP peer.
    fn counting_open(spawn_count: Arc<AtomicUsize>) -> OpenChild {
        Arc::new(move || {
            spawn_count.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(fake_acp_peer().await) })
        })
    }

    /// Interactive fake agent: answers initialize / session/new|load / prompt.
    async fn fake_acp_peer() -> AcpTurn {
        let (client, server) = duplex(16 * 1024);
        let (server_read, mut server_write) = tokio::io::split(server);
        let (client_read, client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            let mut reader = BufReader::new(server_read);
            let mut line = String::new();
            let mut next_sess = 1u64;
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let msg: Value = match serde_json::from_str(line.trim()) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                let id = msg.get("id").cloned().unwrap_or(Value::Null);
                let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let reply = match method {
                    "initialize" => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": 1,
                            "agentCapabilities": { "loadSession": true },
                            "_meta": {
                                "modelState": {
                                    "availableModels": [{
                                        "modelId": "grok-composer-2.5-fast",
                                        "name": "Composer Fast",
                                        "_meta": { "totalContextTokens": 128000 }
                                    }]
                                }
                            }
                        }
                    }),
                    "session/new" => {
                        let sid = format!("oneshot-sess-{next_sess}");
                        next_sess += 1;
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "sessionId": sid }
                        })
                    }
                    "session/load" => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {}
                    }),
                    "session/prompt" => {
                        // Stream a short content delta, then end the turn.
                        let update = json!({
                            "jsonrpc": "2.0",
                            "method": "session/update",
                            "params": {
                                "update": {
                                    "sessionUpdate": "agent_message_chunk",
                                    "content": { "type": "text", "text": "ok" }
                                }
                            }
                        });
                        let _ = write_line(&mut server_write, &update).await;
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "stopReason": "end_turn" }
                        })
                    }
                    _ => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {}
                    }),
                };
                if write_line(&mut server_write, &reply).await.is_err() {
                    break;
                }
            }
        });

        AcpTurn::from_transport(
            Box::pin(client_write),
            Box::pin(BufReader::new(client_read)),
        )
    }

    /// Fake peer that hangs on the first `session/prompt` until the client
    /// disconnects (used for cancel tests).
    async fn fake_acp_peer_hang_on_prompt() -> AcpTurn {
        let (client, server) = duplex(16 * 1024);
        let (server_read, mut server_write) = tokio::io::split(server);
        let (client_read, client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            let mut reader = BufReader::new(server_read);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let msg: Value = match serde_json::from_str(line.trim()) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                let id = msg.get("id").cloned().unwrap_or(Value::Null);
                let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
                match method {
                    "initialize" => {
                        let reply = json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "protocolVersion": 1,
                                "agentCapabilities": { "loadSession": true },
                                "_meta": {
                                    "modelState": {
                                        "availableModels": [{
                                            "modelId": "grok-composer-2.5-fast",
                                            "name": "Composer Fast",
                                            "_meta": { "totalContextTokens": 128000 }
                                        }]
                                    }
                                }
                            }
                        });
                        if write_line(&mut server_write, &reply).await.is_err() {
                            break;
                        }
                    }
                    "session/new" | "session/load" => {
                        let reply = if method == "session/new" {
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": { "sessionId": "hang-sess" }
                            })
                        } else {
                            json!({ "jsonrpc": "2.0", "id": id, "result": {} })
                        };
                        if write_line(&mut server_write, &reply).await.is_err() {
                            break;
                        }
                    }
                    "session/prompt" => {
                        // Never respond — client must cancel while waiting.
                        let _ = tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                    _ => {}
                }
            }
        });

        AcpTurn::from_transport(
            Box::pin(client_write),
            Box::pin(BufReader::new(client_read)),
        )
    }

    async fn write_line(
        w: &mut (impl AsyncWriteExt + Unpin),
        msg: &Value,
    ) -> Result<(), std::io::Error> {
        let mut line = serde_json::to_string(msg).unwrap();
        line.push('\n');
        w.write_all(line.as_bytes()).await?;
        w.flush().await?;
        Ok(())
    }

    fn turn_req(session_id: Option<&str>) -> TurnRequest {
        let mut req = TurnRequest::new("hello", std::env::temp_dir());
        req.session_id = session_id.map(str::to_string);
        req.model = Some("grok-composer-2.5-fast".into());
        req
    }

    /// Peer that records each `session/prompt` params object.
    fn prompt_capturing_open(prompts: Arc<Mutex<Vec<Value>>>) -> OpenChild {
        Arc::new(move || {
            let prompts = Arc::clone(&prompts);
            Box::pin(async move {
                let (client, server) = duplex(16 * 1024);
                let (server_read, mut server_write) = tokio::io::split(server);
                let (client_read, client_write) = tokio::io::split(client);
                tokio::spawn(async move {
                    let mut reader = BufReader::new(server_read);
                    let mut line = String::new();
                    let mut next_sess = 1u64;
                    loop {
                        line.clear();
                        match reader.read_line(&mut line).await {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {}
                        }
                        let msg: Value = match serde_json::from_str(line.trim()) {
                            Ok(v) => v,
                            Err(_) => continue,
                        };
                        let id = msg.get("id").cloned().unwrap_or(Value::Null);
                        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
                        let reply = match method {
                            "initialize" => json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "protocolVersion": 1,
                                    "agentCapabilities": { "loadSession": true },
                                    "_meta": {
                                        "modelState": {
                                            "availableModels": [{
                                                "modelId": "grok-composer-2.5-fast",
                                                "name": "Composer",
                                            }]
                                        }
                                    }
                                }
                            }),
                            "session/new" => {
                                let sid = format!("sess-{next_sess}");
                                next_sess += 1;
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": { "sessionId": sid }
                                })
                            }
                            "session/prompt" => {
                                if let Some(params) = msg.get("params") {
                                    prompts.lock().unwrap().push(params.clone());
                                }
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": { "stopReason": "end_turn" }
                                })
                            }
                            _ => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
                        };
                        if write_line(&mut server_write, &reply).await.is_err() {
                            break;
                        }
                    }
                });
                Ok(AcpTurn::from_transport(
                    Box::pin(client_write),
                    Box::pin(BufReader::new(client_read)),
                ))
            })
        })
    }

    /// Handle on a scripted peer: push raw lines to the client, read back what
    /// the client wrote. Dropping `push` closes the peer's stdout.
    struct PeerControl {
        push: mpsc::UnboundedSender<Value>,
        seen: Arc<Mutex<Vec<Value>>>,
    }

    /// Peer that answers the handshake, session open and prompts (or hangs on
    /// prompts), and also emits whatever the test pushes, at any time.
    fn controlled_open(hang_on_prompt: bool) -> (OpenChild, PeerControl) {
        let (push, push_rx) = mpsc::unbounded_channel::<Value>();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_peer = Arc::clone(&seen);
        let push_rx = Arc::new(Mutex::new(Some(push_rx)));
        let open: OpenChild = Arc::new(move || {
            let mut push_rx = push_rx.lock().unwrap().take().expect("single spawn");
            let seen = Arc::clone(&seen_peer);
            Box::pin(async move {
                let (client, server) = duplex(16 * 1024);
                let (server_read, mut server_write) = tokio::io::split(server);
                let (client_read, client_write) = tokio::io::split(client);
                tokio::spawn(async move {
                    let mut reader = BufReader::new(server_read);
                    let mut line = String::new();
                    loop {
                        line.clear();
                        let reply = tokio::select! {
                            pushed = push_rx.recv() => match pushed {
                                Some(msg) => msg,
                                None => break,
                            },
                            read = reader.read_line(&mut line) => {
                                if matches!(read, Ok(0) | Err(_)) {
                                    break;
                                }
                                let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else {
                                    continue;
                                };
                                seen.lock().unwrap().push(msg.clone());
                                let id = msg.get("id").cloned().unwrap_or(Value::Null);
                                match msg.get("method").and_then(Value::as_str) {
                                    Some("initialize") => json!({
                                        "jsonrpc": "2.0", "id": id,
                                        "result": { "protocolVersion": 1 }
                                    }),
                                    Some("session/new") => json!({
                                        "jsonrpc": "2.0", "id": id,
                                        "result": { "sessionId": "sess-1" }
                                    }),
                                    Some("session/prompt") if hang_on_prompt => continue,
                                    Some("session/prompt") => json!({
                                        "jsonrpc": "2.0", "id": id,
                                        "result": { "stopReason": "end_turn" }
                                    }),
                                    _ => continue,
                                }
                            }
                        };
                        if write_line(&mut server_write, &reply).await.is_err() {
                            break;
                        }
                    }
                });
                Ok(AcpTurn::from_transport(
                    Box::pin(client_write),
                    Box::pin(BufReader::new(client_read)),
                ))
            })
        });
        (open, PeerControl { push, seen })
    }

    fn task_update(state: &str) -> Value {
        json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": { "update": {
                "sessionUpdate": "task", "taskId": "t1", "title": "Build", "state": state
            } }
        })
    }

    async fn run_plain_turn(rt: &mut AcpMainRuntime) {
        let (tx, _rx) = mpsc::channel(8);
        rt.run_turn(
            turn_req(None),
            tx,
            CancelToken::new(),
            crate::event::PendingUserChoices::shared(),
        )
        .await
        .unwrap();
    }

    /// @spec harness/acp-client Out-of-turn updates: An update sent after a turn completes is delivered while no turn runs
    #[tokio::test]
    async fn update_after_a_turn_is_delivered_while_idle() {
        let (open, control) = controlled_open(false);
        let mut rt = AcpMainRuntime::with_open(open, std::env::temp_dir());
        run_plain_turn(&mut rt).await;

        control.push.send(task_update("running")).unwrap();

        // No turn is running and none starts: the event still arrives.
        let event = tokio::time::timeout(Duration::from_secs(2), rt.next_idle_event())
            .await
            .expect("idle event delivered");
        match event {
            Some(AgentEvent::TaskUpdate(task)) => assert_eq!(task.id, "t1"),
            other => panic!("expected TaskUpdate, got {other:?}"),
        }
    }

    /// @spec harness/acp-client Out-of-turn updates: An agent request that arrives while idle is completed without host UI
    #[tokio::test]
    async fn agent_request_while_idle_is_completed_without_host_ui() {
        let (open, control) = controlled_open(false);
        let mut rt = AcpMainRuntime::with_open(open, std::env::temp_dir());
        run_plain_turn(&mut rt).await;

        control
            .push
            .send(json!({
                "jsonrpc": "2.0", "id": 77, "method": "session/request_permission",
                "params": { "options": [
                    { "optionId": "a", "name": "Yes", "kind": "allow_once" }
                ] }
            }))
            .unwrap();
        control.push.send(task_update("running")).unwrap();

        // The first event out is the task update: the request produced none.
        let event = tokio::time::timeout(Duration::from_secs(2), rt.next_idle_event())
            .await
            .expect("idle event delivered");
        assert!(
            matches!(event, Some(AgentEvent::TaskUpdate(_))),
            "{event:?}"
        );

        // And the client answered the request itself.
        let answer = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let found = control
                    .seen
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|m| m.get("id") == Some(&json!(77)))
                    .cloned();
                if let Some(found) = found {
                    break found;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("request answered");
        assert_eq!(answer["result"]["outcome"]["optionId"], "a");
    }

    /// @spec harness/acp-client Out-of-turn updates: An agent child that exits outside a cancel surfaces process end
    #[tokio::test]
    async fn agent_exit_outside_cancel_surfaces_process_end() {
        // While idle.
        let (open, control) = controlled_open(false);
        let mut rt = AcpMainRuntime::with_open(open, std::env::temp_dir());
        run_plain_turn(&mut rt).await;
        drop(control);
        let event = tokio::time::timeout(Duration::from_secs(2), rt.next_idle_event())
            .await
            .expect("idle event delivered");
        assert!(matches!(event, Some(AgentEvent::ProcessEnded)), "{event:?}");

        // During a turn.
        let (open, control) = controlled_open(true);
        let mut rt = AcpMainRuntime::with_open(open, std::env::temp_dir());
        let (tx, mut rx) = mpsc::channel(8);
        let (result, ()) = tokio::join!(
            rt.run_turn(
                turn_req(None),
                tx,
                CancelToken::new(),
                crate::event::PendingUserChoices::shared(),
            ),
            async move {
                tokio::time::sleep(Duration::from_millis(100)).await;
                drop(control);
            }
        );
        assert!(result.is_err());
        let mut saw_end = false;
        while let Ok(event) = rx.try_recv() {
            saw_end |= matches!(event, AgentEvent::ProcessEnded);
        }
        assert!(saw_end, "turn error after agent exit reports process end");
    }

    /// @spec harness/acp-client Prompt effort: Effort and reasoning mode use different prompt fields
    #[tokio::test]
    async fn effort_and_reasoning_mode_use_different_prompt_fields() {
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let mut rt = AcpMainRuntime::with_open(
            prompt_capturing_open(Arc::clone(&prompts)),
            std::env::temp_dir(),
        );
        let (tx, _rx) = mpsc::channel(8);

        let cases = [
            (Some("high".to_string()), None),
            (None, Some(ReasoningMode::Medium)),
            (None, None),
        ];
        for (effort, reasoning) in cases {
            let mut req = turn_req(None);
            req.effort = effort;
            req.reasoning = reasoning;
            rt.run_turn(
                req,
                tx.clone(),
                CancelToken::new(),
                crate::event::PendingUserChoices::shared(),
            )
            .await
            .unwrap();
        }

        let got = prompts.lock().unwrap().clone();
        assert_eq!(got.len(), 3);
        assert_eq!(got[0]["effort"], "high");
        assert!(got[0].get("reasoningEffort").is_none());
        assert!(got[1].get("effort").is_none());
        assert_eq!(got[1]["reasoningEffort"], "medium");
        assert!(got[2].get("effort").is_none());
        assert!(got[2].get("reasoningEffort").is_none());
    }

    /// Fake peer that rebinds session id on first prompt (provisional → durable).
    async fn fake_acp_peer_rebind() -> AcpTurn {
        let (client, server) = duplex(16 * 1024);
        let (server_read, mut server_write) = tokio::io::split(server);
        let (client_read, client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            let mut reader = BufReader::new(server_read);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let msg: Value = match serde_json::from_str(line.trim()) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                let id = msg.get("id").cloned().unwrap_or(Value::Null);
                let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let reply = match method {
                    "initialize" => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": 1,
                            "agentCapabilities": { "loadSession": true },
                            "_meta": {
                                "modelState": {
                                    "availableModels": [{
                                        "modelId": "haiku",
                                        "name": "Haiku",
                                    }]
                                }
                            }
                        }
                    }),
                    "session/new" => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "sessionId": "pending-open-1" }
                    }),
                    "session/load" => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {}
                    }),
                    "session/prompt" => {
                        let update = json!({
                            "jsonrpc": "2.0",
                            "method": "session/update",
                            "params": {
                                "update": {
                                    "sessionUpdate": "agent_message_chunk",
                                    "content": { "type": "text", "text": "ok" }
                                }
                            }
                        });
                        let _ = write_line(&mut server_write, &update).await;
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "stopReason": "end_turn",
                                "sessionId": "claude-native-sess-1"
                            }
                        })
                    }
                    _ => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
                };
                if write_line(&mut server_write, &reply).await.is_err() {
                    break;
                }
            }
        });

        AcpTurn::from_transport(
            Box::pin(client_write),
            Box::pin(BufReader::new(client_read)),
        )
    }

    /// @spec harness/acp-client Session open and resume: When the agent rebinds the session id during a turn, the client surfaces the rebound id
    #[tokio::test]
    async fn agent_rebind_session_id_is_surfaced() {
        let open: OpenChild = Arc::new(|| Box::pin(async { Ok(fake_acp_peer_rebind().await) }));
        let mut rt = AcpMainRuntime::with_open(open, std::env::temp_dir());
        let (tx, mut rx) = mpsc::channel(32);

        let out = rt
            .run_turn(
                turn_req(None),
                tx,
                CancelToken::new(),
                crate::event::PendingUserChoices::shared(),
            )
            .await
            .expect("turn with rebind");
        assert_eq!(
            out.session_id, "claude-native-sess-1",
            "TurnOutcome must carry the rebound native id"
        );

        let mut saw_provisional = false;
        let mut saw_native = false;
        while let Ok(ev) = rx.try_recv() {
            if let AgentEvent::SessionIdUpdated { session_id } = ev {
                if session_id == "pending-open-1" {
                    saw_provisional = true;
                }
                if session_id == "claude-native-sess-1" {
                    saw_native = true;
                }
            }
        }
        assert!(
            saw_provisional,
            "open id is surfaced before prompt for interrupt-safe persist"
        );
        assert!(
            saw_native,
            "rebound id must be surfaced as SessionIdUpdated for the host to persist"
        );

        rt.shutdown().await;
    }

    // @spec harness/acp-client Launch-parameterized agent process: A second turn on a hot main path reuses the agent process
    #[tokio::test]
    async fn a_second_turn_on_a_hot_path_reuses_the_process() {
        let spawns = Arc::new(AtomicUsize::new(0));
        let mut rt = AcpMainRuntime::with_open(counting_open(spawns.clone()), std::env::temp_dir());
        let (tx, mut rx) = mpsc::channel(32);

        rt.ensure_hot().await.unwrap();
        let out1 = rt
            .run_turn(
                turn_req(None),
                tx.clone(),
                CancelToken::new(),
                crate::event::PendingUserChoices::shared(),
            )
            .await
            .unwrap();
        assert!(!out1.session_id.is_empty());

        let out2 = rt
            .run_turn(
                turn_req(Some(&out1.session_id)),
                tx.clone(),
                CancelToken::new(),
                crate::event::PendingUserChoices::shared(),
            )
            .await
            .unwrap();
        assert_eq!(out2.session_id, out1.session_id);

        assert_eq!(
            spawns.load(Ordering::SeqCst),
            1,
            "second turn must reuse the process (single spawn)"
        );

        // Drain events so the channel is not full for anything else.
        while rx.try_recv().is_ok() {}
        rt.shutdown().await;
    }

    // @spec harness/acp-client Launch-parameterized agent process: After cancel, a later turn may spawn again and resume a prior session id
    #[tokio::test]
    async fn after_cancel_the_next_turn_can_spawn_and_resume() {
        let spawns = Arc::new(AtomicUsize::new(0));
        let hang_open: OpenChild = {
            let spawns = spawns.clone();
            let first = Arc::new(std::sync::atomic::AtomicBool::new(true));
            Arc::new(move || {
                spawns.fetch_add(1, Ordering::SeqCst);
                let is_first = first.swap(false, Ordering::SeqCst);
                Box::pin(async move {
                    if is_first {
                        Ok(fake_acp_peer_hang_on_prompt().await)
                    } else {
                        Ok(fake_acp_peer().await)
                    }
                })
            })
        };
        let rt = AcpMainRuntime::with_open(hang_open, std::env::temp_dir());
        let (tx, mut rx) = mpsc::channel(32);

        let cancel = CancelToken::new();
        let cancel2 = cancel.clone();
        let mut rt_holder = Some(rt);
        let turn = tokio::spawn(async move {
            let mut rt = rt_holder.take().unwrap();
            let result = rt
                .run_turn(
                    turn_req(Some("prior-sess-id")),
                    tx,
                    cancel2,
                    crate::event::PendingUserChoices::shared(),
                )
                .await;
            (rt, result)
        });

        // Let the hang-on-prompt peer reach session/prompt, then cancel.
        tokio::time::sleep(Duration::from_millis(80)).await;
        cancel.cancel();

        let (mut rt, result) = turn.await.unwrap();
        assert!(matches!(result, Err(Error::Cancelled)));

        // Later turn may spawn again and resume the prior conversation id.
        let (tx2, mut rx2) = mpsc::channel(32);
        let out = rt
            .run_turn(
                turn_req(Some("prior-sess-id")),
                tx2,
                CancelToken::new(),
                crate::event::PendingUserChoices::shared(),
            )
            .await
            .expect("turn after cancel should complete");
        assert_eq!(out.session_id, "prior-sess-id");
        assert!(
            spawns.load(Ordering::SeqCst) >= 2,
            "cancel ends heat; next turn spawns again"
        );

        while rx.try_recv().is_ok() {}
        while rx2.try_recv().is_ok() {}
        rt.shutdown().await;
    }

    // @spec harness/grok Warm oneshot path: A second oneshot call does not resume the prior oneshot session
    #[tokio::test]
    async fn a_second_oneshot_call_does_not_resume_the_prior_oneshot_session() {
        let spawns = Arc::new(AtomicUsize::new(0));
        let mut rt =
            AcpOneshotRuntime::with_open(counting_open(spawns.clone()), std::env::temp_dir());

        rt.ensure_hot().await.unwrap();
        let sid1 = rt.session_id.clone().expect("session after ensure_hot");
        let _ = rt
            .prompt(OneshotKind::Title, "first oneshot prompt".into())
            .await
            .unwrap();
        // Worker calls rotate after success; do the same.
        rt.rotate().await.unwrap();
        let sid_after_rotate = rt.session_id.clone().expect("session after rotate");
        assert_ne!(
            sid1, sid_after_rotate,
            "rotate must open a fresh oneshot session"
        );

        let _ = rt
            .prompt(OneshotKind::Title, "second oneshot prompt".into())
            .await
            .unwrap();
        // Second prompt uses the post-rotate session, not the first.
        assert_eq!(rt.session_id.as_deref(), Some(sid_after_rotate.as_str()));
        assert_ne!(rt.session_id.as_deref(), Some(sid1.as_str()));

        rt.shutdown().await;
    }

    // @spec harness/grok Warm oneshot path: An oneshot call on a hot path reuses the process
    #[tokio::test]
    async fn an_oneshot_call_on_a_hot_path_reuses_the_process() {
        let spawns = Arc::new(AtomicUsize::new(0));
        let mut rt =
            AcpOneshotRuntime::with_open(counting_open(spawns.clone()), std::env::temp_dir());

        rt.ensure_hot().await.unwrap();
        assert_eq!(spawns.load(Ordering::SeqCst), 1);

        let _ = rt
            .prompt(OneshotKind::Title, "title while hot".into())
            .await
            .unwrap();
        rt.rotate().await.unwrap();
        let _ = rt
            .prompt(OneshotKind::ReplySuggest, "reply while hot".into())
            .await
            .unwrap();

        assert_eq!(
            spawns.load(Ordering::SeqCst),
            1,
            "oneshot calls on a hot path must not spawn a new process"
        );
        rt.shutdown().await;
    }

    /// Abandoned/hung oneshot + `shutdown` cold-resets heat so a later oneshot works.
    #[tokio::test]
    async fn abandoned_oneshot_shutdown_allows_later_oneshot() {
        let spawns = Arc::new(AtomicUsize::new(0));
        let hang_then_ok: OpenChild = {
            let spawns = spawns.clone();
            let first = Arc::new(std::sync::atomic::AtomicBool::new(true));
            Arc::new(move || {
                spawns.fetch_add(1, Ordering::SeqCst);
                let is_first = first.swap(false, Ordering::SeqCst);
                Box::pin(async move {
                    if is_first {
                        Ok(fake_acp_peer_hang_on_prompt().await)
                    } else {
                        Ok(fake_acp_peer().await)
                    }
                })
            })
        };
        let mut rt = AcpOneshotRuntime::with_open(hang_then_ok, std::env::temp_dir());

        rt.ensure_hot().await.unwrap();
        // Hang on session/prompt until the budget aborts this future (worker does
        // the same with `timeout` then `shutdown`).
        let hung = tokio::time::timeout(
            Duration::from_millis(80),
            rt.prompt(OneshotKind::Title, "will hang".into()),
        )
        .await;
        assert!(
            hung.is_err(),
            "first oneshot should not finish within budget"
        );

        // Worker cold-reset path after Timeout.
        rt.shutdown().await;

        // Later oneshot on the same runtime can complete (re-hot).
        rt.ensure_hot().await.unwrap();
        let text = rt
            .prompt(OneshotKind::Title, "after recover".into())
            .await
            .expect("oneshot after hang+shutdown");
        assert!(!text.is_empty());
        assert!(
            spawns.load(Ordering::SeqCst) >= 2,
            "shutdown drops heat; next ensure_hot may spawn again"
        );
        rt.shutdown().await;
    }

    fn acp_model(id: &str) -> AcpModel {
        AcpModel {
            id: id.to_string(),
            name: format!("{id} display"),
            context_window: None,
            effort: None,
        }
    }

    // Claude preferred oneshot model is the curated haiku alias (or full id).
    const PREFERRED: &str = "haiku";

    // @spec harness/claude Oneshot preferred model: Preferred oneshot model is selected when advertised
    #[test]
    fn preferred_oneshot_model_is_selected_when_advertised() {
        // GIVEN preferred haiku among others (fable listed first)
        let models = vec![
            acp_model("fable"),
            acp_model("opus"),
            acp_model("sonnet"),
            acp_model(PREFERRED),
        ];
        // WHEN selecting for title/reply oneshot
        let selected = pick_oneshot_model(Some(PREFERRED), &models);
        // THEN preferred oneshot model wins
        assert_eq!(selected.as_deref(), Some(PREFERRED));
    }

    // @spec harness/claude Oneshot preferred model: Oneshot model falls back when preferred is absent
    #[test]
    fn oneshot_model_falls_back_when_preferred_is_absent() {
        // GIVEN advertised models without haiku
        let models = vec![acp_model("fable"), acp_model("sonnet")];
        // WHEN selecting for oneshot
        let selected = pick_oneshot_model(Some(PREFERRED), &models);
        // THEN another advertised model (first), not failure
        assert_eq!(selected.as_deref(), Some("fable"));
    }

    #[test]
    fn bare_haiku_preferred_matches_full_api_id() {
        // GIVEN live advertise full ids (Sonnet first) and bare preferred "haiku"
        let models = vec![
            acp_model("claude-sonnet-5"),
            acp_model("claude-opus-4-8"),
            acp_model("claude-haiku-4-5-20251001"),
        ];
        // WHEN selecting with bare alias preferred
        let selected = pick_oneshot_model(Some("haiku"), &models);
        // THEN the full haiku id wins, not the first catalog entry
        assert_eq!(selected.as_deref(), Some("claude-haiku-4-5-20251001"));
    }

    #[test]
    fn no_preferred_defaults_to_haiku_or_fast_among_full_ids() {
        let models = vec![
            acp_model("claude-sonnet-5"),
            acp_model("claude-haiku-4-5-20251001"),
        ];
        let selected = pick_oneshot_model(None, &models);
        assert_eq!(selected.as_deref(), Some("claude-haiku-4-5-20251001"));

        let grok = vec![acp_model("grok-4.5"), acp_model("grok-composer-2.5-fast")];
        let selected = pick_oneshot_model(None, &grok);
        assert_eq!(selected.as_deref(), Some("grok-composer-2.5-fast"));
    }

    #[cfg(unix)]
    /// A real `sh` agent that records its own pid in `agent.pid`, starts a
    /// long-lived `sleep` descendant (pid in the returned file), answers
    /// `initialize`, then runs `after_init`.
    fn descendant_agent(dir: &Path, after_init: &str) -> (AgentLaunch, PathBuf) {
        let pid = dir.join("descendant.pid");
        let script = format!(
            "echo $$ > '{}'\nsleep 300 </dev/null >/dev/null 2>&1 &\necho $! > '{}'\nread line\n\
             echo '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocolVersion\":1}}}}'\n{after_init}\n",
            dir.join("agent.pid").display(),
            pid.display()
        );
        let launch = AgentLaunch::new(move || {
            let mut cmd = tokio::process::Command::new("/bin/sh");
            cmd.arg("-c").arg(&script);
            cmd
        });
        (launch, pid)
    }

    #[cfg(unix)]
    async fn read_pid(pid_file: &Path) -> i32 {
        for _ in 0..200 {
            if let Ok(text) = std::fs::read_to_string(pid_file)
                && let Ok(pid) = text.trim().parse()
            {
                return pid;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("pid never written: {}", pid_file.display());
    }

    #[cfg(unix)]
    /// True once `pid` no longer exists (reaped, not merely a zombie).
    async fn gone(pid: i32) -> bool {
        for _ in 0..300 {
            // SAFETY: signal 0 only probes for existence.
            if unsafe { libc::kill(pid, 0) } != 0 {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    /// @spec harness/acp-client Child teardown: Ending a child leaves none of its descendants running
    #[cfg(unix)]
    #[tokio::test]
    async fn ending_a_child_leaves_no_descendants() {
        let dir = tempfile::tempdir().unwrap();
        // The agent exits on stdin EOF but leaves its descendant behind.
        let (launch, pid_file) = descendant_agent(dir.path(), "while read line; do :; done");
        let mut rt = AcpMainRuntime::new(launch, dir.path());
        rt.ensure_hot().await.expect("hot");
        let pid = read_pid(&pid_file).await;

        rt.shutdown().await;

        assert!(gone(pid).await, "descendant survived teardown");
    }

    /// @spec harness/acp-client Child teardown: A child that exits on its own does not leave descendants behind
    #[cfg(unix)]
    #[tokio::test]
    async fn self_exited_child_leaves_no_descendants() {
        let dir = tempfile::tempdir().unwrap();
        let (launch, pid_file) = descendant_agent(dir.path(), "exit 0");
        let mut rt = AcpMainRuntime::new(launch, dir.path());
        rt.ensure_hot().await.expect("hot");
        let pid = read_pid(&pid_file).await;

        let event = tokio::time::timeout(Duration::from_secs(2), rt.next_idle_event())
            .await
            .expect("idle event delivered");

        assert!(matches!(event, Some(AgentEvent::ProcessEnded)), "{event:?}");
        assert!(gone(pid).await, "descendant survived its parent's exit");
    }

    /// @spec harness/acp-client Child teardown: Dropping the client without teardown still ends the group
    #[cfg(unix)]
    #[tokio::test]
    async fn dropped_client_ends_the_group() {
        let dir = tempfile::tempdir().unwrap();
        // The agent ignores stdin EOF entirely.
        let (launch, pid_file) = descendant_agent(dir.path(), "sleep 300");
        let mut rt = AcpMainRuntime::new(launch, dir.path());
        rt.ensure_hot().await.expect("hot");
        let pid = read_pid(&pid_file).await;

        drop(rt);

        assert!(gone(pid).await, "descendant survived a dropped client");
    }

    /// Peer that holds its prompt open until `session/cancel` arrives, then
    /// streams one more update and answers `cancelled`. Every message the
    /// client sends is forwarded on `seen`.
    async fn fake_acp_peer_polite_cancel(seen: mpsc::UnboundedSender<Value>) -> AcpTurn {
        let (client, server) = duplex(16 * 1024);
        let (server_read, mut server_write) = tokio::io::split(server);
        let (client_read, client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            let mut reader = BufReader::new(server_read);
            let mut line = String::new();
            let mut prompt_id = None;
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                let _ = seen.send(msg.clone());
                let id = msg.get("id").cloned().unwrap_or(Value::Null);
                let reply = match msg.get("method").and_then(Value::as_str) {
                    Some("initialize") => {
                        json!({ "jsonrpc": "2.0", "id": id, "result": { "protocolVersion": 1 } })
                    }
                    Some("session/new") => {
                        json!({ "jsonrpc": "2.0", "id": id, "result": { "sessionId": "polite-sess" } })
                    }
                    Some("session/prompt") => {
                        prompt_id = Some(id);
                        continue;
                    }
                    Some("session/cancel") => {
                        let late = json!({
                            "jsonrpc": "2.0",
                            "method": "session/update",
                            "params": { "update": {
                                "sessionUpdate": "agent_message_chunk",
                                "content": { "type": "text", "text": "late" }
                            } }
                        });
                        let _ = write_line(&mut server_write, &late).await;
                        json!({
                            "jsonrpc": "2.0",
                            "id": prompt_id.take().unwrap_or(Value::Null),
                            "result": { "stopReason": "cancelled" }
                        })
                    }
                    _ => continue,
                };
                if write_line(&mut server_write, &reply).await.is_err() {
                    break;
                }
            }
        });

        AcpTurn::from_transport(
            Box::pin(client_write),
            Box::pin(BufReader::new(client_read)),
        )
    }

    /// @spec harness/acp-client Turn cancel: A cancelled turn asks the agent to cancel and ends after its reply
    #[tokio::test]
    async fn a_cancelled_turn_asks_the_agent_and_ends_after_its_reply() {
        let (seen_tx, mut seen) = mpsc::unbounded_channel();
        let open: OpenChild = Arc::new(move || {
            let seen_tx = seen_tx.clone();
            Box::pin(async move { Ok(fake_acp_peer_polite_cancel(seen_tx).await) })
        });
        let mut rt = AcpMainRuntime::with_open(open, std::env::temp_dir());
        let (tx, mut rx) = mpsc::channel(32);
        let cancel = CancelToken::new();

        let started = tokio::time::Instant::now();
        let (result, ()) = tokio::join!(
            rt.run_turn(
                turn_req(None),
                tx,
                cancel.clone(),
                crate::event::PendingUserChoices::shared(),
            ),
            async {
                tokio::time::sleep(Duration::from_millis(80)).await;
                cancel.cancel();
            }
        );

        assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
        assert!(started.elapsed() < CANCEL_GRACE, "waited out the grace");
        let mut messages = Vec::new();
        while let Ok(msg) = seen.try_recv() {
            messages.push(msg);
        }
        let notice = messages
            .iter()
            .find(|m| m["method"] == "session/cancel")
            .expect("session/cancel sent");
        assert!(notice.get("id").is_none(), "cancel is a notification");
        assert_eq!(notice["params"]["sessionId"], "polite-sess");
        let mut late = false;
        while let Ok(event) = rx.try_recv() {
            late |= matches!(event, AgentEvent::ContentDelta { ref text } if text == "late");
        }
        assert!(late, "update sent before the reply was delivered");
        assert!(rt.turn.is_none(), "main agent child was ended");
    }

    /// @spec harness/acp-client Turn cancel: An agent that ignores cancel is ended after the cancel grace
    #[cfg(unix)]
    #[tokio::test]
    async fn an_agent_that_ignores_cancel_is_ended_after_the_grace() {
        let dir = tempfile::tempdir().unwrap();
        // Opens a session, then takes the prompt and never reads again.
        let (launch, pid_file) = descendant_agent(
            dir.path(),
            "read line\necho '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"sessionId\":\"s\"}}'\n\
             read line\nsleep 300",
        );
        let mut rt = AcpMainRuntime::new(launch, dir.path());
        let (tx, _rx) = mpsc::channel(32);
        let cancel = CancelToken::new();

        let started = tokio::time::Instant::now();
        let (result, ()) = tokio::join!(
            rt.run_turn(
                turn_req(None),
                tx,
                cancel.clone(),
                crate::event::PendingUserChoices::shared(),
            ),
            async {
                tokio::time::sleep(Duration::from_millis(200)).await;
                cancel.cancel();
            }
        );

        assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
        let elapsed = started.elapsed();
        assert!(
            elapsed >= CANCEL_GRACE,
            "ended before the grace: {elapsed:?}"
        );
        assert!(
            elapsed < CANCEL_GRACE * 2,
            "grace waited twice: {elapsed:?}"
        );
        let agent = read_pid(&dir.path().join("agent.pid")).await;
        let descendant = read_pid(&pid_file).await;
        assert!(gone(agent).await, "agent survived");
        assert!(gone(descendant).await, "descendant survived");
    }
}
