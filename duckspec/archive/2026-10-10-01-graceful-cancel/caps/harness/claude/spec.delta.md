# @ Claude harness

## + Requirement: Cancel

A cancel stops Claude the way a user would — interrupt first, signals after — and always
finishes within the agent stop budget, so the host's cancel grace is never what ends the
work.

> test: code

### Scenario: A cancel notification during a prompt interrupts Claude and answers cancelled

- **GIVEN** an in-flight Claude prompt with a running background task
- **WHEN** the parent sends a `session/cancel` notification
- **THEN** the agent sends Claude an interrupt
- **AND** it emits a cancelled task update for that task before replying
- **AND** the prompt is answered with stopReason `cancelled`
- **AND** no `claude` process is left running

> test: code

### Scenario: Claude that ignores the interrupt is stopped by signals

- **GIVEN** an in-flight Claude prompt whose `claude` process never answers an interrupt
- **WHEN** the parent sends a `session/cancel` notification
- **THEN** the prompt is answered with stopReason `cancelled` within the agent stop budget
- **AND** the `claude` process is no longer running

> test: code

### Scenario: The parent closing stdin stops Claude

- **GIVEN** an in-flight Claude prompt
- **WHEN** the parent closes the agent's stdin
- **THEN** the `claude` process is no longer running
- **AND** the agent exits

> test: code
