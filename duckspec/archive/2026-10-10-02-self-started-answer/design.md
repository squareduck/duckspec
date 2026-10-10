# Self-started turn answers - Design

The transcript builder decides, from stored message order alone, which self-started turn
renders as an Answer. Nothing new is stored. The same rule decides when a self-started
turn's end runs the post-turn follow-ups.

## Classification

Self-started turns are stored as today: a `NoticeStart` block followed by `notice: true`
messages. A turn **T**, whose `NoticeStart` is at message index *i*, is **promoted** when
both of these hold:

- **Last in its run:** no other `NoticeStart` comes after *i* before the first User
  message after *i* (or before the end of the session).

- **Not interrupted:** if there is a User message *j* after *i*, T is no longer open, and
  no `notice: true` content follows *j* before the next `NoticeStart` (or the end).

```
NoticeStart  NoticeStart  NoticeStart   User
  Notice       Notice       Answer       │      run ends at the user message
                                         ▼
NoticeStart · text · User · text ·  (user turn)
  Notice  ← interrupted: the user's own turn answers instead
```

One edge is accepted: the user sends while T is open, and T then ends with no further
content. T shows as a Notice while open and becomes an Answer once it closes, because all
of its content precedes the user's message. Its end does not run the post-turn follow-ups:
the user's turn is streaming by then, and its `TurnComplete` runs them (see Turn-end
follow-ups).

```rust
// interaction.rs
/// Message indices of `NoticeStart` blocks whose turn is promoted.
pub fn promoted_agent_turns(session: &ChatSession) -> HashSet<usize>;

/// Whether the latest self-started turn is promoted.
pub fn agent_turn_promoted(session: &ChatSession) -> bool;
```

The builder and the turn-end handling both use this one predicate, so the transcript and
the follow-ups can't disagree. Existing sessions render under the rule without migration.
Persistence, reload closing an open notice, cancel, and task tracking are unchanged.

## Transcript building

`build_transcript_segments` (`crates/duckboard/src/widget/agent_chat.rs`) handles a
`NoticeStart` in one of two ways:

```
| Turn | Segments |
| --- | --- |
| Not promoted | `Notice`, as today: text and tool summaries fold into one collapsed body |
| Promoted | `TranscriptSeg::AgentTurn { task_title, state }`, then the turn's messages through the normal path: Thinking, Activity, Answer |
```

`AgentTurn` is a one-line, non-collapsible marker in Notice styling, labelled with the
existing `notice_label` (`Notice · <task>`, plus ` ···` while open and ` · cancelled` when
cancelled). It is also the segment boundary that keeps the promoted Answer from coalescing
into an earlier Answer.

Because the promoted turn ends up as ordinary `Answer` blocks, the latest-Answer band,
jump landmarks, and `write`/`next` meta-card recognition follow with no changes of their
own.

**Live state:** a promoted open turn streams while `is_streaming` is false. Its liveness
follows `notice_open()` instead:

- `pending_reasoning` and `pending_text` append as live Thinking and Answer (not into
  Notice lines).

- The live-flag pass counts a turn as live when it is
  `is_streaming || (notice_open() && agent_turn_promoted())`.

A non-promoted open notice keeps streaming `pending_text` into its Notice.

**Demotion:** when a later self-started turn starts, the previous turn stops being last in
its run. The next build renders it as a Notice and its marker goes away. Per-block
collapse memory must not carry over from a block to whatever replaces it at that index
when a turn switches kind.

## Turn-end follow-ups

```
AgentTurnStarted ──► clear reply suggestions + next actions
                     (their Answer is about to be demoted)

AgentTurnEnded ──► promoted and no user turn streaming?
                        │
                       yes ──► post-turn follow-ups
                        │        refresh_next_actions(true)
                        │        reply-suggestion oneshot
                        no
                        ▼
                  nothing (the user's TurnComplete runs them)
```

- **Shared helper:** the `TurnComplete` arm in `crates/duckboard/src/main.rs` contributes
  a post-turn helper (refresh `next` actions with the ghost at the first action, reply
  oneshot via `last_assistant_and_user`, sync oneshot chips). `TurnComplete` and promoted
  `AgentTurnEnded` both call it.

- **Title summary** stays tied to `TurnComplete`; a self-started turn never carries the
  user's intent.

- **Start reset:** `AgentTurnStarted` applies the same reset as `send_prompt_text`
  (`clear_agent_default_prompts`) and clears `next` actions.

- **User turn in flight:** `agent_turn_ended` runs the follow-ups only when
  `agent_turn_promoted` holds and `session.is_streaming` is false. A promoted turn ending
  while the user's turn streams can only be the accepted edge. Order alone can't tell it
  apart, so the streaming check catches it, and that user turn's `TurnComplete` gives the
  composer its defaults.

- **While open:** `refresh_next_actions` treats the session as having no trailing
  assistant text while a self-started turn is open, so chrome rebuilds during the turn
  can't re-arm actions from the previous Answer.

- `last_assistant_and_user` already ignores the notice flag and needs no change.

## Rejected alternatives

- **Storing the classification on messages:** it depends on what comes later, so it would
  mean rewriting persisted turns on demotion and backfilling old sessions.

- **Splitting an interrupted turn** into an Answer before the user's message and a Notice
  after it: two kinds for one turn, and the user's own turn is the reply anyway.

- **Expanding the Notice body in place:** landmarks and meta cards would have to look
  inside Notice chrome.

- **An invisible break with no marker:** two Answers in a row with no visible reason for
  the second.

- **Storing where an agent turn ends,** so a turn the user sent into is never promoted: it
  breaks "nothing new is stored" and needs a migration. The streaming check covers the
  only behavior where the edge matters.
