# @ OpenAI Codex harness

## @ Requirement: App-server process heat

Main turns reuse a hot app-server, and a cancel ends that heat; a later turn may start it
again and resume the thread id.

## + Requirement: Cancel

The agent hears a cancel while a turn is still streaming and stops Codex interrupt-first,
signals after, always within the agent stop budget.

> test: code

### Scenario: A cancel notification during a turn interrupts Codex and answers cancelled

- **GIVEN** a streaming Codex turn

- **WHEN** the parent sends a `session/cancel` notification

- **THEN** the agent sends `turn/interrupt` for that turn without waiting for the turn to
  finish on its own

- **AND** the prompt is answered with stopReason `cancelled`

- **AND** no app-server process is left running

> test: code

### Scenario: A cancel during a structured question ends the questionnaire and the turn

- **GIVEN** a Codex turn with a user-input request waiting on the parent
- **WHEN** the parent sends a `session/cancel` notification
- **THEN** the questionnaire completes as cancelled
- **AND** the prompt is answered with stopReason `cancelled`

> test: code

### Scenario: An app-server that ignores the interrupt is stopped by signals

- **GIVEN** a streaming Codex turn whose app-server never completes an interrupted turn
- **WHEN** the parent sends a `session/cancel` notification
- **THEN** the prompt is answered with stopReason `cancelled` within the agent stop budget
- **AND** the app-server process is no longer running

> test: code

### Scenario: The parent closing stdin mid-turn stops Codex

- **GIVEN** a streaming Codex turn
- **WHEN** the parent closes the agent's stdin
- **THEN** the app-server process is no longer running
- **AND** the agent exits

> test: code
