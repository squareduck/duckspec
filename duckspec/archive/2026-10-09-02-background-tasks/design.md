# Background tasks - Design

The Claude agent maps Claude Code's task lines to a new `task` profile update, drops
subagent-tagged output, and keeps reading Claude's stdout between prompts. Pump tasks feed
one agent loop that tracks idle, prompt-turn and agent-turn states. On the host, `AcpTurn`
gets its own reader pump. The worker polls a new `next_idle_event()` between turns and
forwards new neutral `AgentEvent`s for tasks, agent turns and process end. Duckboard keeps
a per-session task table, inserts a task anchor and light notices into the transcript, and
assigns the final states no harness can report.

## Flow

```
claude stdout ─► pump ─┐                                   ┌─ cmd_rx ─────────────┐
                       ├─► agent loop ─► ACP stdout ─► pump ─► worker main loop ──────► events ─► duckboard
parent stdin ──► pump ─┘   (Idle/Prompt/AgentTurn)         └─ next_idle_event() ──┘
```

Each layer reads its child continuously, so updates move whether or not a prompt is
pending.

## Task wire mapping

`duckchat-claude-acp` parses Claude Code's `system` task lines (fields as found in Claude
Code 2.1.295):

```
| Claude line | Fields used |
| --- | --- |
| `task_started` | `task_id`, `tool_use_id`, `description`, `subagent_type` |
| `task_progress` | `task_id`, `summary`, `last_tool_name` |
| `task_updated` | `task_id`, `patch` (description changes) |
| `task_notification` | `task_id`, `status`, `summary` |
```

They map to a duckspec profile update:

```json
{ "sessionId": "…", "update": {
    "sessionUpdate": "task",
    "taskId": "…", "parentToolCallId": "…", "title": "…",
    "state": "running | completed | failed | cancelled",
    "progress": "…", "summary": "…" } }
```

Status folds as follows: `completed` → `completed`, `failed` → `failed`, and `stopped`,
`killed` and `cancelled` → `cancelled`. The wire has no `interrupted` state.

Output tagged with a non-null `parent_tool_use_id` is dropped: text, thinking and tool
calls. The task's progress line represents the subagent instead. Nested forwarding
(`_meta.parentToolCallId`) was rejected for now; light progress fits the calm transcript
better.

A dedicated update was chosen over stretching `tool_call_update`. A backgrounded tool
call's result arrives right away, so the task outlives its tool call and needs its own
lifecycle.

## Agent-side reader

`main.rs` and `Agent` change from sequential reads to a single loop. Dedicated tasks read
the parent's stdin and Claude's stdout and push whole lines onto channels, and the loop
`select!`s over those channels. This replaces the `read_line` calls that are not
cancel-safe, and it lets AskUserQuestion answers arrive through the same parent channel.

```
          prompt written                     result
 Idle ───────────────────► PromptTurn ───────────────► Idle
   │                                                    ▲
   │ claude output while idle                result     │
   └──────────────────────► AgentTurn ──────────────────┘
```

```
| Rule | Behavior |
| --- | --- |
| Task updates | Forwarded in every state |
| PromptTurn | Unchanged. The pending `session/prompt` is answered at the `result` that ends this turn |
| AgentTurn | Bracketed by `sessionUpdate: "agent_turn"`, `state: "started"` / `"ended"`; ordinary chunks and tool calls in between |
| Prompt during AgentTurn | Held until the agent turn's `result`, then written to Claude. Writing it right away could merge both into one `result` |
| AskUserQuestion during AgentTurn | Auto-dismissed |
| Claude stdout EOF outside a kill | Sends `sessionUpdate: "process_ended"` and drops heat |
```

The agent keeps a set of running task ids, populated by `task_started` and cleared by
`task_notification`. Before it kills a duplex for a model or effort respawn, it sends a
`task` update with state `cancelled` for each id still in the set.

## Host-side listening

`AcpTurn` gets a reader pump that delivers whole JSON-RPC messages on a channel.
`request()` reads from that channel. This also fixes the existing data-loss hazard of
running `read_line` under a 25 ms `timeout` in `read_message_cancellable`.

```rust
// MainRuntime
async fn next_idle_event(&mut self) -> Option<AgentEvent>; // default: never resolves
```

The worker's main loop `select!`s over `cmd_rx`, `main.next_idle_event()` and
cancellation. Agent→client requests that arrive while idle are completed automatically, as
on the oneshot path. Idle events belong to the worker's current session id. Grok and Codex
keep the default and send nothing new.

### Neutral events

```rust
pub enum AgentEvent {
    // …existing…
    TaskUpdate(TaskUpdate),
    AgentTurnStarted,
    AgentTurnEnded,
    ProcessEnded,
}

pub struct TaskUpdate {
    pub id: String,
    pub parent_tool_id: Option<String>,
    pub title: String,
    pub state: TaskState,
    pub progress: Option<String>,
    pub summary: Option<String>,
}

pub enum TaskState { Running, Completed, Failed, Cancelled }
```

`map_update` stays a pure function and maps `task`, `agent_turn` and `process_ended`
updates. Between the agent-turn brackets, content arrives as the existing `ContentDelta`,
`ToolUse` and `ToolResult` events. `TurnComplete` still means only the end of a prompt
turn. `TaskUpdate` and `UsageUpdate` may arrive in any state. The host sends
`ProcessEnded` when the agent child's pump hits EOF outside a cancel.

## Process lifetime

```
| Trigger | Effect |
| --- | --- |
| Heat | No idle reaper exists, and none is added. Running tasks keep the process warm by default |
| Cancel during a turn | Unchanged: the agent child is killed |
| Cancel with no turn running | The worker's main loop handles cancel and shuts down the main runtime |
| Interrupt to flush the queue | Same global cancel |
| Model or effort respawn | The agent sends `cancelled` for running tasks, then kills and resumes |
| Unexpected exit (agent child or Claude) | `ProcessEnded` |
```

Future direction, outside this change: Claude's `set_model` control request could switch
models in place and spare tasks during a model change. Effort has no matching control, so
effort changes still require a respawn.

## Duckboard state

```rust
// ChatSession
#[serde(default)] pub tasks: Vec<BackgroundTask>,   // upsert by id

pub struct BackgroundTask {
    pub id: String,
    pub parent_tool_id: Option<String>,
    pub title: String,
    pub state: BackgroundTaskState, // Running | Completed | Failed | Cancelled | Interrupted
    pub progress: Option<String>,
    pub summary: Option<String>,
}

// ChatMessage
#[serde(default)] pub notice: bool,

// ContentBlock
Task { task_id: String },
NoticeStart { task_id: Option<String> },
```

```
| Concern | Rule |
| --- | --- |
| Task anchor | The first `TaskUpdate` for an id pushes `Task { task_id }` at the current position, right after the spawning tool call |
| Task card | Rendered live from `session.tasks`. A single light line (title, state, progress) that expands to show the summary |
| Indicator | A strip above the composer appears while tasks are running ("N tasks running · title — progress"). Clicking it scrolls to the anchor |
| Notice | `AgentTurnStarted` pushes `NoticeStart` with the id of the most recently finished task. Content until `AgentTurnEnded` is stored with `notice: true`, and `build_transcript_segments` groups it into one collapsed Notice segment, never an Answer |
| Landmarks and defaults | Notices are skipped by answer landmarks, reply suggestions and empty-Enter defaults. These are still triggered only by `TurnComplete` |
| Sending | Allowed during an agent turn. Events route by notice brackets, not by `is_streaming` |
| Esc | Enabled while a turn is streaming or tasks are running. The hint reads "Esc stops N tasks" when tasks are running |
| Final states | User cancel: running tasks and an open notice become `Cancelled`. `ProcessEnded`: running tasks become `Interrupted`. On load: `Running` becomes `Interrupted`, and an unclosed notice is closed |
| Cancel-resync | Notice text is never captured as an unsynced draft |
| Persistence | Written on task state changes and at the end of a notice. Progress ticks only mark the session dirty |
```

Old sessions load unchanged because every new field has a serde default.

## Testing

- Unit tests for the Claude line → `task` / `agent_turn` / `process_ended` mapping, and
  for `map_update`.

- A scripted Claude peer covering four cases: a background task that finishes after
  `result`, an unprompted agent turn, a prompt held during an agent turn, and a respawn
  that cancels tasks. The peer also runs the case where Claude never starts an unprompted
  turn.

- Worker tests for idle event delivery and cancel with no turn running.

- Duckboard unit tests for task upsert and anchors, notice grouping, final-state rules,
  and conversion on load.
