# @ Chat cancel resync

## @ Capture rule

Only the **uncommitted in-flight draft** at cancellation is captured. Answer text
committed at a tool boundary is already recorded in the agent runtime's own history, so
committing it again would duplicate context. When the in-flight draft is empty at
cancellation, both sides already agree and nothing is recorded. Notice text from a turn
the harness started on its own is never captured: it is the agent's own output, not a
reply to the user's turn.

The captured draft is stored on the session and persists with it, so the resync survives
an app restart between the cancellation and the next send.
