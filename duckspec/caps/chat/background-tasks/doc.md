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

## Notices

When a task finishes, a harness may react without a user message. That agent turn is kept
as a **notice**: its content is stored apart from the user's turns, grouped as one notice
in the transcript, and linked to the most recently finished task. A notice is not an
Answer, so it does not take answer landmarks, reply suggestions, or next actions from the
user's last turn. The user may send while an agent turn is still streaming; content inside
the agent turn's brackets stays in the notice, and the user's turn follows it.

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
