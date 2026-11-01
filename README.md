# menda

Local terminal supervision of autonomous coding tasks.

Delivery tasks 01 and 02 provide an explicitly labelled, in-memory demo and a
persistent Todo daemon with JSON IPC. The production board connection is task 03.
The agreed scope and delivery sequence are documented in:

- [MVP specification](/Users/jack/notes/menda/mvp-spec.md)
- [Agent delivery plan](docs/implementation-plan.md)
- [Specification consistency review](docs/spec-consistency-review.md)

Run the demo from this directory (Rust 1.89 or newer):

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
`n` for a new Todo, `e` to edit a Todo, and `r` on the seeded review task in In Progress to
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
stores its repository path in memory and shows it on its card and in details.
Seeded paths such as `/demo/menda` are illustrative; paths are not opened or
validated as Git repositories. Details and review scroll with arrow keys or
Page Up / Page Down; `Home` returns to the top.

All tasks, elapsed times, activity, history, diffs, and verification results are
fixtures. Changes are lost on exit. The demo reads and writes no application data,
launches no agents or Git operations, and does not start a daemon. Start, Pause,
Resume, Cancel, approval, feedback, provider settings, and the production TUI
are deferred. Running `menda` without `--demo` reports an unimplemented TUI and
exits unsuccessfully. `mendad` now runs the real Todo daemon. Task 09 is the first
real task from Todo to Done.

The task 02 foundation can be exercised independently of the demo UI:

```sh
cargo build --bins
python3 tests/ipc_demo.py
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
cargo doc --no-deps
cargo build --bins
python3 tests/demo_terminal.py
python3 tests/ipc_demo.py
```

The opt-in Python smoke test uses a Unix pseudo-terminal and temporary home and
working directories. It exercises create/edit, seeded details and review, resize,
quit, and Ctrl-C, and checks terminal restoration and absence of application files.
The Rust tests cover required fields, save/edit/discard, navigation, empty states,
small rendering sizes, and explicit demo selection.

Daemon tests use isolated temporary application directories and cover persistence,
atomic rollback, duplicate mutations, revisions, ordered replay, crash/restart,
concurrent automatic startup, protocol compatibility, private permissions, and
async responsiveness while SQLite waits for a write lock. Unix-socket integration
tests require permission to bind local sockets. No test uses the normal Menda
database or launches a provider.
