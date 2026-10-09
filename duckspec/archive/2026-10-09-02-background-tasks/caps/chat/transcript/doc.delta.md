# @ Chat transcript

## @ Segment model

A turn is presented as an ordered list of segments, not one bubble per event. Contiguous
assistant content of the same kind coalesces; a kind switch opens a new segment.

```
stream / stored blocks          segments
──────────────────────          ────────
Reasoning*                  →   Thinking
(ToolUse | ToolResult)*     →   Activity  (one group, N rows)
Text*                       →   Answer
Task anchor                 →   Task      (live task state)
notice content*             →   Notice    (one per agent turn)
```

User and system messages remain their own segments. While a turn streams, pending
reasoning and pending answer text feed live Thinking and Answer segments until they are
flushed into committed content blocks. When thought runs while an answer draft is still
open (not yet committed), the live transcript shows **one** Thinking segment and **one**
Answer segment for that draft — the answer body may rewrite in place; it does not stack
extra Answer bubbles for the same draft.

```
| Segment  | Source                         | Role in the UI                  |
| -------- | ------------------------------ | ------------------------------- |
| Thinking | Reasoning content + pending    | Why (secondary)                 |
| Activity | Tool use/result runs           | What it did (tertiary)          |
| Answer   | Text content + pending         | Reply (primary)                 |
| Task     | Task anchor + task entry       | Background work (live state)    |
| Notice   | Content of one agent turn      | Harness reacting on its own     |
```

A Task segment renders the session's current entry for that task, so it changes in place
as the task progresses. A Notice is never an Answer. The task model, notices, and their
final states belong to `chat/background-tasks`.

## @ Collapse defaults

```
| Segment  | Live default | Settled / reload default | Auto-collapse            |
| -------- | ------------ | ------------------------ | ------------------------ |
| Thinking | expanded     | collapsed                | when Answer follows or   |
|          |              |                          | the turn completes       |
| Activity | expanded     | collapsed                | when Answer follows or   |
|          |              |                          | the turn completes       |
| Answer   | always shown | always shown             | not collapsible          |
| Notice   | collapsed    | collapsed                | —                        |
```

If the user toggles a Thinking, Activity, or Notice segment, that choice wins: later
auto-collapse does not force it shut again for that segment. Task segments are a single
line and do not collapse.

Collapsed Thinking labels use line count (`Thinking · N lines`), not duration.
