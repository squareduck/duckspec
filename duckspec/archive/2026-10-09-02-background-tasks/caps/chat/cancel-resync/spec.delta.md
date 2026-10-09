# @ Chat cancel resync

## @ Requirement: Draft capture on cancellation

Only answer text from the user's turn that the agent runtime will never record becomes the
unsynced draft.

### + Scenario: Notice text is never captured

- **GIVEN** an agent turn whose notice text is streaming
- **AND** no user turn answer draft in flight
- **WHEN** the user cancels
- **THEN** the session has no unsynced draft

> test: code
