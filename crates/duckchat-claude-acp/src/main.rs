//! `duckchat-claude-acp` — ACP server on stdio wrapping the official `claude` CLI.
//!
//! Speaks the shared duckchat client dialect (`initialize`, `session/new`,
//! `session/load`, `session/prompt`, cancel) and holds a duplex-hot Claude
//! process across main turns when possible.

mod agent;
mod claude;
mod models;
mod pump;

use std::io::Write;
use std::process::ExitCode;

use agent::Agent;
use serde_json::Value;
use tokio::io::stdin;
use tokio::sync::mpsc;

#[tokio::main]
async fn main() -> ExitCode {
    // Log to stderr so stdout stays JSON-RPC clean for the ACP parent.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(tracing::Level::WARN)
        .init();

    if let Err(e) = run().await {
        eprintln!("duckchat-claude-acp: {e:#}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn run() -> anyhow::Result<()> {
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Value>();
    // Single stdout path for every ACP JSON-RPC line (results, errors,
    // `session/update` notifications, and agent→parent requests).
    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            write_acp(&msg)?;
        }
        anyhow::Ok(())
    });

    // Runs until the parent closes stdin; dropping the agent closes `out_tx`.
    Agent::new(out_tx).run(pump::lines(stdin())).await;
    writer.await?
}

/// Locked flush so live lines leave the process before the next write.
fn write_acp(msg: &Value) -> anyhow::Result<()> {
    let mut line = serde_json::to_string(msg)?;
    line.push('\n');
    let mut out = std::io::stdout().lock();
    out.write_all(line.as_bytes())?;
    out.flush()?;
    Ok(())
}
