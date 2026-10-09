# @ ACP client

The shared ACP client runtime drives every harness turn: it spawns a launch-parameterized
agent child, opens or resumes a session, maps profile `session/update` notifications into
neutral agent events, and keeps the main agent process warm across turns until cancel.

The shared ACP client runtime drives every harness turn: it spawns a launch-parameterized
agent child, opens or resumes a session, maps profile `session/update` notifications into
neutral agent events, and keeps the main agent process warm across turns until cancel. A
hot main path is read continuously, so session-scoped updates also arrive between turns.
Initialize may carry optional per-model effort and catalog status, and a turn's effort
level is copied onto `session/prompt` as `effort`.

## @ Requirement: Profile event translation

Each profile update shape maps to exactly one neutral event, and the mapping depends only
on the update itself and the active model's context window.

> test: code

### + Scenario: A task update surfaces as a task event

- **GIVEN** a `task` session update carrying a task id, parent tool call id, title, state,
  progress, and summary

- **WHEN** the client translates the update

- **THEN** a task event is emitted carrying that id, parent tool call id, title, state,
  progress, and summary

> test: code

### + Scenario: Session lifecycle updates surface as lifecycle events

- **GIVEN** an `agent_turn` update with state started
- **AND** an `agent_turn` update with state ended
- **AND** a `process_ended` update
- **WHEN** the client translates each update
- **THEN** the started update is emitted as an agent-turn start event
- **AND** the ended update is emitted as an agent-turn end event
- **AND** the `process_ended` update is emitted as a process-end event

> test: code

## + Requirement: Out-of-turn updates

A hot main path is read continuously, so what the agent sends between turns is neither
lost nor held back until the next turn.

> test: code

### Scenario: An update sent after a turn completes is delivered while no turn runs

- **GIVEN** a main path left hot by a completed turn
- **AND** no turn in progress
- **WHEN** the agent sends a session update
- **THEN** the client delivers that update's neutral event
- **AND** delivery does not wait for a later turn to start

> test: code

### Scenario: An agent request that arrives while idle is completed without host UI

- **GIVEN** a hot main path with no turn in progress
- **WHEN** the agent issues an agent-to-client request
- **THEN** the client completes the request without waiting for a host answer
- **AND** no user-choice event is emitted

> test: code

### Scenario: An agent child that exits outside a cancel surfaces process end

- **GIVEN** a hot main path
- **WHEN** the agent child exits without a cancel having been requested
- **THEN** the client emits a process-end event
- **AND** it does so whether or not a turn was in progress

> test: code

### Scenario: A message arriving in pieces is delivered whole

- **GIVEN** an agent that writes one JSON-RPC line in several slow pieces
- **WHEN** the client reads the agent's output
- **THEN** it receives that line as one complete message
- **AND** no part of the line is dropped

> test: code
