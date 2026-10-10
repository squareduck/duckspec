# Process-group teardown in the shared client

Every ACP agent child leads its own process group, and the shared client ends a child only
through `AcpTurn::end`, which finishes with a group sweep.

## Context

Teardown scenarios need a real process tree: use an `AgentLaunch` running a small `sh`
script that starts a long-lived `sleep` grandchild (recording its pid to a temp file) and
then speaks the scripted ACP peer protocol. Assert the grandchild is gone with
`kill(pid, 0)`.

## Tasks

- [x] 1. Add `libc` as a `cfg(unix)` dependency of `duckchat`

- [x] 2. In `AcpTurn::spawn_with`, spawn with `.process_group(0)`, record `pgid`, and drop
         `kill_on_drop`

- [x] 3. Add `AcpTurn::end(grace)`: close stdin, wait for the leader up to `grace`, then
         `killpg(pgid, SIGKILL)` and reap; idempotent; non-Unix falls back to a
         leader-only kill

- [x] 4. Add `impl Drop for AcpTurn` performing a synchronous `killpg` when `end` has not
         run

- [x] 5. Route `AcpMainRuntime` / `AcpOneshotRuntime` teardown (`drop_child`, `shutdown`,
         failure paths, oneshot reset) through `end`; sweep the group immediately on
         `ProcessEnded` and in `clear_if_dead`; remove the old SIGKILL `cancel`

- [x] 6. @spec harness/acp-client Child teardown: Ending a child leaves none of its descendants running

- [x] 7. @spec harness/acp-client Child teardown: A child that exits on its own does not leave descendants behind

- [x] 8. @spec harness/acp-client Child teardown: Dropping the client without teardown still ends the group

- [x] 9. @spec harness/acp-client Launch-parameterized agent process: After cancel, a later turn may spawn again and resume a prior session id
