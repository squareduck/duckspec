# Agent turn promotion

Add the order-only promotion predicate that the transcript and turn-boundary handling
share.

## Tasks

- [x] 1. Add `promoted_agent_turns(&ChatSession) -> HashSet<usize>` and
         `agent_turn_promoted(&ChatSession) -> bool` in
         `crates/duckboard/src/area/interaction.rs`, following the design's last-in-run
         and not-interrupted rules

- [x] 2. Update the two existing agent-turn tests' `@spec` backlinks to the renamed "Agent
         turns" requirement

- [x] 3. @spec chat/background-tasks Agent turns: An agent turn is stored as one notice linked to its task

- [x] 4. @spec chat/background-tasks Agent turns: A send during an agent turn keeps the notice and the new turn apart

- [x] 5. @spec chat/background-tasks Agent turn answer: The last agent turn of a run is promoted until another follows

- [x] 6. @spec chat/background-tasks Agent turn answer: An agent turn the user sent into is not promoted
