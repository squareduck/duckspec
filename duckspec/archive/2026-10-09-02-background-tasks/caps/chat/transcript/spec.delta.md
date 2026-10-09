# @ Chat transcript

Build a harness-neutral transcript of Thinking, Activity, Answer, Task, and Notice
segments from stored content and live stream buffers — with id-paired tool groups and
settled collapse defaults so the answer stays primary.

## @ Requirement: Segment construction

Stored and live session content is presented as an ordered list of segments, where
contiguous content of one kind coalesces and a kind switch opens a new segment.

### + Scenario: A task anchor yields a Task segment showing the task's current state

- **GIVEN** a session with a task anchor whose task entry is running

- **WHEN** the transcript segments are built, the task entry changes, and they are built
  again

- **THEN** the anchor yields a Task segment at the anchor's position

- **AND** the rebuilt Task segment shows the entry's new state, progress, and summary

- **AND** the segment stays at the same position

> test: code

### + Scenario: Notice content yields one Notice segment, never an Answer

- **GIVEN** a session holding a notice with text and tool content, followed by a user turn
  with an answer

- **WHEN** the transcript segments are built

- **THEN** the notice content forms a single Notice segment carrying the notice's task
  link

- **AND** no Answer segment is built from the notice content

- **AND** the following user turn yields its own segments

> test: code

## @ Requirement: Collapse defaults

Supporting segments start or end collapsed so the latest answer stays primary, unless the
user has toggled them.

### + Scenario: A Notice segment starts collapsed

- **GIVEN** a Notice segment, live or from a reloaded session
- **WHEN** the transcript is presented and the user has not toggled it
- **THEN** the Notice segment is collapsed

> test: code
