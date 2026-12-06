# menda

Run the Menda desktop:

```
cargo run
```

Menda runs the local service inside the desktop process. The service listens on
`~/.menda/run/menda.sock` by default. Open the desktop before running `menda ipc`
or sending reports from a session. These commands do not start a service.

A project uses an existing folder. New sessions start in that folder, even if
it is not a Git repository or is inside one. A reported file can be anywhere on
disk. Menda saves its absolute path and optional line number.
Older file report inputs and saved file links still work. Use an updated
`menda ipc` client to read new file replies. Older binaries cannot decode
the new path-only format.

Provider reports and hooks use the Unix socket directly. If a sandbox denies
access, Menda cannot save those reports. Menda cannot offer Resume for a new
Codex session if the hook cannot report its session ID.

If an older `mendad` still owns the data directory, stop that process before you
open Menda. Keep the data directory and the existing `run/mendad.lock` file.

## Map keys

The map reads these keys only when no terminal or form is open and no other
control has focus. The first key shows the cursor. While the task panel is
open, the selected hex moves with the cursor.

| Key | Action |
| --- | --- |
| `h` `j` `k` `l` or the arrow keys | Move the cursor one hex |
| `Enter` | Open the hex at the cursor |
| `[` and `]` | Go to the next older or newer task |
| `+` or `=` | Zoom in |
| `-` | Zoom out |
| `Esc` | Close the task panel |

## Release build

```
cargo build --release --bin menda
./target/release/menda
```
