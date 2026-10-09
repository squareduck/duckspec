# Running indicator and global cancel

Show running work above the composer, and let one cancel stop it even when no turn is
running.

## Prerequisites

- [x] @step forward-events-between-turns
- [x] @step store-tasks-and-notices-in-the-session

## Context

- `ChatSession::end_notice(NoticeState::Cancelled)` ends an open notice. There is no
  helper yet for marking running tasks `Cancelled`; mirror `interrupt_running_tasks`.

- The Claude agent child sends no `agent_turn` ended when a user cancel kills it, so the
  cancel path must end the notice itself. `CancelPressed` is in
  `crates/duckboard/src/area/interaction.rs`.

## Tasks

- [x] 1. Add the running-tasks indicator above the composer; it is visible only while a
         task is running, and activating it scrolls to the anchor

- [x] 2. Enable cancel while a turn is streaming or a task is running, with the "stops N
         tasks" hint; on cancel, running tasks and any open notice become `Cancelled`

- [x] 3. Keep "interrupt to flush the queue" on the same cancel path

- [x] 4. @spec chat/background-tasks Running indicator: The indicator follows running tasks and leads to their anchor

- [x] 5. @spec chat/background-tasks Global cancel: Cancel stops background work when no turn is in progress

## Outcomes

- Cancel is available while a turn streams, a task runs, or a notice is still streaming.
  Without that last case, a notice with no running task could not be stopped.

- `cancel_all` is the one cancel path. Esc-Esc, `CancelPressed` and the queue-flush
  interrupt all go through it, so interrupting to flush the queue now also captures the
  resync draft and cancels background work.

- The indicator shows and reveals the most recently started running task. Activation goes
  through `Msg::RevealTask`, which `main::update` intercepts to scroll the anchor block to
  the top, the same way find jumps.

- duckboard gained dev-dependencies `async-trait` and tokio `rt`/`macros` for the
  global-cancel test, which runs a real worker over a fake provider.
