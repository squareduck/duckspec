# @ Chat transcript

Build a harness-neutral transcript of Thinking, Activity, Answer, Task, Notice, and
agent-turn marker segments from stored content and live stream buffers, with id-paired
tool groups and settled collapse defaults so the answer stays primary.

Agent turns render as one collapsed Notice each, except the promoted agent turn, which
renders as an ordinary turn behind a one-line agent-turn marker.

## @ Requirement: Segment construction

### - Scenario: Notice content yields one Notice segment, never an Answer

### + Scenario: A non-promoted agent turn yields one Notice segment

- **GIVEN** a session holding an agent turn with text and tool content

- **AND** a later agent turn, followed by a user turn with an answer

- **WHEN** the transcript segments are built

- **THEN** the first agent turn's content forms a single Notice segment carrying its task
  link

- **AND** no Answer segment is built from that content

- **AND** the following user turn yields its own segments

> test: code

### + Scenario: A promoted agent turn yields a marker then ordinary segments

- **GIVEN** a user turn ending in an Answer
- **AND** a following promoted agent turn with reasoning, tool, and text content
- **WHEN** the transcript segments are built
- **THEN** the agent turn yields an agent-turn marker carrying its task link
- **AND** the marker is followed by Thinking, Activity, and Answer segments in order
- **AND** the agent turn's Answer is a separate segment from the user turn's Answer

> test: code

### + Scenario: An open promoted agent turn streams as a live Answer

- **GIVEN** no user turn streaming
- **AND** an open promoted agent turn with pending reasoning and pending text
- **WHEN** the transcript segments are built
- **THEN** the segments end in a Thinking segment then one live Answer segment
- **AND** the live Answer holds the pending text

> test: code
