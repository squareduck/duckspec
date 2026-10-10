# Follow-ups wait for a running user turn

A promoted agent turn that ends while the user's own turn streams leaves the follow-ups to
that turn's `TurnComplete`, as the design and review 01 require.

## Prerequisites

- [x] @step agent-turn-follow-ups

## Context

- The existing interrupted-turn test only sends content after the user's message, so it
  never reaches the accepted edge where the agent turn ends with nothing after the send
  and is promoted. Extend that test rather than adding a second one for the same scenario.

## Tasks

- [x] 1. In `agent_turn_ended` (`crates/duckboard/src/area/interaction.rs`), run
         `post_turn_follow_ups` only when `agent_turn_promoted` holds and
         `session.is_streaming` is false

- [x] 2. @spec chat/background-tasks Agent turn follow-ups: An interrupted agent turn's end leaves the follow-ups to the user's turn
