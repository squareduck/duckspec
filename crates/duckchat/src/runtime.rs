//! Harness-agnostic process runtimes for main turns and oneshot work.
//!
//! A [`Provider`](crate::provider::Provider) is discovery + factory; the worker
//! owns a [`MainRuntime`] and an [`OneshotRuntime`] for the chat's lifetime.
//! Harnesses that cannot keep a process warm implement no-op heat (spawn per
//! call).

use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::mpsc;

use crate::cancel::CancelToken;
use crate::error::Error;
use crate::event::{AgentEvent, PendingUserChoices};
use crate::request::{TurnOutcome, TurnRequest};

/// Which cheap-model framing the oneshot path is serving.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OneshotKind {
    Title,
    ReplySuggest,
}

/// Long-lived main-turn process (or cold equivalent). One per chat worker.
#[async_trait]
pub trait MainRuntime: Send {
    /// Spawn + handshake if cold. Idempotent when already hot.
    async fn ensure_hot(&mut self) -> Result<(), Error>;

    /// Run one turn. Caller supplies resume id via `req.session_id`.
    /// Streams into `events`. On cancel, ask the agent to stop, end the
    /// process (and everything it started), and leave cold; return only once
    /// that teardown is done.
    /// `pending_choices` parks mid-turn structured questions for the host.
    async fn run_turn(
        &mut self,
        req: TurnRequest,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancelToken,
        pending_choices: Arc<PendingUserChoices>,
    ) -> Result<TurnOutcome, Error>;

    /// Next event the agent sends while no turn runs (task updates, its own
    /// turns, process end). Cancel-safe. The default never resolves, for
    /// harnesses that send nothing between turns.
    async fn next_idle_event(&mut self) -> Option<AgentEvent> {
        std::future::pending().await
    }

    /// Drop any held child. Safe if already cold.
    async fn shutdown(&mut self);
}

/// Long-lived cheap-model process for title + reply suggestions (or cold
/// equivalent).
#[async_trait]
pub trait OneshotRuntime: Send {
    /// Spawn + handshake if cold. Idempotent when already hot.
    async fn ensure_hot(&mut self) -> Result<(), Error>;

    /// Single isolated prompt; returns raw assistant text (caller parses).
    /// Must not use tools. Does not resume a prior oneshot conversation.
    async fn prompt(&mut self, model_hint: OneshotKind, text: String) -> Result<String, Error>;

    /// Open a fresh logical session (or equivalent isolation) while keeping
    /// the process hot when possible. Called after each successful prompt (N=1).
    async fn rotate(&mut self) -> Result<(), Error>;

    /// Drop any held child. Safe if already cold.
    async fn shutdown(&mut self);
}
