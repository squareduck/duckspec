# Background tasks

Make background work that a harness starts visible in duckboard in real time: when it
starts, what it's doing, how it ends, and what the agent says about it afterwards. Today
that work happens out of sight.

Harnesses such as Claude Code sometimes launch work that outlives the tool call or turn
that started it, like subagent surveys of the codebase or background commands. Duckboard
currently loses track of this work, for several reasons:

- The Claude agent reads Claude's output only while a prompt is running and stops at the
  first `result`. Anything emitted after that waits unread until the next prompt, where it
  either goes missing or is credited to the wrong turn.

- Task lifecycle lines from Claude are dropped.

- Subagent output can't be told apart from the main agent's output.

- The neutral agent event model can't represent work that runs outside a turn.

The ACP architecture isn't the obstacle, because `session/update` is a notification stream
that can flow between turns. The gaps are on both sides of it.

```
harness output ──► agent reader (always on) ──► neutral events ──► host listener (while warm) ──► UI
                   today: only during a prompt                     today: only during a turn
```

## Lifetime model

The session owns background tasks, while each task remembers the turn and tool call that
spawned it.

```
              user prompt                       result
 turn    ──────●══════════════════════════════════●
                  │ spawns
 task             └──● running ── progress ──● completed / failed / cancelled / interrupted
                                              │
 notice                                       └──● agent's unprompted response (light)
```

```
| Rule | Behavior |
| --- | --- |
| Turn end | A turn still ends at the harness `result`. It doesn't wait for its background tasks, and the composer frees up. |
| Task states | `running → completed / failed / cancelled / interrupted`. Every task reaches a final state. If a task is still running when the process dies or the app restarts, it becomes `interrupted`. It never shows "running" forever. |
| Visibility | The transcript shows each task where it was spawned. A session-level indicator lists the running tasks, so they stay visible after you scroll past. |
| Unprompted output | When the harness reacts to a finished task without a user message, its response appears as a **light notice** at the end of the transcript, linked to its task. It is not a full turn, so the latest-Answer landmarks stay on real answers. |
| Warmth | While tasks are running, the process counts as warm and is not allowed to go cold. |
| Cancel | **One global cancel** stops the current turn and every running task, which become `cancelled`. It is also available when tasks are running with no turn in progress. |
```

Foreground subagents follow the same model. They are tasks with a parent that happen to
finish before their turn does, which also stops nested activity from being mixed into the
main stream.

## Neutral by design

Background work is described by harness-neutral, session-scoped events: task started,
progress, finished, and unprompted agent notices. These events may arrive outside a turn.
Claude is the first harness to emit them. Codex and Grok can add support later without
host changes, and until then they simply never emit these events.

## Boundaries

- Per-task cancel is out of scope. One global cancel covers stopping the harness.

- Implementing background tasks for Codex or Grok is out of scope.

- Full turns for unprompted agent output were considered and rejected in favor of light
  notices.

## Open questions

- Claude Code's actual stream-json lines for background task lifecycle and subagent
  attribution have not been observed yet. A raw capture from a background run should
  ground the mapping before it is designed.
