# Start a native task in the selected checkout

Normal Start defaults to Current branch. New branch creates and switches to a new
branch at the same current HEAD, in the same checkout. Both preserve staged,
unstaged and untracked work. Worktree is visible as Coming soon and is disabled.
Legacy base/workspace defaults never choose a worktree or branch from main.

Save a Todo, press `s`, and inspect the directory, branch, HEAD, resolved Codex
roles/models and policies. Tab/arrows select Current or New; enter a literal new
branch name when needed. Use `Ctrl-A` to authorize unattended agents for this task,
then Enter. A permitting global `unattended_execution` setting preselects consent.
Esc cancels the dialog. Missing consent, unsupported providers/policies or invalid
branch choices fail before branch mutation where possible.

Current uses the checkout as it is. New uses `git switch --no-track -c` at the
captured HEAD, never an existing branch or different tree. Menda never stashes,
resets, cleans, commits or merges source. Detached/unborn checkouts cannot Start.
Git intent, ownership, initial bytes and invocation intent are durable before
provider work. Repeated Start does not create another branch or execution.

The native workflow runs Plan → Implement → independent Review → Lead assessment.
Only implementation has workspace-write policy. Other roles are read-only;
approval is `never`, and unsupported permissions are not broadened. One invocation
runs at a time. Frozen settings and actual native session IDs remain in history.
Lead and implementation sessions can be reused only when compatible; review
conversations are always fresh. See [Codex support](codex-capabilities.md).

Enter opens details over the board. Use `h` to refresh history, `o`/`O` for logs and
`]` for the next stdout page. Closing the TUI does not stop the workflow. Reopen it
to inspect progress or the pending human checkpoint.

At Needs review, `r` opens the retained snapshot. It includes requirements, original
dirty context, task changes, agent verification and selected native command evidence,
findings/disputes and Lead rationale. Review pages use `]` for next and `[` for
first. `a` confirms approval of that displayed ID; changed HEAD/index/content rejects
it and blocks the task. `f` requests changes instead. Done requires explicit stable
snapshot approval. See [review snapshots](review-snapshots.md) for limits.

`c` confirms Cancel. Menda stops its owned invocation before releasing the checkout.
Files, branch, logs and history stay intact. Unknown termination remains Blocked
with cancellation intent and ownership retained. Legacy preparation-only records
remain readable/cancelable and never gain execution permission automatically.
An interrupted New branch intent without preparation proof remains fenced.
Restart never signals saved PIDs or launches replacement work. Native recovery
controls are not supplied in this increment; pending human checkpoints survive.

## Disposable acceptance commands

```sh
cargo build --bins
python3 tests/managed_terminal.py
python3 tests/checkout_terminal.py
python3 tests/native_cancel_terminal.py
```

These commands explicitly select a deterministic native-envelope test executable.
They are not live provider acceptance and do not become a runtime fallback.
Actual Codex TUI acceptance uses native authentication in disposable repositories:

```sh
MENDA_CODEX_LIVE=1 python3 tests/codex_live_terminal.py --mode current
MENDA_CODEX_LIVE=1 python3 tests/codex_live_terminal.py --mode new
```

The New case closes the frontend during Implement and reconnects before approval.
Live evidence stays in the printed temporary directory; no authentication files
are copied. Neither mode uses `~/.menda` or the development checkout as a fixture.
Simulation still invokes no provider or Git mutations. The explicit subprocess
fixture harness still uses managed worktrees in its own isolated storage.

## Upgrade the running daemon

Build/install both binaries together. Protocol7 adds native Start consent and
snapshot approval, so an old frontend/daemon must not share its old semantics.
Close the frontend and stop the previous daemon with its matching client or the
previously documented verified-owner procedure, then start the new binary. An
incompatible daemon is reported; Menda never starts a second writer to bypass it.
Upgrade tests do not stop the user's real daemon.
