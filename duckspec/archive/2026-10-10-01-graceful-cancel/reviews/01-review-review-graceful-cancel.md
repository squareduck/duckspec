# Review: graceful cancel

The core cancel protocol and process-group teardown are sound and well tested. Three small
fixes are needed before archive: a design and doc row that describes behaviour the code
doesn't have, a stale Grok doc line, and a regression in how the Codex agent handles host
messages during a turn.

## Scope

Reviewed the proposal, the design, the cap deltas for `harness/acp-client`,
`harness/claude`, `harness/openai-codex` and `harness/warm-runtime`, all five steps, and
the working-copy diff across `duckchat`, `duckchat-claude-acp` and `duckchat-codex-acp`.
Also checked the unchanged `harness/grok` and `harness/openai-codex` caps for stale cancel
wording. `ds check`, `ds audit graceful-cancel`, the tests for all three crates and clippy
all pass.

## Summary

```
| # | finding | resolution | → next |
| --- | --- | --- | --- |
| 1 | Oneshot timeout is documented as a polite cancel, but none is sent | Fix the design and doc rows to say stdin close, then group sweep | /ds-design |
| 2 | Grok doc still says cancel kills the main agent child | Add a Grok doc delta describing polite cancel and the group sweep | /ds-spec |
| 3 | Codex agent drops non-cancel host messages during a turn | Hold them during the turn and handle them after it | /ds-step |
```

## Findings

### 1. Oneshot timeout is documented as a polite cancel, but none is sent

**Where:** `design.md` teardown table, row "Oneshot timeout or error";
`caps/harness/acp-client/doc.delta.md` Teardown table, same row;
`crates/duckchat/src/worker.rs:221-241`; `crates/duckchat/src/acp/runtime.rs:407`

**Evidence:** Both tables say a oneshot timeout or error ends the child "with a polite
cancel if a prompt is open". In the code, the worker enforces the oneshot time limit by
dropping the prompt future, then calls `oneshot.shutdown()`. That reaches `drop_child` →
`end(CANCEL_GRACE)`, which closes stdin, waits, and kills the group without ever sending
`session/cancel`. On the error path, the oneshot prompt runs with a `CancelToken::new()`
that is never cancelled, so the polite-cancel step in `request()` cannot run.

**Impact:** The actual behaviour is safe. Owned agents treat stdin closing as a cancel and
run their stop routine, and the group kill catches anything left over. But the design and,
after archive, the permanent `harness/acp-client` doc would describe behaviour that
doesn't exist.

**Discussion:** The alternative was to implement the claim: have the worker cancel the
oneshot token before giving up and drain the reply. That adds code and a new interaction
with the time limit, for no benefit. Polite cancel matters for main turns, where the user
sees the partial reply. A title or reply oneshot has nothing worth keeping, and the
stdin-close path already stops the CLI cleanly.

**Resolution:** Keep the current behaviour and fix the wording. The oneshot timeout and
error row becomes "end (stdin close, then group sweep)", with no polite cancel.

**Next:** `/ds-design` - fix the oneshot row in the design's teardown table, then carry
the same wording into the Teardown table in `caps/harness/acp-client/doc.delta.md`.

### 2. Grok doc still says cancel kills the main agent child

**Where:** `duckspec/caps/harness/grok/doc.md:32`; the change has no `caps/harness/grok/`
delta

**Evidence:** The Grok doc says "Cancel kills the main agent child; the next turn may
spawn again and still resume that id when supplied." Grok runs on the shared client, so it
now gets `session/cancel`, a drain of up to the cancel grace, stdin close, and a
process-group sweep. The proposal names Grok's login-shell launch, which can leave the
real `grok` process orphaned, as a motivating case, and the group sweep fixes it. No
`harness/grok/spec.md` scenario covers host cancel of a turn. Its cancel mentions only
cover answering a structured question as cancelled, which is unchanged.

**Impact:** After archive, the Grok cap contradicts `harness/acp-client` and describes the
old orphaning behaviour this change set out to fix.

**Discussion:** Relying on `harness/acp-client` as the authority would leave a stale
statement in the docs. A spec delta isn't needed: Grok has no Grok-specific cancel
behaviour, and the group sweep covers an external `grok` CLI whether or not it honours
`session/cancel`.

**Resolution:** Add a doc-only Grok delta. Cancel asks the agent to stop first, then ends
the agent child's whole process group, including the login-shell wrapper and `grok`. The
next turn may spawn again and resume the session id.

**Next:** `/ds-spec` - add `caps/harness/grok/doc.delta.md` rewording the cancel sentence;
no spec delta.

### 3. Codex agent drops non-cancel host messages during a turn

**Where:** `crates/duckchat-codex-acp/src/agent.rs:246-250` (streaming loop) and
`crates/duckchat-codex-acp/src/agent.rs:429-442` (the wait for a question's answer)

**Evidence:** Before this change, the Codex agent read stdin directly. A host message that
arrived while a turn was streaming stayed in the buffer, and the main loop handled it
after the turn. Now a stdin reader task feeds a channel, and the streaming loop selects on
it. When `is_cancel` returns false, the line is consumed and discarded with `continue`. A
request such as `session/load` or a second `session/prompt` therefore never gets a reply.
The wait for a question's answer already dropped unrelated messages before this change.
Only the streaming loop is newly affected. The duckchat host does not hit this today:
`AcpTurn` handles one request at a time, and during a prompt it only sends replies to the
agent's own requests and `session/cancel`.

**Impact:** This is a hidden trap. If the host is ever allowed to send something during a
turn (a mode or model change, or another ACP client), Codex hangs without an error, while
the Claude agent's `step` loop dispatches every host message. The Codex agent also lost
the ordering guarantee its old stdin buffering gave it.

**Discussion:** Handling messages during the turn, as Claude does, would mean
restructuring the main loop's dispatch, which is too much for this change. Documenting
"the host never sends anything mid-turn" in a comment would leave the trap in place.
Holding the messages and replaying them after the turn restores the old ordering with
little code.

**Resolution:** During a turn, both loops push non-cancel host messages onto a queue held
by the agent. Before the main loop reads new stdin, it handles the queued messages in the
order they arrived. A cancel still acts immediately. The design and the Codex spec are
unchanged, because this restores the old behaviour.

**Next:** `/ds-step` - add the hold-and-replay queue to `duckchat-codex-acp` (streaming
loop and question wait, drained by `main.rs` before the next `recv`) and a unit test
showing that a non-cancel host request sent mid-turn is answered after the turn completes.

## Outcome

Not ready to archive. Start with the design fix (finding 1) so its wording flows into the
acp-client doc. Then add the Grok doc delta, then plan the Codex replay fix as a step.
