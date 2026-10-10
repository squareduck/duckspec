# Self-started turn answers

When the harness runs several turns on its own in a row, the last one is shown as an
Answer, so a result the agent delivers after background work isn't hidden as a collapsed
Notice.

Today Duckboard stores and renders every turn the harness starts on its own as a Notice:
greyed out, collapsed, and kept apart from the Answers. That fits progress updates ("Agent
3 of 6 is done"). It fails when the agent waits for background tasks and then presents its
actual result in one of those turns. A `/ds-review` that fans out to review agents and
compiles the findings after the last one finishes ends up collapsed as the final Notice.
The agent itself is fine: replying to the Notice continues the work normally. The problem
is only how Duckboard classifies the turn.

```
user ─► [turn] ─► self ─► self ─► self ─► user ─► …
                  Notice  Notice  Answer
                  └── run of self-started turns ──┘
                    last one in the run = Answer
```

The rule uses only the order of events: in a run of consecutive self-started turns, the
last one before the user speaks (or before now) renders as an Answer, and earlier turns in
the run stay Notices. While a run is still growing, the newest turn shows as an Answer and
becomes a Notice once another self-started turn follows. After the user replies, the last
turn of the run stays an Answer in history.

That Answer is a full Answer. It is the latest-Answer landmark for contrast and jumps, and
its `write` and `next` meta cards are recognized. Reply suggestions read it like any other
answer.

Rejected directions:

```
| Direction | Why rejected |
| --- | --- |
| Answer only when no task is still running at turn start | Depends on model behavior: long-lived tasks (dev servers), an agent that stops waiting, or tasks finishing during a turn all misclassify |
| Every self-started turn is an Answer | Deterministic, but progress updates add noise to the transcript |
| Restyle the last Notice only | Meta cards, landmarks, and reply suggestions would still miss it |
| Inspecting turn text | Breaks whenever the model words things differently |
```

Boundaries: this changes only how Duckboard classifies and presents self-started turns.
The harness side, task tracking, and cancel semantics are unchanged. The issue appears
only with the Claude Code harness, since the Codex harness doesn't start turns on its own.
Existing stored sessions should render under the new rule without migration.
