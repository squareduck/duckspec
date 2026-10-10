# Chat background tasks

Harnesses sometimes run work that outlives the tool call or turn that started it, such as
subagent surveys or background commands. Duckboard keeps that work visible from start to
finish and stops it with the same single cancel as a turn.

## Task model

A turn still ends at the harness result and does not wait for its tasks. Tasks belong to
the session and remember the tool call that spawned them. Each task id is one entry,
updated in place as updates arrive.

```
             task update               task update (final)
  (new) ───────────────────► running ──────────────────────► completed | failed | cancelled
                                │
                                │ cancel / process end / reload
                                ▼
                     cancelled | interrupted   (assigned by duckboard)
```

`interrupted` never comes from a harness. Duckboard assigns it when the process that ran
the task is gone and no final state can arrive.

## Where work shows up

- **Anchor.** The first update for a task places an anchor at the current transcript
  position. A harness reports a task right after the tool call that spawned it, so the
  anchor sits beside that call. The anchor renders the task's current state, progress, and
  summary.

- **Running indicator.** While any task is running, an indicator near the composer
  summarizes the running work and leads back to the task's anchor, so background work
  stays visible after the user scrolls past it.

## Agent turns

When a task finishes, a harness may react without a user message. Each such agent turn is
stored as a **notice**: its content is kept apart from the user's turns and linked to the
most recently finished task. The user may send while an agent turn is still streaming;
content inside the agent turn's brackets stays with that turn, and the user's turn follows
it.

The agent turns between two user messages form a run. Only the last turn of a run is what
the agent actually said to the user, such as a review compiled after its subagents finish.
That turn is **promoted** to an answer. The earlier turns are progress and stay collapsed
notices.

```
user ─► [turn] ─► agent ─► agent ─► agent ─► user
                  notice   notice   answer
                  └──────── run ────────┘

user ─► agent · user (sent during) · agent ─► (user turn answers)
        notice ← interrupted, never promoted
```

The rule uses only the order of stored turns and messages, so it never depends on what the
agent wrote or which tasks are still running. While a run grows, the newest turn shows as
the answer and is demoted when another agent turn follows. A turn the user sent into stays
a notice when its content continues after the send, because the user's own turn answers
instead. If it ends with nothing after the send, order alone can't tell it apart from a
turn that finished first, so it is promoted.

A promoted turn is a full answer: it takes the answer landmarks, its `write` and `next`
meta cards are recognized, and the composer's defaults come from it. When an agent turn
starts, the next actions and reply suggestions of the previous answer are cleared. When a
promoted turn ends, they are rebuilt from it as after a completed user turn, unless the
user's own turn is already running. That turn rebuilds them when it completes.

## Stopping and failure

```
| Trigger                 | Running tasks | Open notice |
|-------------------------|---------------|-------------|
| User cancel             | cancelled     | cancelled   |
| Process end             | interrupted   | —           |
| Session reload          | interrupted   | closed      |
```

Cancel is the single stop for everything the harness is doing. It is available while a
turn streams or any task runs, including when only background work remains.

## Harness neutrality

Duckboard is fed by neutral task, agent-turn, and process-end events. Claude is the first
harness that produces them. A harness that does not produce them simply shows no tasks or
notices.
