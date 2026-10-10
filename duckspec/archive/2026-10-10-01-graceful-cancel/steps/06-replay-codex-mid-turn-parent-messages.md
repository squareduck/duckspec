# Replay Codex mid-turn parent messages

Host messages other than cancel that arrive during a Codex turn are kept and handled after
the turn, in the order they arrived, not thrown away.

## Prerequisites

- [x] @step codex-agent-cancel

## Context

- Review `01-review-review-graceful-cancel.md`, finding 3. Before step 04 the agent read
  stdin directly, so a mid-turn host message waited in the buffer until the turn ended.
  The channel reader now hands it to `run_turn_stream`, which discards it
  (`crates/duckchat-codex-acp/src/agent.rs:246-250`).

- Queue only messages that carry a `method`. A stray response (`id` with no `method`)
  replayed through `main.rs` would be treated as a request with an empty method and get a
  `MethodNotFound` error back.

## Tasks

- [x] 1. Give `Agent` a queue of deferred parent lines, with a `next_deferred()` accessor

- [x] 2. In `run_turn_stream` and `service_parent_choice`, push non-cancel parent lines
         that carry a `method` onto the queue instead of dropping them; keep dropping
         stray responses and malformed lines; `session/cancel` and EOF behave as they do
         today

- [x] 3. In `main.rs`, take from `agent.next_deferred()` before `parent.recv()`, so
         deferred lines are dispatched first and in order

- [x] 4. Unit test in `agent.rs`: during a `HANG` turn, send a `session/load` request and
         then a cancel; the prompt is answered `cancelled`, and `next_deferred()` returns
         the `session/load` line and then nothing
