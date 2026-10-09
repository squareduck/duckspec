# @ Claude harness

## ~ Profile emission

The agent emits the shared client's dialect profile so one client mapper serves Claude and
Grok:

```
Claude stream                          profile session/update
─────────────────────────────────────  ─────────────────────────────
assistant text deltas              →   agent_message_chunk
thinking deltas                    →   agent_thought_chunk
tool use / result                  →   tool_call / tool_call_update
task_started / task_progress /
task_updated / task_notification   →   task
```

Updates are delivered to the host as they arrive from Claude, not held until the prompt
result. When Claude does not produce thinking, no thought chunks are emitted.

Task status folds into the profile's task states: a started or progressing task is
running, `completed` is completed, `failed` is failed, and `stopped`, `killed`, or
`cancelled` is cancelled.

Output that carries a parent tool use id belongs to a subagent. It produces no profile
updates; the subagent is represented only by its task and that task's progress.

## @ Duplex heat

After the first prompt has started Claude, the agent keeps a long-lived `claude` duplex
session (`--input-format stream-json` and `--output-format stream-json`) for the main path
while that process is still the session and was spawned with the prompt's model and
effort. A matching prompt reuses the process. A prompt whose model or effort differs ends
it and starts Claude again with `--resume` for the same native session id, `--model`, and
`--effort` when the prompt has a level. Before ending the process, the agent reports every
task that started and has not finished as cancelled. Cancel ends heat; the next turn may
start Claude again and still resume a prior native session id. Changing model or effort
during an in-flight turn waits for the following prompt. Title and reply oneshots do not
use this process.

## + Between prompts

The agent reads Claude's output continuously, not only while a prompt is pending. One loop
owns the session and tracks what the current output belongs to:

```
          prompt written                     result
 Idle ───────────────────► PromptTurn ───────────────► Idle
   │                                                    ▲
   │ claude output while idle                result     │
   └──────────────────────► AgentTurn ──────────────────┘
```

- Task updates flow in every state.

- A turn Claude starts on its own is bracketed by `agent_turn` started and ended; its
  content uses the ordinary profile updates.

- A prompt that arrives during an agent turn is held and written to Claude after that
  turn's result, so each `result` answers exactly one turn.

- AskUserQuestion during an agent turn is completed without accepting the questionnaire.

- If `claude` exits while idle, the agent emits `process_ended` and drops heat.
