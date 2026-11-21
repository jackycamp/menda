# Task graph

Press Enter on a task to open its graph. Arrow keys select a node. Esc returns
to the board with the same task selected.

The graph shows recorded execution steps and transitions. Repeated steps share a
node, so revision and retry paths can form cycles. Node status comes from the
latest recorded visit. Blocked tasks show their saved reason. The existing
clarification response dialog shows the saved question before you answer.
Opening a Todo does not create workflow steps or start an
agent. The daemon still runs the existing workflow.

Results contains two plain rows. PR shows `—` because Menda does not yet store PR
links. Branch shows the saved checkout or managed-worktree branch. These results
remain visible after a task stops or completes.

Open is disabled in this increment. Menda does not yet support opening the lead's
interactive session. Pressing `o` does not launch or resume an agent. The task view
has no transcript, subagent attachment, pass controls, or result tabs.

Existing Start, review, approval, feedback, cancellation, editing, and deletion
keys still work. The retained review screen and its approval checks are unchanged.
Simulation and fixture execution remain explicit modes. Demo graphs are static
fixtures and cannot open real sessions.

For a demonstration that creates no application data:

```sh
cargo build --bins
./target/debug/menda --demo
```
