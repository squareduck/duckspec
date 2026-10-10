# @ ACP client

## ~ Turn lifecycle

The main path keeps one agent child warm across turns when possible:

```
[if cold] spawn launch + initialize
   │
session/new        (no prior session id)   ─┐
session/load       (prior session id)      ─┴─▶ session id (surfaced to caller)
   │
session/prompt                 stream session/update → agent events
   │                           mid-turn agent→client requests (below)
   │                           (agent may rebind session id → surface again)
   │
process stays up               updates keep flowing between turns
                               (until cancel, handle shutdown, or process end)
```

Initialize models may carry an effort scale, a default level plus the levels the agent
sent. An optional catalog object on the handshake reports whether the agent's catalog
fetch succeeded and, when the agent sent one, when that catalog expires. A handshake with
no catalog object is a normal model list with no expiry.

`session/prompt` includes `effort` when the turn request has a level, and omits it
otherwise. `reasoningEffort` remains the reasoning-mode field.

Cancel asks before it forces:

```
cancel ─► session/cancel (notification) ─► drain ≤ cancel grace (updates still delivered)
                                             │ prompt reply / grace expiry / EOF
                                             ▼
                                end: close stdin → wait ≤ cancel grace → sweep process group
```

Cancel always ends the main child, even after a clean reply. The next turn may spawn again
and still resume a conversation session id when one is supplied.

Mid-turn agent→client requests on the main path:

```
| Request                                                | Main path                                      |
|--------------------------------------------------------|------------------------------------------------|
| `session/request_permission` (allow/reject kinds only) | Auto-select allow; no host UI                  |
| Permission product options (not only allow/reject)     | User-choice event; prompt from toolCall title when present |
| Structured question (`x.ai/ask_user_question`, etc.)   | User-choice event; prompt from questionnaire; park for host |
| Unknown method                                         | Safe non-blocking completion                   |
```

The host answers a parked choice with a selection, a custom freeform answer, or cancel;
turn cancel also completes a pending choice as cancelled. Custom freeform completes the
request successfully (answer payload is the free text), not as cancelled. Oneshot path
never parks on host UI for these requests.

## + Teardown

Each agent child leads its own process group; the agent's backend CLI and that CLI's tool
subprocesses inherit it, including processes later reparented after their parent died.
Every way the client finishes with a child ends in a sweep of that group:

```
| Trigger                                   | Ending                                  |
| ----------------------------------------- | --------------------------------------- |
| Turn cancel                               | drain, then end                         |
| Idle cancel, handle shutdown, turn failure| end                                     |
| Oneshot timeout or error                  | end (stdin close, then group sweep)     |
| Child exits on its own                    | immediate group sweep                   |
| Client dropped without teardown           | synchronous group sweep                 |
```

`end` closes the child's stdin, waits up to the cancel grace for it to exit, then kills
the group. A process that deliberately leaves the group (`setsid`) is outside this
guarantee; owned agents stop their CLI gracefully so it can clean up such work itself.
