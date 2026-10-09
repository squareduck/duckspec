# @ Warm agent runtime

Per-chat agent handle owns a main path and a single oneshot path. Main and oneshot
activate lazily on first send; titles and reply suggestions go through the handle,
serialize on the oneshot path, and isolate each oneshot call (N=1). Between turns the
handle forwards what the main path produces. Cancel ends main process heat with or without
a turn in progress; the next send may re-warm.

## @ Requirement: Cancel and re-warm

Cancel always ends main heat, with or without a turn in progress. It leaves the oneshot
path alone, and the handle can still run later turns.

### + Scenario: Cancel with no turn in progress ends main heat

- **GIVEN** a chat agent handle whose main path is hot and has no turn in progress
- **WHEN** the handle is cancelled
- **THEN** main process heat ends
- **AND** a later turn on that handle can complete

> test: code

## + Requirement: Between-turn delivery

The handle keeps forwarding main-path events after a turn completes, so session-scoped
work reaches the chat without waiting for the next send. A harness that produces no such
events forwards nothing.

> test: code

### Scenario: A main-path event produced while no turn runs reaches the chat

- **GIVEN** a chat agent handle whose last turn has completed
- **AND** no turn in progress
- **WHEN** the main path produces an event
- **THEN** the event is delivered on the chat's event channel
- **AND** no turn is started to deliver it

> test: code
