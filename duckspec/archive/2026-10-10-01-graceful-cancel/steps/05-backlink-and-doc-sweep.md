# Backlink and doc sweep

Code comments and test backlinks match the new contracts.

## Prerequisites

- [x] @step polite-host-cancel
- [x] @step claude-agent-cancel
- [x] @step codex-agent-cancel

## Context

- Step 02 already repointed the `turn.rs` backlink to *Turn cancel* and updated the
  `run_turn` cancel comment; task 1 only needs verifying.

## Tasks

- [x] 1. Repoint the `@spec` backlink at `crates/duckchat/src/acp/turn.rs:1735` from
         *Mid-turn user choice* to *Turn cancel* (if step 02 did not already)

- [x] 2. Update module docs that describe cancel as a kill (`acp/runtime.rs` header,
         `AcpTurn` cancel docs, `worker.rs` cancel comments)

- [x] 3. Run `ds audit graceful-cancel` and resolve any unlinked scenario
