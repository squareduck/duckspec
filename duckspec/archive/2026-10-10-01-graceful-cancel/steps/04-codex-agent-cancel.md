# Codex agent cancel

The Codex agent reads the parent while a turn streams and stops the app-server with
interrupt → SIGTERM → SIGKILL within its stop budget.

## Prerequisites

- [x] @step process-group-teardown-in-the-shared-client

## Context

- The host (step 02) sends
  `{"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":…}}` with no `id` and
  waits up to 3 s for the prompt's response; a reply after that is moot because the host
  kills the process group. Requests the agent sends during the drain are answered as
  cancelled by the host.

- Step 03's Claude version is the reference shape: `ClaudeDuplex::interrupt` (drain with
  an update sink, bounded by `INTERRUPT_WAIT` 1.5 s) and `ClaudeDuplex::stop` (drop stdin,
  SIGTERM, `TERM_WAIT` 0.5 s, SIGKILL) replaced `kill` everywhere; `Agent::cancel`
  interrupts only when a turn is in flight.

## Tasks

- [x] 1. Add `libc` as a `cfg(unix)` dependency of `duckchat-codex-acp`

- [x] 2. Move `main.rs` stdin reading into a reader task feeding an `mpsc` channel and
         dispatch from it; handle the `session/cancel` notification (keep the request
         form)

- [x] 3. Make `run_turn_stream` select on app-server events and parent lines; on
         `session/cancel` or EOF run the stop routine and answer the prompt `cancelled`

- [x] 4. Make `service_parent_choice` read from the channel; `session/cancel` or EOF there
         completes the questionnaire as cancelled and stops the turn

- [x] 5. Add an app-server stop routine: `turn/interrupt` and wait ≤ 1.5 s for
         `turn/completed`, then close stdin + SIGTERM and wait ≤ 0.5 s, then SIGKILL and
         reap

- [x] 6. @spec harness/openai-codex Cancel: A cancel notification during a turn interrupts Codex and answers cancelled

- [x] 7. @spec harness/openai-codex Cancel: A cancel during a structured question ends the questionnaire and the turn

- [x] 8. @spec harness/openai-codex Cancel: An app-server that ignores the interrupt is stopped by signals

- [x] 9. @spec harness/openai-codex Cancel: The parent closing stdin mid-turn stops Codex

## Outcomes

- `AppServer::stop` does not close the app-server's stdin before SIGTERM: the handle is an
  `Arc<Mutex<ChildStdin>>` shared with the reader task, so the signal alone starts the
  graceful exit. `AppServer::kill` is gone; model discovery also uses `stop`.
