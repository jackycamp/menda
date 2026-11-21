# menda

Local terminal supervision of autonomous coding tasks.

Menda saves tasks in a local SQLite daemon and runs an authorized Codex workflow:
Plan, Implement, independent Review, Lead assessment and human approval of a
retained snapshot. Closing the frontend leaves the daemon running. Explicit
simulation and local subprocess fixture modes use isolated application storage.
Claude integration and the remaining MVP controls are still outside this release.
The agreed scope and delivery sequence are documented in:

- [MVP specification](/Users/jack/notes/menda/mvp-spec.md)
- [Agent delivery plan](docs/implementation-plan.md)
- [Specification consistency review](docs/spec-consistency-review.md)

Build both binaries and launch the persistent board (Rust 1.89 or newer):

```sh
cargo build --bins
cargo run --bin menda
```

Press `p` to register a repository, then `n` to create a Todo.
To delete a task, select it and press `d` or `Delete`. Confirm with
`y` / `Enter`, or keep it with `n` / `Esc`. Deletion works from the board and task
details, updates other clients, and survives restart. Repository files and project
registration stay intact; audit history is retained. Active tasks must finish or
be cancelled before deletion. Tasks with uncertain execution or preparation stay
visible for inspection. You can also enter a
repository directly in the task form; Save registers it if needed. Relative repo
paths resolve against the frontend’s working directory. Save persists the task
without launching agents or creating task branches/worktrees. Close and reopen
the TUI to find the same Todo. Multiple clients receive live updates, and the
frontend reconnects after a daemon restart while preserving draft input.

Normal Start offers Current branch (default) and New branch. Both use the selected
checkout at its current HEAD and preserve staged, unstaged and untracked work.
Worktree is visible as Coming soon and is disabled. Start shows resolved roles,
models and sandbox policies. Use `Ctrl-A` to authorize agents unless the global
setting already permits them, then Enter to Start. Plan, Review and assessment
are read-only; implementation uses Codex workspace-write with no automatic
permission escalation. One invocation runs at a time.

Press Enter for the task graph. Arrow keys select a node; Esc returns to the board.
Results shows plain PR and branch rows. PR shows `—` because Menda does not yet
store PR links. Open is disabled; `o` does not launch or resume an agent.
See [the task graph](docs/task-graph.md) for controls and limits.
At Needs review, press `r` to inspect the retained diff, original dirty context,
verification and Lead rationale. `a` approves the displayed snapshot after source
revalidation; `f` requests changes. `c` cancels while preserving files, branch and
history. Approval never commits or merges. See [Start options](docs/start-options.md),
[Codex support](docs/codex-capabilities.md) and [review snapshots](docs/review-snapshots.md).
The normal form has no base-branch field; old workspace/base defaults cannot
silently create a worktree or branch from main.

To exercise task 06 in disposable storage, use `--fixture-execution --data-dir PATH`.
This mode runs a fixed local executable in a managed worktree, streams bounded logs,
and supports Cancel of its owned child group. Closing the TUI leaves execution
running. Fixture success stays distinct from real task completion. See
[supervised fixture execution](docs/fixture-execution.md) for commands and limits.

For isolated application data, use `menda --data-dir /absolute/private/directory`.
The default is `~/.menda`. The daemon generates `menda.conf` only if absent.
Validate it with `menda config validate` (or put `--data-dir PATH` before `config`).
See [configuration](docs/configuration.md) and [IPC](docs/ipc.md) for details.

Run a simulated task through the workflow:

```sh
menda_sim_dir="$(mktemp -d /tmp/menda-sim.XXXXXX)"
cargo run --bin menda -- --simulate --data-dir "$menda_sim_dir"
```

Use a disposable repository with a commit. Save a Todo, press `s` and Enter to
Start the simulation, then `r` for review, `f` for written feedback, and `a` plus
Enter to approve it into Done. Clarification requires a response with `f`, followed
by an explicit `s` to Resume. See [simulation](docs/simulation.md) for fixture setup,
scenarios, history, session IDs, and limits.

One default provider/model/effort now applies to all roles unless overridden:

```conf
default_agent codex
default_model default
default_effort high
```

These settings live in the selected application directory’s `menda.conf`. Existing
role/provider overrides remain supported and existing files are not overwritten.
In simulation these are recorded settings; no provider is invoked.

Run the explicit in-memory demo:

```sh
cargo run --bin menda -- --demo
```

The board has Todo, In Progress, and Done columns. Queued, running, paused, blocked,
and needs-review tasks share In Progress and keep their specific status on the card.
Cards have individual borders and show only the title, repository path, status, and
time. Queued and paused are grey, blocked is red, running is purple, needs review
is amber, and done is green. Status labels remain visible alongside the colours.
Titles use bold text and two rows; terminal font size is controlled by your
terminal. Use the arrow keys or `hjkl` to select a column and card. Press `Enter` for details,
`n` for a new Todo, `e` to edit a Todo, `d` / `Delete` to delete a task,
and `r` on the seeded review task in In Progress to
inspect the illustrative review. Press `Esc` to return to the board and `q` or
`Ctrl-C` to quit. Columns follow the selection as the terminal narrows. Terminals
smaller than 20 columns by 14 rows show a resize message.

Creation and editing open a centred modal over the board, up to 112×34 cells
(about 40% wider and taller than the original). Larger terminals provide more
room for the objective and acceptance criteria. At 80x24, the single
form shows all four fields: repository path, title, objective, and acceptance
criteria. Short terminals scroll the form to keep the focused field visible.
Use `Tab` / `Shift-Tab` to move between fields. Type to append text, `Backspace`
to delete, and `Ctrl-U` to clear a field. `Enter` adds a newline to the objective
or acceptance criteria. `Ctrl-S` saves a Todo; `Esc` discards unsaved edits.
Repository path, title, and objective must contain non-whitespace text. Each task
stores its repository path in memory and shows it on its card.
Seeded paths such as `/demo/menda` are illustrative; paths are not opened or
validated as Git repositories. In the task graph, arrow keys select recorded
steps. The retained review scrolls with arrow keys or Page Up / Page Down;
`Home` returns to the top of the review.

In demo mode, tasks, elapsed times, activity, history, diffs, and verification
results are fixtures. Demo changes are lost on exit. The demo reads and writes no application data,
launches no agents or Git operations, and does not start a daemon. The in-memory
demo remains static; the persisted workflow is enabled only by `--simulate`. Real
execution, pause/cancel, and per-task execution overrides are deferred.
`mendad` runs the real Todo daemon; closing the frontend leaves it running. Task 09 is the first
real task from Todo to Done.

Exercise the persistent IPC foundation or full production terminal flow in
disposable repositories and isolated application directories:

```sh
cargo build --bins
python3 tests/ipc_demo.py
python3 tests/production_terminal.py
python3 tests/simulated_terminal.py
python3 tests/connection_terminal.py
python3 tests/managed_terminal.py
python3 tests/checkout_terminal.py
python3 tests/fixture_terminal.py
python3 tests/native_cancel_terminal.py
```

This demonstration saves and edits a Todo, disconnects clients, restarts the
local daemon, and reads the same record from script-owned temporary storage.
See [the IPC guide](docs/ipc.md) for protocol messages, automatic startup, data
directories, shutdown, limits, and task boundaries.

Validation commands:

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
RUSTDOCFLAGS='-D warnings' cargo doc --no-deps
cargo build --bins
python3 tests/demo_terminal.py
python3 tests/ipc_demo.py
python3 tests/production_terminal.py
python3 tests/simulated_terminal.py
python3 tests/connection_terminal.py
python3 tests/managed_terminal.py
python3 tests/checkout_terminal.py
python3 tests/fixture_terminal.py
python3 tests/native_cancel_terminal.py
```

The opt-in Python smoke test uses a Unix pseudo-terminal and temporary home and
working directories. It exercises create/edit, seeded details and review, resize,
quit, and Ctrl-C, and checks terminal restoration and absence of application files.
The Rust tests cover required fields, save/edit/discard, navigation, empty states,
small rendering sizes, and explicit demo selection.

Daemon tests use isolated temporary application directories and cover persistence,
atomic rollback, duplicate mutations, revisions, ordered replay, crash/restart,
concurrent automatic startup, protocol compatibility, deletion confirmation and
replay, private permissions, and
async responsiveness while SQLite waits for a write lock. Unix-socket integration
tests require permission to bind local sockets. Tests use isolated application
storage and disposable repositories, never the normal Menda database. Default
checks select explicit native-envelope executables and do not launch a provider.
The opt-in live commands below invoke actual Codex with existing authentication.
Fixture setup creates temporary Git commits. Save and registration only inspect
repository metadata; authorized normal Start runs in the same checkout, while
explicit fixture Start provisions a managed worktree. The production PTY
test checks that unstarted Todo source content, refs, and worktree
listings remain unchanged.

The workflow domain and typed records live under `src/core/`. Simulation uses
in-process deterministic results, distinct attempt rows, immutable fake result
artifacts, and explicit human gates. Tests cover missing verification, invalid
transitions, duplicate Start, stale approval, feedback, clarification, bounded
review/retry counters, interruption, isolation, and lack of automatic completion.


Actual Codex acceptance is explicit and separate from deterministic fixtures:

```sh
MENDA_CODEX_LIVE=1 cargo test adapters::codex::tests::live_ -- --ignored --test-threads=1 --nocapture
MENDA_CODEX_LIVE=1 python3 tests/codex_live_terminal.py --mode current
MENDA_CODEX_LIVE=1 python3 tests/codex_live_terminal.py --mode new
```

These checks use disposable worktrees/checkouts and private app storage. The New
TUI case closes during Implement and reconnects before review. Native live checks
retain their printed evidence directories and never copy credentials. Without
opt-in, native tests are ignored rather than reported as successful live runs.
Interrupted native tasks keep ownership and require intervention; this increment
does not add a general recovery override or automatic commit/merge.
