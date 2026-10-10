# Promoted turn in the transcript

Render the promoted agent turn as an ordinary turn behind a one-line agent-turn marker,
live while it is open.

## Prerequisites

- [x] @step agent-turn-promotion

## Context

- `promoted_agent_turns` is one linear pass over the messages; call it once per
  `build_transcript_segments` and reuse the set. `agent_turn_promoted` recomputes it, so
  avoid it inside per-message loops.

- Until this step and step 03 call them, the step 01 functions warn as dead code.

## Tasks

- [x] 1. Add `TranscriptSeg::AgentTurn { task_title, state }` and its one-line,
         non-collapsible block in Notice styling, labelled with `notice_label`

- [x] 2. In `build_transcript_segments`, emit the marker for a promoted `NoticeStart` and
         build that turn's messages through the normal path; keep folding non-promoted
         turns into a Notice

- [x] 3. Route `pending_reasoning` / `pending_text` of an open promoted turn into live
         Thinking and Answer; the live-flag pass treats
         `is_streaming || (notice_open() && agent_turn_promoted())` as live

- [x] 4. Keep per-block collapse memory from carrying over when a turn switches between
         Notice and promoted

- [x] 5. @spec chat/transcript Segment construction: A non-promoted agent turn yields one Notice segment

- [x] 6. @spec chat/transcript Segment construction: A promoted agent turn yields a marker then ordinary segments

- [x] 7. @spec chat/transcript Segment construction: An open promoted agent turn streams as a live Answer

## Outcomes

- The builder detects the open promoted turn as `notice_open()` with no Notice to fold
  into (the last `NoticeStart` was promoted), which is equivalent to
  `notice_open() && agent_turn_promoted()` without recomputing the set.

- Thinking in an open promoted turn closes once its Answer starts, the same as in user
  turns; the scenario wording in the transcript delta was corrected to match.

- Collapse memory now records each segment's kind and resets to first-sight defaults when
  the kind at an index changes.
