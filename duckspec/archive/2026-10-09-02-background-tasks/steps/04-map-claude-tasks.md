# Map Claude tasks

Translate Claude's task lines into `task` updates, drop subagent output, and report
running tasks as cancelled before a respawn.

## Prerequisites

- [x] @step neutral-background-events

## Tasks

- [x] 1. Parse `system` task subtypes and `parent_tool_use_id` in
         `crates/duckchat-claude-acp/src/claude/protocol.rs`

- [x] 2. In `claude_line_to_updates`, map task lines to `task` updates with the status
         fold, and skip any line that carries a parent tool use id

- [x] 3. Track running task ids on the agent; before a model or effort respawn kills the
         duplex, emit `cancelled` for each one

- [x] 4. @spec harness/claude Profile-compatible event emission: Claude task lines surface as task updates across the task's life

- [x] 5. @spec harness/claude Profile-compatible event emission: Subagent output is not emitted as main content

- [x] 6. @spec harness/claude Duplex main heat: A respawn reports its running tasks as cancelled before ending the process
