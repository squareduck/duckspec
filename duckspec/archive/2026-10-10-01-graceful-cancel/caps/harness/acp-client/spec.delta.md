# @ ACP client

The shared ACP client runtime drives every harness turn: it spawns a launch-parameterized
agent child, opens or resumes a session, maps profile `session/update` notifications into
neutral agent events, keeps the main agent process warm across turns until cancel, and
ends every child it spawned without leaving its processes behind.

The shared ACP client runtime drives every harness turn: it spawns a launch-parameterized
agent child, opens or resumes a session, maps profile `session/update` notifications into
neutral agent events, and keeps the main agent process warm across turns until cancel. A
hot main path is read continuously, so session-scoped updates also arrive between turns.
Cancel asks the agent to stop before forcing it, and ending a child ends its whole process
group. Initialize may carry optional per-model effort and catalog status, and a turn's
effort level is copied onto `session/prompt` as `effort`.

## @ Requirement: Launch-parameterized agent process

The client runs whatever the harness launch names, and reuses a warm child instead of
spawning per turn; after a cancel ends the child, a later turn may spawn again and resume.

### ~ Scenario: After cancel, a later turn may spawn again and resume a prior session id

- **GIVEN** a main path whose in-flight turn was cancelled
- **AND** a prior conversation session id
- **WHEN** a later turn is run with that session id
- **THEN** the client may spawn a new agent process
- **AND** it opens the session by resuming that id

> test: code

## @ Requirement: Mid-turn user choice

### - Scenario: Turn cancel completes a pending choice as cancelled

## + Requirement: Turn cancel

Cancelling a turn asks the agent to stop before forcing it, bounded by the cancel grace,
and ends the main child either way.

> test: code

### Scenario: A cancelled turn asks the agent to cancel and ends after its reply

- **GIVEN** an in-flight main-path turn

- **WHEN** the turn is cancelled

- **THEN** the client sends `session/cancel` to the agent as a notification

- **AND** updates the agent sends before replying are still delivered

- **AND** the turn ends as cancelled once the agent answers the prompt, without waiting
  out the cancel grace

- **AND** the main agent child is then ended

> test: code

### Scenario: An agent that ignores cancel is ended after the cancel grace

- **GIVEN** an in-flight main-path turn whose agent never answers the prompt
- **WHEN** the turn is cancelled
- **THEN** the turn ends as cancelled once the cancel grace expires
- **AND** neither the agent nor any process it started is still running

> test: code

### Scenario: Turn cancel completes a pending choice as cancelled

- **GIVEN** a pending user-choice event on the main path
- **WHEN** the in-flight turn is cancelled
- **THEN** the agent request is completed as cancelled

> test: code

## + Requirement: Child teardown

A spawned agent child and everything it starts share one process group, and ending the
child for any reason ends that group.

> test: code

### Scenario: Ending a child leaves none of its descendants running

- **GIVEN** a hot main path whose agent has started a long-lived descendant process
- **WHEN** the main path is shut down while idle
- **THEN** neither the agent nor that descendant is still running

> test: code

### Scenario: A child that exits on its own does not leave descendants behind

- **GIVEN** a hot main path whose agent has started a long-lived descendant process
- **WHEN** the agent exits without a cancel
- **THEN** the client emits a process-end event
- **AND** that descendant is no longer running

> test: code

### Scenario: Dropping the client without teardown still ends the group

- **GIVEN** a hot main path whose agent has started a long-lived descendant process
- **WHEN** the client is dropped without being shut down
- **THEN** neither the agent nor that descendant is still running

> test: code
