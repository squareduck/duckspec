# Bracket Claude's own turns

Add the agent-turn state: bracket unprompted turns, hold prompts that arrive during one,
and dismiss AskUserQuestion inside it.

## Prerequisites

- [x] @step read-claude-between-prompts

## Context

- `Agent` in `crates/duckchat-claude-acp/src/agent.rs` owns the loop: `step()` selects
  over parent and Claude lines, and `Turn` currently has `Idle` and `Prompt`. A `result`
  while idle is ignored in `finish_prompt`.

- `on_question` already dismisses AskUserQuestion whenever no prompt is pending, so task 3
  mostly reduces to keeping that true under `AgentTurn` plus its test.

- Agent tests drive the loop through the `Parent` harness (`request`, `until`,
  `until_update`) and the `SCRIPTED_CLAUDE_PY` peer.

## Tasks

- [x] 1. Track `Idle` / `PromptTurn` / `AgentTurn`; output while idle emits `agent_turn`
         started, and its `result` emits ended

- [x] 2. Queue a `session/prompt` that arrives during `AgentTurn`, and write it after that
         turn's `result`

- [x] 3. Complete AskUserQuestion during `AgentTurn` without accepting it and without a
         parent choice

- [x] 4. @spec harness/claude Between-prompt streaming: A turn Claude starts on its own is bracketed

- [x] 5. @spec harness/claude Between-prompt streaming: A prompt arriving during an agent turn waits for that turn

- [x] 6. @spec harness/claude Between-prompt streaming: AskUserQuestion during an agent turn is dismissed

## Outcomes

- An agent turn starts only on main-turn content while idle (`stream_event`, `assistant`,
  `user`, `tool_result` without a parent tool use id). Task, system and subagent lines
  never open one.

- When Claude exits during an agent turn, `agent_turn` ended is sent before
  `process_ended`, so brackets stay balanced. A user cancel sends no ended bracket; the
  host assigns the final state.
