//! `duckchat-codex-acp` — owned ACP agent over official `codex app-server`.
//!
//! Parent-facing wire is the shared duckchat ACP dialect only (`initialize`,
//! `session/new` | `session/load` | `session/prompt` | `session/cancel`, plus
//! `session/update` / `session/request_permission`). App Server JSON-RPC stays
//! inside this process: one process-hot `codex app-server` child, thread ids as
//! session ids, profile event mapping, localImage temps, and auto-approved
//! ordinary tools.

mod agent;
mod codex;
mod models;

use std::io::Write;
use std::process::ExitCode;

use agent::{Agent, AgentError};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader, stdin};
use tokio::sync::mpsc;
use tracing::warn;

#[tokio::main]
async fn main() -> ExitCode {
    // Log to stderr so stdout stays JSON-RPC clean for the ACP parent.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(tracing::Level::WARN)
        .init();

    if let Err(e) = run().await {
        eprintln!("duckchat-codex-acp: {e:#}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn run() -> anyhow::Result<()> {
    let mut parent = spawn_stdin_lines();
    let mut agent = Agent::new();

    loop {
        // Lines deferred during a turn go first, in the order they arrived.
        let line = match agent.next_deferred() {
            Some(line) => line,
            None => match parent.recv().await {
                Some(line) => line,
                None => {
                    agent.cancel(None).await;
                    break;
                }
            },
        };

        let msg: Value = match serde_json::from_str(line.trim_end()) {
            Ok(v) => v,
            Err(e) => {
                warn!("malformed json-rpc line: {e}");
                continue;
            }
        };

        // Of the notifications (method, no id), only cancel means anything here.
        let Some(id) = msg.get("id").cloned() else {
            if msg.get("method").and_then(Value::as_str) == Some("session/cancel") {
                agent.cancel(None).await;
            }
            continue;
        };

        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or(Value::Null);

        match method {
            "initialize" => {
                write_result(id, agent.initialize().await)?;
            }
            "session/new" => match agent.session_new(&params).await {
                Ok(result) => write_result(id, result)?,
                Err(err) => write_error(id, &err)?,
            },
            "session/load" => match agent.session_load(&params).await {
                Ok(result) => write_result(id, result)?,
                Err(err) => write_error(id, &err)?,
            },
            "session/prompt" => {
                // Stream profile updates live; mid-prompt structured questions
                // issue session/request_permission and read the parent answer
                // (or a cancel) from the same stdin lines. All ACP lines share
                // one stdout path.
                let mut emit_err: Option<anyhow::Error> = None;
                let mut on_update = |update: Value| {
                    if emit_err.is_some() {
                        return;
                    }
                    if let Err(e) = write_notification("session/update", update) {
                        emit_err = Some(e);
                    }
                };
                let mut write_parent = |msg: Value| -> Result<(), AgentError> {
                    write_acp(&msg)
                        .map_err(|e| AgentError::Process(format!("write parent acp: {e}")))
                };
                match agent
                    .run_prompt(&params, &mut on_update, &mut parent, &mut write_parent)
                    .await
                {
                    Ok(result) => {
                        if let Some(e) = emit_err {
                            return Err(e);
                        }
                        write_result(id, result)?;
                    }
                    Err(err) => {
                        if let Some(e) = emit_err {
                            return Err(e);
                        }
                        write_error(id, &err)?;
                    }
                }
            }
            "session/cancel" => {
                agent
                    .cancel(params.get("sessionId").and_then(Value::as_str))
                    .await;
                write_result(id, json!({}))?;
            }
            other => {
                write_error(id, &AgentError::MethodNotFound(other.into()))?;
            }
        }
    }

    Ok(())
}

/// Read stdin on its own task so the agent can wait on parent lines and
/// app-server events at once. The channel closes when stdin does.
fn spawn_stdin_lines() -> mpsc::UnboundedReceiver<String> {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdin()).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

fn write_result(id: Value, result: Value) -> anyhow::Result<()> {
    write_acp(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    }))
}

fn write_error(id: Value, err: &AgentError) -> anyhow::Result<()> {
    write_acp(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": err.to_rpc_value(),
    }))
}

fn write_notification(method: &str, params: Value) -> anyhow::Result<()> {
    write_acp(&json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": params,
    }))
}

/// Single stdout write path for every ACP JSON-RPC line.
fn write_acp(msg: &Value) -> anyhow::Result<()> {
    let mut line = serde_json::to_string(msg)?;
    line.push('\n');
    let mut out = std::io::stdout().lock();
    out.write_all(line.as_bytes())?;
    out.flush()?;
    Ok(())
}
