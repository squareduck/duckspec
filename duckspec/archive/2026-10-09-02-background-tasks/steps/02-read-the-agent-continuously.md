# Read the agent continuously

Give `AcpTurn` a reader pump so whole messages arrive whether or not a request is waiting,
and expose idle events from the main runtime.

## Prerequisites

- [x] @step neutral-background-events

## Tasks

- [x] 1. Add a reader pump task to `AcpTurn` that pushes whole JSON-RPC messages onto a
         channel; `request()` reads from that channel, and the `read_line`-under-`timeout`
         path in `read_message_cancellable` is removed

- [x] 2. Add `next_idle_event()` to `MainRuntime`, defaulting to never resolving

- [x] 3. Implement it on `AcpMainRuntime`: translate idle `session/update`s with
         `map_update`, and complete idle agent→client requests automatically

- [x] 4. Emit `ProcessEnded` when the pump hits EOF outside a cancel, both while idle and
         after a turn error

- [x] 5. @spec harness/acp-client Out-of-turn updates: An update sent after a turn completes is delivered while no turn runs

- [x] 6. @spec harness/acp-client Out-of-turn updates: An agent request that arrives while idle is completed without host UI

- [x] 7. @spec harness/acp-client Out-of-turn updates: An agent child that exits outside a cancel surfaces process end

- [x] 8. @spec harness/acp-client Out-of-turn updates: A message arriving in pieces is delivered whole
