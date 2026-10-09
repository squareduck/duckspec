# Show tasks and notices in the transcript

Build Task and Notice segments and render them.

## Prerequisites

- [x] @step store-tasks-and-notices-in-the-session

## Context

- `build_transcript_segments` has a placeholder arm that skips `Task` and `NoticeStart`,
  and notice messages still render as Answers until this step.

- Group notices by `ChatMessage.notice`, not by contiguity: a send during an agent turn
  puts the user's message between notice messages.

- `is_streaming` stays false during an agent turn, so live notice text in `pending_text`
  is not drawn by the current `if session.is_streaming` live-buffer branch. Use
  `session.notice_open()` too.

- The design says answer landmarks, reply suggestions and empty-Enter defaults skip
  notices, but no step's tasks cover this yet.

## Tasks

- [x] 1. In `build_transcript_segments`, turn a `Task` anchor into a Task segment backed
         by the live entry, and group notice messages into one Notice segment

- [x] 2. Render a single-line Task segment that expands to its summary, and a collapsed
         Notice segment that shows its task link

- [x] 3. @spec chat/transcript Segment construction: A task anchor yields a Task segment showing the task's current state

- [x] 4. @spec chat/transcript Segment construction: Notice content yields one Notice segment, never an Answer

- [x] 5. @spec chat/transcript Collapse defaults: A Notice segment starts collapsed

## Outcomes

- Task and Notice blocks reuse the Activity view: a muted header with a chevron and a
  quiet body. A Task's body is its summary, and a Notice's body is its text plus `·` tool
  lines. Reasoning and tool results inside a notice are not shown.

- Task segments start collapsed and stay collapsed unless the user opens them, which
  matches "single line that expands to the summary".

- Notices are no longer `BlockKind::Assistant`, so answer landmarks skip them. Reply
  suggestions and empty-Enter defaults still read session messages and do not skip notice
  content yet; see this step's Context.
