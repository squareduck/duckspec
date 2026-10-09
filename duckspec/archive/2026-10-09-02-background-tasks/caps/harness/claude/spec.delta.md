# @ Claude harness

The Claude harness drives Claude Code through an owned ACP agent child over the official
`claude` CLI: the official process starts on the first user prompt (not at open), sessions
bind Claude's native ids for resume, the main path keeps a duplex-hot Claude process when
possible after that bind, and the agent streams profile-compatible `session/update`
notifications (text, tools, thinking, and background tasks) for the shared ACP client.

The Claude harness drives Claude Code through an owned ACP agent child over the official
`claude` CLI: the official process starts on the first user prompt (not at open), sessions
bind Claude's native ids for resume, the main path keeps a duplex-hot Claude process after
that bind while the prompt's model and effort still match, the agent advertises the Claude
Code catalog on initialize, and the agent streams profile-compatible `session/update`
notifications for the shared ACP client — including Claude's background tasks and the
turns Claude starts on its own between prompts.

## @ Requirement: Duplex main heat

### + Scenario: A respawn reports its running tasks as cancelled before ending the process

- **GIVEN** a duplex-hot Claude process with tasks that started and have not finished
- **WHEN** a main prompt changes the model or effort
- **THEN** the agent emits a cancelled task update for each of those tasks
- **AND** only then kills the process and resumes the same native session id

> test: code

## @ Requirement: Profile-compatible event emission

Claude's stream is translated into the shared dialect profile as it arrives, so one client
mapper serves every harness. Subagent work is represented only by its task.

> test: code

### + Scenario: Claude task lines surface as task updates across the task's life

- **GIVEN** Claude reporting a task as started, then progressing, then finished

- **WHEN** the agent translates those lines for the ACP client

- **THEN** the start emits a running task update with the task's title and parent tool
  call

- **AND** the progress emits a running task update carrying the progress text

- **AND** a completed notification emits a completed task update carrying its summary

- **AND** a stopped or killed notification emits a cancelled task update

> test: code

### + Scenario: Subagent output is not emitted as main content

- **GIVEN** Claude text, thinking, and tool calls that carry a parent tool use id
- **WHEN** the agent translates those lines for the ACP client
- **THEN** no profile update is emitted for them

> test: code

## + Requirement: Between-prompt streaming

Claude's output is read while no prompt is pending, so background work and turns Claude
starts on its own reach the host without being merged into the user's turns.

> test: code

### Scenario: Output after a prompt's result is forwarded while idle

- **GIVEN** a prompt whose result has been answered
- **AND** no prompt pending
- **WHEN** Claude reports a task notification
- **THEN** the agent emits the matching task update
- **AND** it does not wait for another prompt to do so

> test: code

### Scenario: A turn Claude starts on its own is bracketed

- **GIVEN** a duplex-hot Claude process with no prompt pending
- **WHEN** Claude produces turn output and then a result
- **THEN** the agent emits agent turn started before that output
- **AND** emits the output as ordinary profile updates
- **AND** emits agent turn ended at that result

> test: code

### Scenario: A prompt arriving during an agent turn waits for that turn

- **GIVEN** a turn Claude started on its own that has not reached its result
- **WHEN** the parent sends a prompt
- **THEN** the prompt is written to Claude only after the agent turn's result
- **AND** the prompt's result is answered at the result of the prompt's own turn

> test: code

### Scenario: AskUserQuestion during an agent turn is dismissed

- **GIVEN** a turn Claude started on its own
- **WHEN** Claude issues an AskUserQuestion request
- **THEN** the agent completes it without accepting the questionnaire
- **AND** no parent choice is issued

> test: code

### Scenario: Claude exiting while idle reports process end

- **GIVEN** a duplex-hot Claude process with no prompt pending
- **WHEN** the `claude` process exits without a cancel
- **THEN** the agent emits a `process_ended` update
- **AND** drops duplex heat

> test: code
