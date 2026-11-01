# Todo daemon and IPC

Task 03 connects the production board and task form to the durable Todo daemon.
`menda --demo` continues to use its isolated in-memory fixtures.

Build both executables before using IPC:

```sh
cargo build --bins
```

`mendad [--data-dir ABSOLUTE_PATH]` runs the daemon in the foreground. Without an
override it uses `~/.menda`. The daemon creates private application directories,
`menda.db`, a diagnostic PID file, and `run/menda.sock`. It stores no agent
credentials and runs no agents. Repository discovery uses read-only Git commands. Only Todo records can be created.

`menda [--data-dir ABSOLUTE_PATH] ipc` reads one newline-terminated JSON request
from stdin, starts the sibling `mendad` executable if necessary, and prints JSON
responses. Both installed executables must be in the same directory. Automatic
startup creates a separate process group and redirects diagnostics to
`logs/mendad.log`; closing or interrupting the client leaves the daemon running.
An existing incompatible daemon causes an error rather than another startup.

For an isolated end-to-end demonstration, run:

```sh
python3 tests/ipc_demo.py
```

This script uses its own temporary data directory. It saves and edits a Todo
through separate clients, stops the daemon, automatically restarts it, confirms
that the same record and cursor survive, then shuts it down and removes the
script-owned data. It does not touch `~/.menda` or a development checkout. It creates its own
disposable Git repository and preserves it throughout the demonstration.

## Requests

Transport is newline-delimited UTF-8 JSON over a Unix domain socket. Protocol
version 3 requires `version`, `request_id`, and `kind`. Request IDs contain 1 to
128 bytes without control characters. These examples use an isolated directory:

```sh
menda_data_dir="$(mktemp -d /tmp/menda-ipc.XXXXXX)"
target/debug/menda --data-dir "$menda_data_dir" ipc <<'JSON'
{"version":3,"request_id":"create-example-1","kind":"create_todo","draft":{"repo_path":"/absolute/path/to/your/repository","title":"Add greeting","objective":"Add a greeting function and a test","acceptance":"The test passes"}}
JSON
```

The repository path must be absolute and identify a Git working repository. The
daemon discovers and canonicalizes its root, so a symlink or subdirectory maps to
the same project. Saving a Todo registers its repository if necessary. Registration
can also be requested before creating any task. No branches, commits, worktrees,
workspace locks, or provider processes are created by these operations. Dirty
source checkouts are accepted when preparing drafts.

Supported kinds:

| Kind | Additional fields | Result kind |
| --- | --- | --- |
| `get_config` | none | `config`, the daemon’s active defaults |
| `register_project` | `repo_path` | `project`, including registration and cursor |
| `ping` | none | `pong`, including the daemon PID |
| `create_todo` | `draft` | `mutation`, including `change` and `cursor` |
| `update_todo` | `id`, `expected_revision`, `draft` | `mutation` |
| `delete_todo` | `id`, `expected_revision` | `deleted`, including `deleted_todo_id` and cursor |
| `get_todo` | `id` | `todo` |
| `list_todos` | none | `todos` |
| `list_projects` | none | `projects` |
| `snapshot` | none | `snapshot` |
| `subscribe` | `after`: cursor or `null` | initial `snapshot` or `events`, then `events` |
| `shutdown` | none | `stopping` |

A draft has `repo_path`, `title`, `objective`, optional `acceptance`, and optional
`base_branch` (`auto`, `default`, `current`, or an explicit ref). Title and
objective must contain non-whitespace text. Updating requires the revision most
recently read by the client; a successful edit increments it. Every response has
`version`, `request_id`, and `kind`. Errors have kind `error`, `code`, and `message`.
The CLI exits unsuccessfully for errors. A malformed frame may have an empty
response request ID because the daemon cannot decode its envelope.

Retry a save with the same request ID and the same operation after losing a
response. The daemon returns the original successful result, including its
original cursor, without another state change or event. Reusing an ID for a
different operation returns `request_id_conflict`. An edit based on an outdated
revision returns `stale_revision`; get the latest record before preparing a new
edit with a new request ID. Request records survive daemon restarts. Validation
and failed writes are rolled back and do not reserve the ID.

## Deleting an unstarted Todo

`delete_todo` requires the Todo ID and the revision the user inspected. The daemon
rejects stale revisions, tasks outside Todo, and tasks with queued/started execution
history. The delete request does not open the repository or change its files.

A successful deletion commits a deletion marker, `WorkstreamDeleted` event, and
request result atomically. List/get/snapshot operations omit deleted Todos. Project
registration is retained. Rows and historical events remain in the private database
for audit and foreign-key integrity; deletion is not a history purge, and there is
no restore command yet. Retrying the same successful request returns its original
`deleted` response and cursor. A new request to delete it again returns `not_found`.
A delayed retry of an earlier successful create/edit is a historical acknowledgement
and does not restore the deleted Todo; use snapshots/events as authoritative state.

Deletion events have a `workstream_id` and a payload of the form
`{"deleted_todo_id":"..."}`. Clients remove that ID from their state and apply
each batch cursor normally. Replay after reconnect includes these events, preventing
deleted tasks from reappearing. Current clients also ignore delayed save results
for IDs they have already observed as deleted.

To stop the example daemon cleanly:

```sh
target/debug/menda --data-dir "$menda_data_dir" ipc <<'JSON'
{"version":3,"request_id":"stop-example-1","kind":"shutdown"}
JSON
```

SIGINT and SIGTERM also request clean shutdown. Accepted database work drains
before the lock is released. Shutdown does not change Todo status.

## Snapshots and reconnect

A snapshot contains all projects, all Todos, and a cursor of the form
`{"database_id":"...","sequence":12}`. Its rows and cursor come from the same
database transaction. Clients replace their local state when receiving a snapshot.

Subscribe with `after: null` to receive a snapshot, then ordered event batches.
Use a dedicated connection for a subscription. The server subscribes to change
notifications before reading the initial state, so a concurrent write cannot fall
between the snapshot and the stream. Events have a unique ID, workstream ID,
event type, Unix timestamp in seconds, structured payload, and a global sequence.
Workstream payloads contain the full changed Todo and its project metadata; apply
them as upserts to both collections. `ProjectRegistered` payloads contain only
`project` and have a null `workstream_id`. Upsert the project without creating a
Todo. Registration also advances the durable event cursor.

Keep the cursor only after applying a batch. After disconnection, subscribe with
that cursor to replay committed events strictly after its sequence. `more: true`
means another batch follows immediately. A cursor from a different database, a
negative sequence, or one ahead of the database produces a fresh snapshot. Event
retention/pruning is not implemented, so valid older cursors remain replayable.
Empty batches are allowed and leave the cursor unchanged.

The CLI exposes this reconnect operation; it does not automatically retry a lost
connection. Reuse mutation IDs when the previous outcome is uncertain. Reconnect
alone never grants permission to execute work.

## Ownership, bounds, and current limits

The daemon holds an exclusive OS file lock for the data directory before opening
SQLite or replacing a stale socket. The lock file stays in place across restarts;
a PID file is diagnostic only. Application directories require mode 0700 and
current-user ownership. Files and the socket use mode 0600. Insecure existing
paths and symlinks at application files are rejected rather than rewritten.

Schema 3 stores projects, planned Todo defaults, registration metadata, deletion
markers, events,
request results, and database identity. Migration from schemas 1 and 2 preserves records,
event sequences, and successful mutation IDs. Legacy Todos have no planned
settings until edited and saved. SQLite is bundled, uses WAL and foreign keys, and runs on a dedicated
blocking worker. Mutations acquire the SQLite write lock before reading and write
state, events, and request results in the same transaction. Future schema versions
are rejected without migration or execution.

Limits are 64 KiB per request frame, 1 MiB per response, 64 clients, 32 queued
database jobs, and 16 lightweight subscription notifications. Event batches have
at most 64 records and a bounded byte budget. Slow writes time out after five
seconds. Idle request connections time out after 30 seconds. A lagged notification
queue triggers replay from durable events rather than dropping state updates.
Socket paths remain subject to platform Unix-socket path-length limits.

Lists and snapshots return `result_too_large` when either collection exceeds
roughly 0.5 MiB of encoded records. Pagination is deferred. These limits prevent
unbounded memory use; database history and request records are not pruned yet.
Startup waits up to ten seconds for readiness. Startup errors are written to the
daemon log. The Rust minimum version is 1.89 because the selected bundled SQLite
binding requires it.

The implementation and deterministic tests were validated on macOS. Linux
validation remains part of the cross-platform delivery work. Live agents, workflow execution, and recovery of uncertain agent work remain
outside task 03. Configuration edits take effect after daemon restart until the
explicit reload controls are delivered.


## Protocol upgrade

Protocol 3 adds deletion operations and removal events to the task 03 protocol. Old clients
and daemons fail the version handshake; a client never starts a second writer to
work around that error. Stop an older daemon with its matching client or Ctrl-C
in its foreground terminal before using the updated binaries. Database migration
occurs once the updated daemon has acquired exclusive ownership.
