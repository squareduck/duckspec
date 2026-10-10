# @ OpenAI Codex harness

## ~ Session lifecycle

```
session/new(cwd)  ─► thread/start  ─┐
                                    ├─► session/prompt
session/load(cwd) ─► thread/resume ─┘          │
                                               ▼
                                  turn/start + dangerFullAccess
                                               │
                                               └─► stream profile updates
```

New conversations open a Codex thread immediately so the id the host persists is the real
thread id from the first open. The agent keeps one app-server child warm across main turns
when possible; a later turn after cancel may spawn again and still resume the stored
thread id.

Full local access is attached explicitly to every turn. It is independent of app-server
process heat and requires no repository context to reconstruct after a restart.

Parent messages are read while a turn streams, so a `session/cancel` notification — or the
parent closing stdin — stops the turn within the agent stop budget:

```
session/cancel ─► turn/interrupt ─► turn/completed? ──yes──► reply `cancelled`
                        │ no, within stop budget
                        ▼
                 SIGTERM app-server ─► SIGKILL ─► reply `cancelled`
```

A cancel that arrives while a structured question waits on the parent completes the
questionnaire as cancelled before stopping the turn. Heat always ends.
