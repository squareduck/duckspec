# @ Warm agent runtime

## ~ Paths on a handle

```
  AgentHandle (one chat)
  │
  ├─ main path
  │     conversation turns
  │     process-hot after first send when the harness supports it
  │     events forwarded between turns
  │     cancel (any time) ends main heat, completion follows teardown;
  │     next turn re-warms
  │
  └─ oneshot path (single, shared)
        title summary + reply suggestions
        one request at a time
        fresh logical session every call (N=1)
        each call bounded by the oneshot call budget (30s wall-clock today);
        over-budget fails to the caller
        any failure or timeout cold-resets oneshot heat before the next call
```

Main and oneshot are independent: cancelling a turn does not require tearing down the
oneshot path. Title and reply work never share the main conversation session.
