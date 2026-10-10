# Graceful cancel

Cancelling a turn actually stops the agent's work: the host asks politely first and kills
the agent's whole process tree only as a backstop, the same way for every harness.

## Problem

Today the host cancels a turn by SIGKILLing the ACP agent child. That kill is uncatchable,
so the agent's own cleanup never runs and the CLI it started is orphaned. For Claude,
`claude` keeps executing the turn — tool calls, file edits, and session transcript entries
— while duckboard has stopped receiving updates and can no longer see it.

```
 host                       ACP agent child              harness CLI
 ────                       ───────────────              ───────────
 cancel ──SIGKILL──────►    dies, cleanup skipped
                                                         orphaned, keeps
                                                         running the turn
```

The agents already contain correct cancel logic (a `session/cancel` handler and
parent-stdin-EOF teardown); the host simply never triggers it. The current
`harness/acp-client` requirement ("cancelling … SHALL kill the main agent child") encodes
the defect.

The problem is not Claude-specific:

- Codex shares the host cancel path and leaves `codex app-server` exposed the same way.

- Grok launches through a login shell, so killing the direct child can orphan the real
  `grok` process even without an intermediate agent.

## Direction

Cancel is complete only when the turn has stopped **and** every process the agent started
is gone.

```
 cancel
   │
   ▼
 send session/cancel ──► agent stops work, answers prompt `cancelled`
   │                                   │
   │ no answer within grace period     ▼
   ▼                              done (clean)
 kill the agent's process group (agent + CLI + any wrapper shell)
```

- **Polite first** — the shared host sends ACP `session/cancel` as a notification and
  keeps reading until the in-flight prompt resolves with stopReason `cancelled`.

- **Backstop** — if that does not happen within a short grace period, the host kills the
  agent's whole process group, not just the direct child.

- **Owned agents** — handle `session/cancel` as an ACP notification while a prompt is in
  flight, and never leave their own subprocesses running after they exit.

- **Generic** — the behavior lives in the shared ACP client runtime, so Claude, Codex, and
  Grok all get it; external agents that ignore polite cancel are still covered by the
  backstop.

Out of scope: changing how the cancelled turn's visible draft is recorded for
`chat/cancel-resync`.

## Open questions

- Length of the grace period before the backstop.

- Whether cancel returns to the caller immediately or after teardown completes — a send
  right after cancel must not race the old process.

- Whether the Codex agent currently reads `session/cancel` while a prompt is in flight
  (its loop appears to handle it as a request and may block until the turn ends).

- Whether the external grok CLI honors `session/cancel`.
