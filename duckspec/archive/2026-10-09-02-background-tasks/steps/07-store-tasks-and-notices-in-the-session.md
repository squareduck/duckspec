# Store tasks and notices in the session

Add the task table and notice content to the chat session, and apply the events, final
states, and load rules.

## Prerequisites

- [x] @step neutral-background-events

## Context

- Claude's `task_progress` and `task_notification` lines carry no title or parent tool id,
  so those `TaskUpdate`s arrive with an empty `title` and `parent_tool_id: None`. When
  upserting, keep the stored title and parent id instead of overwriting them with empty
  values.

- The Claude agent sends `AgentTurnEnded` before `ProcessEnded` when Claude exits mid
  agent turn, but a user cancel kills the agent child with no ended bracket, so the cancel
  path must close an open notice itself.

## Tasks

- [x] 1. Add `ChatSession.tasks`, `ChatMessage.notice`, and `ContentBlock::Task` /
         `NoticeStart` with serde defaults in `crates/duckboard/src/chat_store.rs`

- [x] 2. Forward the new events through duckboard's `AgentEvent`, replacing the skip from
         the first step

- [x] 3. On `TaskUpdate`, upsert by id and push an anchor the first time an id is seen

- [x] 4. On `AgentTurnStarted` / `AgentTurnEnded`, open a notice linked to the most
         recently finished task and route bracketed content into notice messages

- [x] 5. On `ProcessEnded`, mark running tasks `Interrupted`; on load, mark running tasks
         `Interrupted` and close an unclosed notice

- [x] 6. Persist on task state changes and at notice end; progress only marks the session
         dirty

- [x] 7. Keep notice text out of the unsynced draft capture

- [x] 8. @spec chat/background-tasks Task tracking: Task updates upsert one entry and anchor it once

- [x] 9. @spec chat/background-tasks Agent notices: An agent turn is stored as one notice linked to its task

- [x] 10. @spec chat/background-tasks Agent notices: A send during an agent turn keeps the notice and the new turn apart

- [x] 11. @spec chat/background-tasks Interrupted work: Process end marks running tasks interrupted

- [x] 12. @spec chat/background-tasks Interrupted work: Reload marks running tasks interrupted and closes an open notice

- [x] 13. @spec chat/background-tasks Durable tasks: Tasks and notices survive persist and reload

- [x] 14. @spec chat/background-tasks Durable tasks: A session saved before tasks existed still loads

- [x] 15. @spec chat/cancel-resync Draft capture on cancellation: Notice text is never captured

## Outcomes

- The design did not name where a notice's final state lives. It is stored on the start
  block: `NoticeStart { task_id, state }`, with `NoticeState` `Open` / `Closed` /
  `Cancelled`. `ChatSession::notice_open()` reads the latest start block, so routing needs
  no separate flag.

- Assistant content is committed through `ChatSession::push_assistant`, which sets
  `notice` from `notice_open()`. Flushes, tool events, anchors and snapshots all use it.

- `begin_user_turn` was split out of `send_prompt_text` so a send during an agent turn can
  be tested without an agent handle.

- `last_finished_task` is runtime-only, so a notice after a reload links to no task.
