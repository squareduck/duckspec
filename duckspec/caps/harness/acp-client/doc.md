# ACP client

Shared Agent Client Protocol (ACP) client runtime for every coding harness. Providers only
supply the agent launch and harness-specific framing; the client owns spawn, session
open/resume, event mapping, and main-path process heat.

## Role

```
Provider (grok | claude-code | …)
   │  AgentLaunch + turn request
   ▼
ACP client runtime
   │  JSON-RPC over stdio
   ▼
Agent process (native or workspace adapter)
```

Duckboard and the chat worker never speak a harness-specific wire protocol for turns.
Switching harness changes which launch the provider builds, not which client stack runs
the turn.

## Turn lifecycle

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

## Dialect profile

The client accepts a fixed profile of `session/update` shapes and maps them to neutral
agent events. Adapters that are not first-party ACP agents must emit this profile; native
agents (such as grok) already do.

```
session/update                 agent event
─────────────────────────────  ─────────────────────────────
agent_message_chunk        →   content (assistant text)
agent_thought_chunk        →   reasoning (separate channel)
tool_call                  →   tool use  (id, name, input)
tool_call_update (done)    →   tool result (same id, output)
total-token telemetry      →   usage update (used + window)
task                       →   task (id, parent, title, state, progress, summary)
agent_turn started/ended   →   agent turn start / end
process_ended              →   process end
```

Missing optional shapes (for example reasoning chunks) simply produce no reasoning events;
they do not fail the turn. A harness with no background work never sends `task`,
`agent_turn`, or `process_ended`.

## Session identity

Session ids are agent-assigned and harness-bound. The client surfaces the id returned at
open/load for persistence, and if the agent rebinds the id during the turn (a different id
than open returned), surfaces the rebound id so the host persists the durable one for the
next `session/load`. A load that fails because the session is gone surfaces
session-not-found so the host can clear the id and open a fresh session.

## Oneshot path

Title summaries and reply suggestions use the same ACP client machinery on a separate
oneshot path (process heat and N=1 isolation are owned by the warm runtime capability).
The client does not resume a prior oneshot conversation across those calls.

## Between turns

A hot main path is read continuously rather than only while a request waits for its
response. Updates the agent sends while no turn is in progress are translated as usual and
delivered right away. Agent→client requests that arrive while idle are completed without
host UI, the same way the oneshot path completes them. If the agent child exits without a
cancel, the client reports process end, whether or not a turn was in progress. A JSON-RPC
line that arrives in several pieces is always delivered whole.

## Teardown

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
