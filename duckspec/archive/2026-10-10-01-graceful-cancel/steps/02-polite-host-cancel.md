# Polite host cancel

On turn cancel the shared client sends a `session/cancel` notification, drains up to the
cancel grace, then ends the child; completion reaches the worker only after teardown.

## Prerequisites

- [x] @step process-group-teardown-in-the-shared-client

## Context

- Step 01 already added `CANCEL_GRACE` (3 s, `acp/turn.rs`) and `AcpTurn::end`. The cancel
  points in `read_message_cancellable` and `interactive_agent_request` now call
  `end(CANCEL_GRACE)` directly — insert the `session/cancel` notification and drain before
  that call.

- Provider model-discovery handshakes (`grok.rs`, `openai_codex.rs`, `claude_code.rs`) end
  their probe child with `end(Duration::ZERO)`; they have no turn to cancel.

- `crates/duckchat/src/acp/runtime.rs` tests have a `descendant_agent` helper (a real `sh`
  agent with a `sleep` descendant) and a `gone(pid)` probe, reusable for the grace-expiry
  scenario.

## Tasks

- [x] 1. Add a `CANCEL_GRACE` constant (3 s) in `acp/turn.rs`

- [x] 2. When the cancel flag flips in `request` / `read_message_cancellable`, write
         `session/cancel` as a notification, keep reading until the prompt response, grace
         expiry, or EOF (forwarding `session/update`s, completing agent requests as
         cancelled), then `end` and return `Cancelled`

- [x] 3. Make `AcpMainRuntime::run_turn`'s `Cancelled` arm rely on `end` having run, so
         the worker's `TurnComplete` follows teardown

- [x] 4. @spec harness/acp-client Turn cancel: A cancelled turn asks the agent to cancel and ends after its reply

- [x] 5. @spec harness/acp-client Turn cancel: An agent that ignores cancel is ended after the cancel grace

- [x] 6. @spec harness/acp-client Turn cancel: Turn cancel completes a pending choice as cancelled

- [x] 7. @spec harness/warm-runtime Cancel and re-warm: A send queued behind a cancel runs on a fresh process
