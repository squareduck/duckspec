# Forward events between turns

The worker's main loop forwards idle events and accepts cancel when no turn is running.

## Prerequisites

- [x] @step read-the-agent-continuously

## Tasks

- [x] 1. Give `CancelToken` an awaitable cancelled signal

- [x] 2. Make the worker's main loop in `crates/duckchat/src/worker.rs` `select!` over
         `cmd_rx`, `main.next_idle_event()`, and cancel; an idle cancel shuts down the
         main runtime

- [x] 3. @spec harness/warm-runtime Between-turn delivery: A main-path event produced while no turn runs reaches the chat

- [x] 4. @spec harness/warm-runtime Cancel and re-warm: Cancel with no turn in progress ends main heat
