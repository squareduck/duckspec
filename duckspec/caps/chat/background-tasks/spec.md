# Chat background tasks

Duckboard's session-level model of work a harness runs outside a turn: one entry per task
anchored in the transcript, a running indicator, notices for turns the harness starts on
its own, one global cancel, and final states that never leave work running after it can no
longer finish.

Duckboard's session-level model of work a harness runs outside a turn: one entry per task
anchored in the transcript, a running indicator, agent turns kept as notices with the last
one of a run promoted to the answer, one global cancel, and final states that never leave
work running after it can no longer finish.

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
> - crates/duckboard/src/area/interaction.rs:1219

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
> - crates/duckboard/src/widget/agent_chat.rs:4275

## Requirement: Agent turns

A turn the harness starts on its own is kept as one notice, apart from the user's turns.

> test: code

### Scenario: An agent turn is stored as one notice linked to its task

- **GIVEN** a session whose most recently finished task is known
- **WHEN** an agent turn starts, streams content, and ends
- **THEN** that content is stored as a single notice
- **AND** the notice links to that most recently finished task

> test: code
> - crates/duckboard/src/area/interaction.rs:1276

### Scenario: A send during an agent turn keeps the notice and the new turn apart

- **GIVEN** an agent turn in progress

- **WHEN** the user sends a message and agent turn content keeps arriving before the agent
  turn ends

- **THEN** content inside the agent turn's brackets stays in the notice

- **AND** the user's turn content follows separately from the notice

> test: code
> - crates/duckboard/src/area/interaction.rs:1326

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
> - crates/duckboard/src/area/interaction.rs:1688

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

## Requirement: Agent turn answer

Of the agent turns between two user messages, the last one is what the agent said to the
user, so it is promoted to an answer. The rule depends only on the order of stored turns
and messages.

> test: code

### Scenario: The last agent turn of a run is promoted until another follows

- **GIVEN** a completed user turn
- **WHEN** two agent turns start and end in sequence, followed by a user message
- **THEN** the first agent turn is promoted until the second one starts, and not after
- **AND** the second agent turn is promoted from its start
- **AND** the second agent turn stays promoted after the user message

> test: code
> - crates/duckboard/src/area/interaction.rs:1376

### Scenario: An agent turn the user sent into is not promoted

- **GIVEN** an agent turn in progress

- **WHEN** the user sends a message, agent turn content keeps arriving, and the agent turn
  ends

- **THEN** the agent turn is not promoted while it is open

- **AND** it is not promoted after it ends

> test: code
> - crates/duckboard/src/area/interaction.rs:1413

## Requirement: Agent turn follow-ups

Agent-turn boundaries keep the composer's defaults tied to the current answer, the same
way a user turn's completion does.

> test: code

### Scenario: A promoted agent turn's end refreshes next actions and reply suggestions

- **GIVEN** a session whose latest answer ends with a `next` meta card whose actions fill
  the next-action list

- **WHEN** an agent turn starts and then ends promoted with its own `next` meta card

- **THEN** the next-action list and the reply suggestions are cleared while the agent turn
  is open

- **AND** after it ends, the next-action list is that card's actions with the first one
  active

- **AND** a reply-suggestion oneshot follows the same gating as after a completed user
  turn

> test: code
> - crates/duckboard/src/area/interaction.rs:1491

### Scenario: An interrupted agent turn's end leaves the follow-ups to the user's turn

- **GIVEN** an agent turn the user sent into
- **WHEN** the agent turn ends
- **THEN** the next-action list is not rebuilt
- **AND** no reply-suggestion oneshot starts

> test: code
> - crates/duckboard/src/area/interaction.rs:1537
