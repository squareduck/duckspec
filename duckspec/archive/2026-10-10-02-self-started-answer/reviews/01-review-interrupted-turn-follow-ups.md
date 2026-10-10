# Review: Self-started turn answers

Promotion, transcript building, and live streaming are sound. One gap in the design's
follow-up flow lets a turn the user sent into run the post-turn follow-ups during the
user's own turn.

## Scope

Reviewed:

- the proposal and design

- the `chat/background-tasks`, `chat/transcript`, and `chat/default-prompts` deltas

- steps 01–03

- the working-copy diff in `crates/duckboard/src/area/interaction.rs`,
  `crates/duckboard/src/main.rs`, `crates/duckboard/src/widget/agent_chat.rs`, and
  `crates/duckboard/src/widget/text_edit/state.rs`

Also ran `ds check` (ok), `ds audit self-started-answer` (ok), and
`cargo test -p duckboard` (483 passed).

## Summary

```
| # | finding | resolution | → next |
| --- | --- | --- | --- |
| 1 | Interrupted turn with no later content runs follow-ups mid user turn | Skip follow-ups on `AgentTurnEnded` while a user turn is streaming | /ds-design |
```

## Findings

### 1. Interrupted turn with no later content runs follow-ups mid user turn

**Where:**

- `design.md`: the Classification accepted edge and the Turn-end follow-ups flow
- `crates/duckboard/src/area/interaction.rs:4881`: `promoted_agent_turns`
- `crates/duckboard/src/area/interaction.rs:4932`: `agent_turn_ended`
- `caps/chat/background-tasks/doc.delta.md`: "A turn the user sent into stays a notice"

**Evidence:** The design accepts one edge case: the user sends while agent turn T is open,
and T ends with no further content. Stored order alone can't tell this apart from a turn
that closed before the user spoke, so T is promoted once it closes. The design only covers
how this looks in the transcript. Its follow-up flow runs the post-turn follow-ups for any
promoted `AgentTurnEnded`. So `agent_turn_ended` calls `post_turn_follow_ups` while the
user's turn is still streaming:

- `refresh_next_actions(true)` rebuilds the list from T's `next` card.
- A reply-suggestion oneshot for T's text may start.

The spec scenario "An interrupted agent turn's end leaves the follow-ups to the user's
turn" ("GIVEN an agent turn the user sent into") covers this case. The existing test only
exercises content arriving after the send, so it passes. The doc delta's claim that such a
turn "stays a notice" is also false in this case.

**Impact:** This happens when the user sends after T's final text but before
`AgentTurnEnded` arrives. One reply oneshot model call is wasted: the user's
`TurnComplete` changes the generation, so the result is discarded. T's next actions are
briefly armed during the user's turn. No data is lost, and the transcript stays correct.

**Discussion:**

- Never promoting a turn the user sent into would require storing the turn's end position.
  That breaks "nothing new is stored" and the no-migration goal.

- Accepting the behavior would mean narrowing the spec scenario, which weakens the
  contract.

- Gating the follow-ups on no user turn streaming keeps the accepted display edge and
  leaves the scenario as written, at the cost of a one-line guard.

**Resolution:** When `AgentTurnEnded` arrives while a user turn is streaming, it leaves
the follow-ups to that turn's `TurnComplete`, even if the agent turn is promoted. The
transcript classification is unchanged.

**Next:** `/ds-design`:

- Amend the Turn-end follow-ups flow (and the accepted-edge note) so follow-ups run only
  when the turn is promoted and no user turn is streaming.

- Then `/ds-spec` softens the `chat/background-tasks` doc wording about turns the user
  sent into.

- Then `/ds-step` adds the `!session.is_streaming` guard in `agent_turn_ended`, with a
  test for the case where no content arrives after the send.

## Outcome

Not ready to archive. Amend the design's follow-up flow first. The doc wording and the
guard with its test follow from that.
