# @ Chat transcript

## ~ Segment model

A turn is presented as an ordered list of segments, not one bubble per event. Contiguous
assistant content of the same kind coalesces; a kind switch opens a new segment.

```
stream / stored blocks          segments
──────────────────────          ────────
Reasoning*                  →   Thinking
(ToolUse | ToolResult)*     →   Activity  (one group, N rows)
Text*                       →   Answer
Task anchor                 →   Task      (live task state)
agent turn, not promoted    →   Notice    (one per agent turn)
agent turn, promoted        →   Agent-turn marker, then Thinking / Activity / Answer
```

User and system messages remain their own segments. While a turn streams, pending
reasoning and pending answer text feed live Thinking and Answer segments until they are
flushed into committed content blocks. When thought runs while an answer draft is still
open (not yet committed), the live transcript shows **one** Thinking segment and **one**
Answer segment for that draft — the answer body may rewrite in place; it does not stack
extra Answer bubbles for the same draft.

```
| Segment           | Source                         | Role in the UI                  |
| ----------------- | ------------------------------ | ------------------------------- |
| Thinking          | Reasoning content + pending    | Why (secondary)                 |
| Activity          | Tool use/result runs           | What it did (tertiary)          |
| Answer            | Text content + pending         | Reply (primary)                 |
| Task              | Task anchor + task entry       | Background work (live state)    |
| Notice            | Content of one agent turn      | Harness reacting on its own     |
| Agent-turn marker | Start of the promoted turn     | Why the agent spoke unprompted  |
```

A Task segment renders the session's current entry for that task, so it changes in place
as the task progresses. Which agent turn is promoted, and the task model and final states,
belong to `chat/background-tasks`.

A promoted agent turn builds exactly like a user-started turn, so its Answer takes the
latest-answer landmarks and meta-card recognition. The marker is a single line carrying
the linked task, and it keeps that Answer from coalescing into an earlier one. An open
promoted turn streams its pending reasoning and text as live Thinking and Answer even
though no user turn is streaming. When a later agent turn demotes it, the turn renders as
a Notice again and its marker disappears.
