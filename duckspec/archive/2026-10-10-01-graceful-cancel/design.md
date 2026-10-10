# Graceful cancel - Design

The shared ACP client ends every agent child the same way: stdin close, a bounded wait of
3 s, then a kill of the child's whole process group. When a main-path prompt is cancelled,
the client first sends a polite `session/cancel` notification and drains the reply. Owned
agents receive the cancel mid-turn and stop their CLI natively first, with a signal
fallback.

## Layers

```
 duckboard ── AgentHandle::cancel (fire-and-forget) ──► worker (serial)
                                                          │
                                                 AcpTurn (shared client)
                                                          │ session/cancel · stdin · killpg(G)
                                                          ▼
                                agent child = leader of process group G
                                  ├─ claude / codex app-server / grok   (in G)
                                  │    └─ tool subprocesses              (in G)
```

```
| Layer                                         | Owns                                                       |
| --------------------------------------------- | ---------------------------------------------------------- |
| AcpTurn (crates/duckchat/src/acp/turn.rs)     | polite cancel, drain, end(), group sweep, Drop             |
| Runtimes (crates/duckchat/src/acp/runtime.rs) | calling end() on every teardown path                       |
| Owned agents (duckchat-claude-acp, -codex-acp)| mid-turn cancel receipt, native interrupt, signal fallback |
| Worker / duckboard                            | unchanged: cancel fire-and-forget, TurnComplete after end  |
```

## Host cancel protocol

When the turn's cancel flag is set, `AcpTurn`:

1. Writes `{"method":"session/cancel","params":{"sessionId":…}}` as a notification (no
   id). Pending choices complete as cancelled, as today.

2. Drains for up to `CANCEL_GRACE` (3 s): `session/update` is still forwarded;
   agent→client requests are answered cancelled / auto-completed; the prompt response (any
   `stopReason`) ends the drain.

3. Calls `end()` — on a clean reply, grace expiry, EOF, or write error alike.

4. Returns `Err(Cancelled)`; the worker emits `TurnComplete`.

Decisions:

- Main heat always ends on cancel, even after a clean reply; the warm-runtime contract is
  unchanged and the next send re-warms.

- `AgentHandle::cancel` stays non-blocking. The serial worker emits `TurnComplete` only
  after `end()`, so a queued send cannot race the old process.

- Drain updates are forwarded; duckboard's existing `cancel_in_flight` re-capture records
  the grown draft for `chat/cancel-resync`.

## Process-group ownership

- `AcpTurn::spawn_with` sets `.process_group(0)` and records `pgid` (= child pid). Every
  `AgentLaunch` inherits this; launches are unchanged.

- Agents and CLIs below the leader never create a new group, so everything a turn starts
  belongs to G — including orphans reparented to launchd.

- Every teardown finishes with `killpg(pgid, SIGKILL)`, even when the leader already
  exited. The sweep runs right after the leader is reaped, making group-id reuse
  negligible.

- `kill_on_drop(true)` is replaced by `impl Drop for AcpTurn` doing the synchronous
  `killpg`.

- `duckchat` gains a direct `libc` dependency under `cfg(unix)`; non-Unix keeps a
  leader-only kill.

Rejected: per-layer groups (agent puts its CLI in its own group) — the host sweep could no
longer reach the CLI tree.

Accepted residual: processes that `setsid`/`setpgid` themselves leave G; only their own
parent can clean them up, which is why agents let the CLI exit gracefully rather than
SIGKILL it first.

## Teardown primitive

```rust
/// End this agent child: stdin close, bounded wait for the leader, then a
/// process-group sweep. Idempotent. Polite cancel of an in-flight prompt
/// happens before this, in the turn-cancel path.
pub async fn end(&mut self, grace: Duration);
```

`end()` replaces the SIGKILL helper `AcpTurn::cancel`.

```
| Path                                        | Teardown                                               |
| ------------------------------------------- | ------------------------------------------------------ |
| Turn cancel                                 | drain (above), then end()                              |
| Idle cancel / AgentHandle::shutdown         | end()                                                  |
| Turn failure / early stopReason             | end()                                                  |
| Child exited itself (ProcessEnded, dead)    | immediate sweep of G                                   |
| Oneshot timeout or error                    | end() — stdin close, then group sweep; no polite       |
|                                             | cancel (nothing in a oneshot is worth draining)        |
| Dropped without end()                       | Drop sweep                                             |
| Duckboard quit                              | Drop sweep only — quit never waits on grace            |
| Duckboard hard exit (no destructors)        | agent stdin-EOF path runs its stop routine; tool       |
|                                             | processes in G may survive (accepted)                  |
```

## Agent-side cancel

Receipt:

- Both agents accept `session/cancel` as a notification. The request form stays accepted
  and is answered `{}`.

- Claude: the existing `step` select loop already reads the parent mid-turn; only the
  notification dispatch is added.

- Codex: stdin moves to a reader task feeding an `mpsc` channel (as in Claude).
  `run_turn_stream` selects on Codex events *or* parent lines, and so does the
  questionnaire wait. A cancel during a questionnaire completes it as cancelled, then
  stops the turn.

Stop routine (shared shape, one implementation per agent):

```
 t=0      session/cancel
 ≤1.5s    native interrupt, wait for the turn to end
            claude: control_request {subtype:"interrupt"} → `result`
            codex:  turn/interrupt → turn/completed
 ≤0.5s    close CLI stdin + SIGTERM, wait for exit
 then     SIGKILL CLI; reply to the prompt with stopReason "cancelled"; end heat
```

- The interrupt is best-effort; no answer in time falls through to signals.

- Agent-local constants (1.5 s, 0.5 s) must sum below the host `CANCEL_GRACE`; an overrun
  is still ended by the host sweep.

- Updates arriving before the turn ends are forwarded.

- Claude emits `cancelled` task updates for running background tasks
  (`cancelled_task_updates`) before replying, as on respawn.

- The same routine runs on each agent's other exit paths: parent stdin EOF and Claude's
  respawn after a model change. With no turn in flight it skips straight to the signal
  stage.

## Spec impact

- `harness/acp-client`: the "cancelling … SHALL kill the main agent child" requirement
  becomes polite cancel → `end()` → group sweep.

- `harness/warm-runtime`, `harness/claude`, `harness/openai-codex`: cancel scenarios
  updated accordingly.
