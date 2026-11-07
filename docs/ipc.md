# Local daemon and IPC

The production board and task form use the local durable daemon.
`menda --demo` continues to use its isolated in-memory fixtures.

Build both executables before using IPC:

```sh
cargo build --bins
```

`mendad [--data-dir ABSOLUTE_PATH]` runs the daemon in the foreground. Without an
override it uses `~/.menda`. The daemon creates private application directories,
`menda.db`, a diagnostic PID file, and `run/menda.sock`. It stores no agent
credentials. Saving and registering use read-only Git discovery. Normal Start prepares Current branch or New branch in the selected checkout; authorized Codex workflows use the selected checkout. Worktree is Coming soon. See [Start options](start-options.md).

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
version 7 requires `version`, `request_id`, and `kind`. Request IDs contain 1 to
128 bytes without control characters. These examples use an isolated directory:

```sh
menda_data_dir="$(mktemp -d /tmp/menda-ipc.XXXXXX)"
target/debug/menda --data-dir "$menda_data_dir" ipc <<'JSON'
{"version":7,"request_id":"create-example-1","kind":"create_todo","draft":{"repo_path":"/absolute/path/to/your/repository","title":"Add greeting","objective":"Add a greeting function and a test","acceptance":"The test passes"}}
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
| `ping` | none | `pong`, including daemon PID and `preparation`/`simulation`/`fixture_execution` mode |
| `get_history` | `id` | `history`, with task ID and chronological attempts |
| `start` | `id`, `expected_revision`, optional `choice`, `consent` | `mutation`; authorized Current/New native workflow in normal mode, fake workflow in simulation |
| `request_changes` | `id`, `expected_revision`, `feedback` | `mutation`; native or simulated review feedback |
| `respond` | `id`, `expected_revision`, `response` | `mutation`; records clarification, does not Resume |
| `resume` | `id`, `expected_revision` | `mutation`; guarded simulation continuation |
| `approve_snapshot` | `id`, `expected_revision`, `snapshot_id` | `mutation`; exact pending native snapshot approval; changed source invalidates and blocks |
| `read_snapshot` | `id`, `snapshot_id`, `offset`, `limit` (1..16384) | `review_page`; retained text, next offset and EOF |
| `approve` | `id`, `expected_revision`, `review_token` | `mutation`; explicit simulated approval |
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

## Deleting a task

`delete_todo` requires the Todo ID and the revision the user inspected. The daemon
rejects stale revisions and checks every retained invocation for confirmed stopped
execution. Active tasks require Cancel first; interrupted or uncertain executions,
unfinished simulation attempts and unproven preparation/ownership remain visible.
Safely queued, stopped Blocked, NeedsReview, Cancelled and Completed tasks can be
deleted. The delete request does not open the repository or change its files.

A successful deletion releases only the saved task owner/token reservation and
invalidates pending snapshot approval. It commits these changes with the deletion
marker, `WorkstreamDeleted` event and request result atomically. Branches, worktrees,
files, logs and snapshots remain intact. List/get/snapshot operations omit deleted Todos. Project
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
{"version":7,"request_id":"stop-example-1","kind":"shutdown"}
JSON
```

SIGINT and SIGTERM also request clean shutdown. Accepted database work drains
before the lock is released. Shutdown does not change Todo status.

After a protocol upgrade, build both binaries with `cargo build --bins` and
restart the old daemon. If it rejects the new client's shutdown request, inspect
the PID in the selected data directory's `run/mendad.pid`, verify that it belongs
to that directory's `mendad`, and send that process SIGTERM. The TUI reconnects
automatically. Saved tasks and open drafts are retained. An unsent Save while
disconnected leaves the form editable; retry Ctrl-S once connected. A save already
in flight retains its request ID and retries automatically after reconnecting.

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

Schema 7 adds checkout preparation records and native identity reservation indexes; it retains supervised execution records and cancellation state, plus managed provisioning intent, workspace reservations, request receipts, and projects, planned/effective settings, workflow continuation,
attempts, registration metadata, deletion markers, events, request results, mode,
and database identity. Migration from schemas 1–6 preserves records,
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
validation remains part of the cross-platform delivery work. Real agents, real workflow execution, and recovery of uncertain agent work remain
outside task 04. Explicitly selected simulation is documented separately. Configuration edits take effect after daemon restart until the
explicit reload controls are delivered.


## Protocol upgrade

Protocol 6 includes supervised fixture execution and Cancel/log controls alongside workflow operations, typed lifecycle state, history, and an explicit
daemon mode handshake. Old clients
and daemons fail the version handshake; a client never starts a second writer to
work around that error. Stop an older daemon with its matching client or Ctrl-C
in its foreground terminal before using the updated binaries. Database migration
occurs once the updated daemon has acquired exclusive ownership.


## Simulation requests

Select simulation explicitly on both ends:

```sh
mendad --simulate --data-dir /absolute/private/simulation-directory
menda --simulate --data-dir /absolute/private/simulation-directory ipc
```

The daemon also starts automatically when the simulation frontend/IPC client needs
it. The mode handshake must match; a client never starts a competing writer to get
around a mismatch. A normal preparation daemon prepares the selected checkout on Start and stops Blocked without agents. Other workflow mutations return `execution_disabled`. Directories are permanently marked with their execution mode.

`start` accepts `happy`, `clarification`, `review_changes`, `missing_verification`,
`exhaust_revisions`, or `safe_retry` as `scenario` (default `happy`). It queues one
fixed `implement-review` workflow and records effective configuration. It never
launches a provider. A second simulation Start is rejected; a retry with the same successful
request ID returns the original acknowledgement without dispatching again.

Started records carry `workflow` with identifier/version, phase, simulated flag,
settings, counters, session identities, typed current reports, and human feedback.
Approvals must name the current review token and task revision. Feedback returns
to assessment; clarification stays blocked until an explicit Resume. Requests that
would bypass a step, approve stale evidence, ignore missing verification, or clear
an unrecoverable block fail without advancing state. Only explicit approval reaches
Completed. All check results are simulated/not run and remain labelled that way.

Every workflow transition advances the task revision and event cursor. Clients
must ignore mutation acknowledgements older than a task revision already applied
from the stream. The current TUI does this, preserving newer progress after a
network retry returns a historical cached response. Attempt history and artifacts
are retained across subsequent passes and daemon restarts. Simulation recovery
never authorizes real process recovery or validates a real Git snapshot.

## Normal checkout preparation

`get_start_options` with `id` returns the current checkout branch, HEAD and initial
change summary. It acquires no reservation. `start` defaults to Current branch
when `choice` is absent. Supported choice objects are:

```json
{"mode":"current"}
{"mode":"new_branch","name":"my-new-branch"}
```

`{"mode":"worktree"}` returns `worktree_unavailable` before provisioning. Old
workspace/base defaults do not select a worktree or another commit. Simulation
accepts its existing `scenario` field and retains its explicit no-Git contract.
Fixture subprocess Start remains a separate operation and explicit mode.

Normal Todos carry an optional `checkout` record with owner, operation token,
canonical/native workspace and Git identities, original/selected branch, starting
commit, frozen settings and initial evidence reference. `preparation_completed_at`
is a monotonic completion proof, independent of later Ready/Blocked observations.
Events are `CheckoutPrepared`, `CheckoutPreparationIntended`,
`CheckoutPreparationFinished`, `CheckoutReconciled` and `CheckoutCancelled`.

Current preparation commits its task, reservation, proof, event and response
atomically without Git mutation. New branch commits intent and request identity
before Git switching, then commits proven completion and response afterward.
Repeated successful request IDs return historical acknowledgements. Interrupted
request replay never switches or retries Git. Branch names matching the intent
do not prove interrupted completion.

Normal `cancel` requires a completed preparation and no workflow, attempt or
execution history. Its transaction marks Cancelled, releases only that task's
reservation and stores its event/response. It performs no Git/files operation.
An interrupted New intent without proof cannot release ownership. See
[Start options](start-options.md) for retained pre-existing evidence and limits.

Existing legacy managed records and cached acknowledgements remain readable.
Their reconciliation is unchanged; normal new Starts no longer provision them.
See [managed worktrees and legacy records](managed-workspaces.md).

## Supervised fixture requests

Protocol 6 includes explicit `fixture_execution` mode, execution records, Cancel and
bounded log reads. Build both binaries and restart old daemons before using it.
Older client/daemon versions fail the handshake without starting another writer.
Fixture mode requires `--fixture-execution --data-dir ABSOLUTE_PATH` on both ends
and rejects the normal application directory. Mode identity persists in SQLite.

| Kind | Fields | Result |
| --- | --- | --- |
| `start_fixture` | `id`, `expected_revision`, optional fixed `scenario` | `mutation`; provisions a managed workspace and records one launch intent |
| `cancel` | `id`, `expected_revision` | `mutation`; guarded normal checkout release, or supervised fixture cancellation |
| `get_executions` | `id` | `executions`; labelled subprocess records for that task |
| `read_log` | `execution_id`, `stream` (`stdout`/`stderr`), `offset`, `limit` | `log`; byte offsets and bounded text |

Fixture Start is unavailable in normal or simulation modes. No operation accepts
an arbitrary executable or shell command. `read_log` resolves a stored execution
identity and fixed stream filename, never a caller-provided path. Limits are
1 to 16384 bytes per log request. `next_offset` advances by source bytes, while
invalid UTF-8 is displayed with replacement characters.

Todos carry an optional `execution` record. Its immutable specification, token,
phase, process ownership diagnostics and cancellation intent are separate from
simulated `workflow` and attempt/session records. New lifecycle states are
`cancelling` and `cancelled`; neither means successful completion. Events include
`ExecutionLaunchIntended`, `ExecutionStarted`, `CancellationRequested`,
`ExecutionFinished` and `ExecutionInterrupted`. State and its event commit
atomically. Late results cannot override durable cancellation.

See [supervised fixture execution](fixture-execution.md) for isolated commands,
artifact bounds, child-group ownership, crash fencing and current exclusions.

## Version 6 restart requirement

Version 6 changes normal Start semantics and adds checkout options. Build both
binaries and restart an older daemon before using the new UI. A version-5 daemon
must not receive a new Current confirmation and interpret it as managed worktree
provisioning. The protocol handshake rejects that pairing, even when `choice`
is omitted. A failed handshake never starts a competing writer. Use the shutdown
procedure above with the old matching client or its verified daemon PID. Tests
never stop or restart the user's real application daemon.


Protocol7 fences native Start authorization from prep-only clients. In normal
mode, `consent:true` or a permitting global setting is required before any branch
mutation. The frozen workflow is explicitly non-simulated. `get_executions` returns
native attempts with actual session/results and retained artifact locations;
`get_history` remains the simulation attempt API. Log pages name their execution
and stream. Native history responses are bounded; oversized histories return a
limit error while their artifacts remain retained.

`approve_snapshot` names the pending retained ID and expected revision. It checks
all task executions have proven stopped, checks the checkout owner/branch/native
identities and revalidates HEAD/index/content. Approval decision, Done and release
share one transaction. A source mismatch returns a Blocked mutation with an
invalidation event; no approval or release occurs. Old snapshot text remains
readable after source edits. Native `resume`/clarification recovery controls are
not enabled here; interrupted work remains fenced. Cancel can release only a
proven stopped owner. The normal-mode wire tag stays `preparation` for existing
application-directory identity; it does not imply that authorized native work is
simulated or disabled.
