# Agent turn follow-ups

Clear the composer defaults when an agent turn starts, and rebuild them when a promoted
agent turn ends.

## Prerequisites

- [x] @step agent-turn-promotion

## Context

- "An agent turn is open" is `session.notice_open()`. `agent_turn_promoted` from step 01
  is still unused until this step calls it.

## Tasks

- [x] 1. Extract the post-turn follow-ups from the `TurnComplete` arm in
         `crates/duckboard/src/main.rs` into a shared helper
         (`refresh_next_actions(true)`, reply oneshot, `sync_oneshot_chips`); the title
         summary stays with `TurnComplete`

- [x] 2. On `AgentTurnStarted`, call `clear_agent_default_prompts` and clear the next
         actions

- [x] 3. On `AgentTurnEnded`, run the shared helper only when `agent_turn_promoted`

- [x] 4. Make `refresh_next_actions` build an empty list while an agent turn is open

- [x] 5. @spec chat/default-prompts Next-action list: An open agent turn yields an empty list

- [x] 6. @spec chat/background-tasks Agent turn follow-ups: A promoted agent turn's end refreshes next actions and reply suggestions

- [x] 7. @spec chat/background-tasks Agent turn follow-ups: An interrupted agent turn's end leaves the follow-ups to the user's turn
