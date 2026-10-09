# Neutral background events

Add the neutral task, agent-turn, and process-end events, and map their profile updates in
the shared client.

## Tasks

- [x] 1. Add `TaskUpdate`, `TaskState`, `AgentTurnStarted`, `AgentTurnEnded`, and
         `ProcessEnded` to `AgentEvent` in `crates/duckchat/src/event.rs`

- [x] 2. Map the `task`, `agent_turn`, and `process_ended` profile updates in `map_update`
         (`crates/duckchat/src/acp/event.rs`)

- [x] 3. Make duckboard's `duckchat::AgentEvent` match in `crates/duckboard/src/agent.rs`
         skip the new variants for now, so the workspace builds

- [x] 4. @spec harness/acp-client Profile event translation: A task update surfaces as a task event

- [x] 5. @spec harness/acp-client Profile event translation: Session lifecycle updates surface as lifecycle events
