# Read Claude between prompts

Replace the Claude agent's sequential reads with pumps and a single loop that forwards
Claude output while idle.

## Prerequisites

- [x] @step map-claude-tasks

## Tasks

- [x] 1. Add pump tasks for the parent's stdin and Claude's stdout, with whole lines on
         channels

- [x] 2. Restructure `main.rs` and `Agent` around one `select!` loop; prompts finish at
         `result`, AskUserQuestion answers come through the parent channel, and existing
         behavior is preserved

- [x] 3. Forward Claude output that arrives while idle; on Claude stdout EOF outside a
         kill, emit `process_ended` and drop heat

- [x] 4. @spec harness/claude Between-prompt streaming: Output after a prompt's result is forwarded while idle

- [x] 5. @spec harness/claude Between-prompt streaming: Claude exiting while idle reports process end

## Outcomes

- `process_ended` is sent on any unexpected Claude EOF, including during a prompt, before
  that prompt's error reply.

- `session/cancel`, `session/new` and a mismatched `session/load` answer a pending prompt
  with `stopReason: "cancelled"`.
