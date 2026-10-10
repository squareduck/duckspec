# @ Warm agent runtime

## @ Requirement: Cancel and re-warm

Cancel always ends main heat, with or without a turn in progress, and a cancelled turn
completes only once that heat is gone. It leaves the oneshot path alone, and the handle
can still run later turns.

### + Scenario: A send queued behind a cancel runs on a fresh process

- **GIVEN** a chat agent handle with a main turn in flight on a hot path

- **AND** another send queued on that handle

- **WHEN** the handle is cancelled

- **THEN** the cancelled turn's completion is reported only after the old main process has
  ended

- **AND** the queued send runs on a newly started main process

> test: code
