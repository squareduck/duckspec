# @ Chat background tasks

Duckboard's session-level model of work a harness runs outside a turn: one entry per task
anchored in the transcript, a running indicator, agent turns kept as notices with the last
one of a run promoted to the answer, one global cancel, and final states that never leave
work running after it can no longer finish.

## = Requirement: Agent notices

Requirement: Agent turns

## + Requirement: Agent turn answer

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

### Scenario: An agent turn the user sent into is not promoted

- **GIVEN** an agent turn in progress

- **WHEN** the user sends a message, agent turn content keeps arriving, and the agent turn
  ends

- **THEN** the agent turn is not promoted while it is open

- **AND** it is not promoted after it ends

> test: code

## + Requirement: Agent turn follow-ups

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

### Scenario: An interrupted agent turn's end leaves the follow-ups to the user's turn

- **GIVEN** an agent turn the user sent into
- **WHEN** the agent turn ends
- **THEN** the next-action list is not rebuilt
- **AND** no reply-suggestion oneshot starts

> test: code
