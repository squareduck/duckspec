# @ Claude harness

## ~ Duplex heat

After the first prompt has started Claude, the agent keeps a long-lived `claude` duplex
session (`--input-format stream-json` and `--output-format stream-json`) for the main path
while that process is still the session and was spawned with the prompt's model and
effort. A matching prompt reuses the process. A prompt whose model or effort differs ends
it and starts Claude again with `--resume` for the same native session id, `--model`, and
`--effort` when the prompt has a level. Before ending the process, the agent reports every
task that started and has not finished as cancelled. Changing model or effort during an
in-flight turn waits for the following prompt. Title and reply oneshots do not use this
process.

Cancel — a `session/cancel` notification, or the parent closing stdin — stops Claude
within the agent stop budget:

```
session/cancel ─► interrupt control request ─► result? ──yes──► reply `cancelled`
                         │ no, within stop budget
                         ▼
                  close stdin + SIGTERM ─► SIGKILL ─► reply `cancelled`
```

Running tasks are reported cancelled before the reply, and heat always ends. The next turn
may start Claude again and still resume the prior native session id.
