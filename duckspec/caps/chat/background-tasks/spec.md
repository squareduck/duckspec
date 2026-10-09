# Chat background tasks

Duckboard's session-level model of work a harness runs outside a turn: one entry per task
anchored in the transcript, a running indicator, notices for turns the harness starts on
its own, one global cancel, and final states that never leave work running after it can no
longer finish.

## Requirement: Task tracking

Each task the harness reports is a single session entry, updated in place and anchored
where it first appeared.

> test: code

### Scenario: Task updates upsert one entry and anchor it once

- **GIVEN** a session receiving task updates for one task id
- **WHEN** the first update arrives and later updates follow
- **THEN** the first update places one anchor at the current transcript position
- **AND** later updates change that entry's state, progress, and summary
- **AND** no further anchor is added for that id

> test: code
> - crates/duckboard/src/area/interaction.rs:1217

## Requirement: Running indicator

While any task is running, the session shows that background work exists and leads back to
it.

> test: code

### Scenario: The indicator follows running tasks and leads to their anchor

- **GIVEN** a session with no running task
- **WHEN** a task starts running, the indicator is activated, and the task then finishes
- **THEN** the indicator appears while the task runs
- **AND** activating it scrolls the transcript to that task's anchor
- **AND** the indicator is gone once no task is running

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:4108

## Requirement: Agent notices

A turn the harness starts on its own is kept as one notice, apart from the user's turns.

> test: code

### Scenario: An agent turn is stored as one notice linked to its task

- **GIVEN** a session whose most recently finished task is known
- **WHEN** an agent turn starts, streams content, and ends
- **THEN** that content is stored as a single notice
- **AND** the notice links to that most recently finished task

> test: code
> - crates/duckboard/src/area/interaction.rs:1274

### Scenario: A send during an agent turn keeps the notice and the new turn apart

- **GIVEN** an agent turn in progress

- **WHEN** the user sends a message and agent turn content keeps arriving before the agent
  turn ends

- **THEN** content inside the agent turn's brackets stays in the notice

- **AND** the user's turn content follows separately from the notice

> test: code
> - crates/duckboard/src/area/interaction.rs:1324

## Requirement: Global cancel

One cancel stops everything the harness is doing, including background work with no turn
in progress.

> test: code

### Scenario: Cancel stops background work when no turn is in progress

- **GIVEN** a session with running tasks and an open notice
- **AND** no turn streaming
- **WHEN** the user cancels
- **THEN** the cancel reaches the chat agent handle
- **AND** the running tasks end as cancelled
- **AND** the open notice ends as cancelled

> test: code
> - crates/duckboard/src/area/interaction.rs:1473

## Requirement: Interrupted work

Work the harness can no longer finish or report on is marked interrupted, never left
running.

> test: code

### Scenario: Process end marks running tasks interrupted

- **GIVEN** a session with running tasks
- **WHEN** a process-end event arrives
- **THEN** those tasks end as interrupted

> test: code
> - crates/duckboard/src/chat_store.rs:1513

### Scenario: Reload marks running tasks interrupted and closes an open notice

- **GIVEN** a stored session with a running task and an unclosed notice
- **WHEN** the session is loaded
- **THEN** the task is interrupted
- **AND** the notice is closed

> test: code
> - crates/duckboard/src/chat_store.rs:1532

## Requirement: Durable tasks

Tasks and notices are part of the stored session.

> test: code

### Scenario: Tasks and notices survive persist and reload

- **GIVEN** a session with finished tasks, their anchors, and a notice linked to a task
- **WHEN** the session is persisted and reloaded
- **THEN** each task keeps its state, progress, and summary
- **AND** the anchors and the notice with its task link are preserved

> test: code
> - crates/duckboard/src/chat_store.rs:1561

### Scenario: A session saved before tasks existed still loads

- **GIVEN** a stored session with no task or notice content
- **WHEN** the session is loaded
- **THEN** it loads with no tasks

> test: code
> - crates/duckboard/src/chat_store.rs:1624
