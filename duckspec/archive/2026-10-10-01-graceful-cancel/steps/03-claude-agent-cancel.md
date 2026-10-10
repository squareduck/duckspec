# Claude agent cancel

The Claude agent accepts `session/cancel` as a notification and stops `claude` with
interrupt → SIGTERM → SIGKILL within its stop budget.

## Prerequisites

- [x] @step process-group-teardown-in-the-shared-client

## Context

- The host (step 02) sends
  `{"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":…}}` with no `id` and
  waits up to 3 s for the prompt's response; a reply after that is moot because the host
  kills the process group. Requests the agent sends during the drain are answered as
  cancelled by the host.

## Tasks

- [x] 1. Add `libc` as a `cfg(unix)` dependency of `duckchat-claude-acp`

- [x] 2. Dispatch the `session/cancel` notification (no id) in `on_parent_line`; keep
         accepting the request form

- [x] 3. Add a duplex stop routine: send `control_request {subtype:"interrupt"}` and wait
         ≤ 1.5 s for `result`, then close stdin + SIGTERM and wait ≤ 0.5 s, then SIGKILL
         and reap

- [x] 4. In `cancel`, emit `cancelled_task_updates` before replying `cancelled`; use the
         stop routine for cancel, parent EOF, and model/effort respawn

- [x] 5. @spec harness/claude Cancel: A cancel notification during a prompt interrupts Claude and answers cancelled

- [x] 6. @spec harness/claude Cancel: Claude that ignores the interrupt is stopped by signals

- [x] 7. @spec harness/claude Cancel: The parent closing stdin stops Claude
