# Chat transcript

Build a harness-neutral transcript of Thinking, Activity, Answer, Task, Notice, and
agent-turn marker segments from stored content and live stream buffers, with id-paired
tool groups and settled collapse defaults so the answer stays primary.

Agent turns render as one collapsed Notice each, except the promoted agent turn, which
renders as an ordinary turn behind a one-line agent-turn marker.

## Requirement: Segment construction

Stored and live session content is presented as an ordered list of segments, where
contiguous content of one kind coalesces and a kind switch opens a new segment.

### Scenario: Reasoning then answer yields Thinking then Answer

- **GIVEN** a session whose assistant content is a reasoning block followed by a text
  block

- **WHEN** the transcript segments are built

- **THEN** the segments are a Thinking segment then an Answer segment

- **AND** the reasoning body is not part of the Answer segment

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:3336

### Scenario: Contiguous tools yield one Activity with multiple rows

- **GIVEN** a session whose assistant content is several consecutive tool uses and their
  results

- **WHEN** the transcript segments are built

- **THEN** those tools form a single Activity segment

- **AND** the segment has one row per tool call

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:3369

### Scenario: Thought, tools, thought, answer yields four segments in order

- **GIVEN** a session whose assistant content is reasoning, then tools, then reasoning,
  then text

- **WHEN** the transcript segments are built

- **THEN** the segments are Thinking, Activity, Thinking, Answer in that order

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:3396

### Scenario: Live pending reasoning appears on an open Thinking segment

- **GIVEN** a streaming session with non-empty pending reasoning and no committed
  reasoning for that run yet

- **WHEN** the transcript segments are built

- **THEN** a live Thinking segment includes that pending reasoning text

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:3426

### Scenario: Live reasoning with an open answer draft yields Thinking then one Answer

- **GIVEN** a streaming session with non-empty pending reasoning and non-empty pending
  answer text

- **WHEN** the transcript segments are built

- **THEN** the live segments include a Thinking segment then an Answer segment

- **AND** there is exactly one Answer segment for that open draft

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:3449

### Scenario: A task anchor yields a Task segment showing the task's current state

- **GIVEN** a session with a task anchor whose task entry is running

- **WHEN** the transcript segments are built, the task entry changes, and they are built
  again

- **THEN** the anchor yields a Task segment at the anchor's position

- **AND** the rebuilt Task segment shows the entry's new state, progress, and summary

- **AND** the segment stays at the same position

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:3993

### Scenario: A non-promoted agent turn yields one Notice segment

- **GIVEN** a session holding an agent turn with text and tool content

- **AND** a later agent turn, followed by a user turn with an answer

- **WHEN** the transcript segments are built

- **THEN** the first agent turn's content forms a single Notice segment carrying its task
  link

- **AND** no Answer segment is built from that content

- **AND** the following user turn yields its own segments

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:4062

### Scenario: A promoted agent turn yields a marker then ordinary segments

- **GIVEN** a user turn ending in an Answer
- **AND** a following promoted agent turn with reasoning, tool, and text content
- **WHEN** the transcript segments are built
- **THEN** the agent turn yields an agent-turn marker carrying its task link
- **AND** the marker is followed by Thinking, Activity, and Answer segments in order
- **AND** the agent turn's Answer is a separate segment from the user turn's Answer

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:4140

### Scenario: An open promoted agent turn streams as a live Answer

- **GIVEN** no user turn streaming
- **AND** an open promoted agent turn with pending reasoning and pending text
- **WHEN** the transcript segments are built
- **THEN** the segments end in a Thinking segment then one live Answer segment
- **AND** the live Answer holds the pending text

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:4203

## Requirement: Activity pairing

Within an Activity segment, tool uses and results SHALL pair by call id (not adjacency
alone). A completed row SHALL carry the tool summary and result body. A result whose use
is missing SHALL still form a done row labeled from the result's tool name — never a
generic "done" placeholder alone.

> test: code

### Scenario: Matching use and result become one done row

- **GIVEN** a tool use and a tool result that share the same call id
- **WHEN** the transcript segments are built
- **THEN** the Activity segment has one done row for that id
- **AND** the row carries the tool summary and the result body

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:3485

### Scenario: Non-adjacent use and result still pair by id

- **GIVEN** two tool uses and two results ordered so each result is not immediately after
  its matching use

- **AND** each result shares a call id with exactly one of the uses

- **WHEN** the transcript segments are built

- **THEN** each use is paired with its matching result into one done row

- **AND** no row is labeled only as a generic done placeholder

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:3508

### Scenario: Orphan result is a named done row

- **GIVEN** a tool result with no preceding tool use for the same call id
- **WHEN** the transcript segments are built
- **THEN** the Activity segment includes a done row labeled from the result's tool name
- **AND** the row is not labeled only as a generic done placeholder

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:3540

## Requirement: Collapse defaults

Supporting segments start or end collapsed so the latest answer stays primary, unless the
user has toggled them.

### Scenario: Thinking collapses when answer follows

- **GIVEN** a live Thinking segment that the user has not toggled
- **WHEN** a following Answer segment appears for the same turn
- **THEN** the Thinking segment is collapsed

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:3918

### Scenario: User-expanded Thinking is not auto-collapsed

- **GIVEN** a Thinking segment the user has expanded
- **WHEN** a following Answer segment appears for the same turn
- **THEN** the Thinking segment remains expanded

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:4314

### Scenario: Settled Activity starts collapsed

- **GIVEN** a finished turn whose transcript includes an Activity segment
- **WHEN** the transcript is presented for that settled turn
- **THEN** the Activity segment is collapsed

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:4355

### Scenario: A Notice segment starts collapsed

- **GIVEN** a Notice segment, live or from a reloaded session
- **WHEN** the transcript is presented and the user has not toggled it
- **THEN** the Notice segment is collapsed

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:4238

## Requirement: Segment presentation

Collapsed Thinking SHALL label by line count (no duration). Collapsed Activity SHALL
summarize as a count plus sample tool names. Expanded Activity SHALL show one quiet row
per tool (status + summary) with truncated output under the row when present — group
expand only, with no nested per-tool expand state.

> test: code

### Scenario: Thinking collapsed label includes line count

- **GIVEN** a Thinking segment whose body has a known number of lines
- **WHEN** the collapsed label for that segment is produced
- **THEN** the label includes that line count
- **AND** the label does not include a duration

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:3562

### Scenario: Activity collapsed label includes count and sample names

- **GIVEN** an Activity segment with multiple completed tools
- **WHEN** the collapsed label for that segment is produced
- **THEN** the label includes the tool count
- **AND** the label includes sample tool names from the rows

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:3591

### Scenario: Expanded activity exposes status, summary, and truncated output

- **GIVEN** an expanded Activity segment with a completed tool that produced multi-line
  output

- **WHEN** the segment's rows are presented

- **THEN** each tool has one row showing its status and summary

- **AND** truncated output is available under the row for that tool

- **AND** no separate per-tool expand state is required to show that truncated output

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:3623

## Requirement: Meta-card line background

When an Answer segment's text is prepared for display, every line whose index falls in a
meta-card inclusive line range for that answer text SHALL receive a meta-card line
background. Lines outside those ranges SHALL NOT receive a meta-card line background.
Meta-card ranges are those produced by chat meta-card recognition for `write` and `next`
cards in the answer source. The background SHALL be visually distinct from ordinary Answer
text and from search-match and diff line backgrounds.

> test: code

### Scenario: Meta-card lines on an Answer get meta-card background

- **GIVEN** an Answer whose source text contains a recognized `next` meta card covering a
  known inclusive line range

- **WHEN** that Answer's display lines are prepared

- **THEN** every line index in that range has a meta-card line background

> test: code
> - crates/duckboard/src/meta_card.rs:363

### Scenario: Non-meta lines on the same Answer do not get meta-card background

- **GIVEN** an Answer whose source text has ordinary prose lines before a recognized meta
  card

- **WHEN** that Answer's display lines are prepared

- **THEN** the ordinary prose lines do not have a meta-card line background

> test: code
> - crates/duckboard/src/meta_card.rs:387

## Requirement: Thinking body fade

Expanded Thinking body text SHALL use a text color that is more faded than Answer body
text in the same theme, while remaining legible. Thinking headers MAY use a more muted
color than the Thinking body.

### Scenario: Thinking body is more faded than Answer body

- **GIVEN** a transcript with an expanded Thinking segment and an Answer segment
- **WHEN** both bodies are presented in the chat UI
- **THEN** the Thinking body appears more faded than the Answer body
- **AND** the Thinking body remains legible

> manual: visual contrast in light and dark

## Requirement: Host-choice tools omitted from Activity

Tool uses and tool results that represent mid-turn host structured questions (including
Claude's AskUserQuestion and humanized forms such as "Ask user question") SHALL NOT appear
as rows in Activity segments. Other tools in the same content stream SHALL still form
Activity rows under ordinary segment construction.

> test: code

### Scenario: AskUserQuestion tool content is omitted from Activity

- **GIVEN** a session whose assistant content includes AskUserQuestion tool use and result
  blocks and at least one ordinary tool use and result

- **WHEN** the transcript segments are built

- **THEN** the Activity segment does not include a row for the AskUserQuestion tools

- **AND** the Activity segment includes a row for the ordinary tool

> test: code
> - crates/duckboard/src/widget/agent_chat.rs:3260
