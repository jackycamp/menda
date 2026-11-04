# Supervised fixture execution

Task 06 runs fixed local test executables under daemon supervision. It does not
invoke Codex, Claude or another coding agent. Normal Start prepares Current/New branch in the selected checkout. Explicit
simulation keeps its no-Git contract. See [Start options](start-options.md). Fixture success never marks a production
task Done and provides no real review approval.

## Run an isolated demonstration

Use a disposable repository and a separate application directory:

```sh
cargo build --bins
menda_fixture_dir="$(mktemp -d /tmp/menda-execution.XXXXXX)"
mkdir "$menda_fixture_dir/project"
git -C "$menda_fixture_dir/project" init --quiet --initial-branch=main
git -C "$menda_fixture_dir/project" -c core.hooksPath=/dev/null -c commit.gpgsign=false -c user.name=Fixture -c user.email=fixture@example.invalid commit --quiet --allow-empty -m "Fixture execution base"
printf 'Project path: %s\n' "$menda_fixture_dir/project"
cargo run --bin menda -- --fixture-execution --data-dir "$menda_fixture_dir/data"
```

Press `n`, enter the printed repository path, title and objective, then save with
`Ctrl-S`. Save creates no process or worktree. Press `s` to open the fixture Start
confirmation. Tab selects a fixed scenario. Enter explicitly authorizes one
invocation and its managed worktree. All fixture screens identify the mode.

Choose `child` to observe a long-running fixture with a child process. It writes
files in the managed worktree and streams both output channels. Close the TUI and
reopen it with the same command. The daemon keeps the invocation running. Open
its details with Enter. Press `o` for a bounded stdout chunk, `O` for stderr, or
`]` for the next stdout chunk. Existing detail scrolling still works.

Press `c` and Enter to request cancellation. The task stays Cancelling until the
daemon proves its owned process group has stopped. Cancelled is distinct from
Done. Cancellation preserves worktree files, branch, logs and result artifacts.
A successful fixture instead stops as Blocked with a labelled fixture result.
You can cancel that stopped invocation to release its workspace reservation.

Run the automated terminal demonstration with:

```sh
python3 tests/fixture_terminal.py
```

It uses a disposable repository, isolated application storage and provider trap
executables. It checks real file writes, both streams, UI responsiveness,
close/reconnect, child-group cancellation and retained files/logs. It never uses
`~/.menda` or the development checkout as an application fixture.

## Fixed scenarios

| Scenario | Behaviour |
| --- | --- |
| `happy` | writes fixture files, round-trips structured stdin, streams logs and writes a validated fixture result |
| `slow` | streams progress long enough to close and reopen the TUI |
| `child` | waits for a child that ignores TERM, so cancellation exercises group KILL |
| `leader_exits` | exits while a child remains; the supervisor stops that group before finalizing |
| `ignore_term` | ignores TERM and requires forced termination on timeout or Cancel |
| `flood` | writes raw stdout/stderr without line boundaries until the log quota stops it |
| `malformed`, `missing`, `oversized` | produces invalid, absent or excessive structured output |
| `nonzero` | writes plausible result JSON but exits unsuccessfully |
| `stdin_stall` | does not consume stdin; timeout or Cancel still stops it |
| `late_output` | emits output and plausible success after TERM; durable cancellation still wins |

Timeouts use the frozen `step_timeout_seconds` setting. No process retry runs.
The fixture protocol accepts only scenario identifiers. It does not accept an
executable, shell command, working directory or arbitrary argument list.

## Durable state and bounded evidence

Start records a unique launch ID, token, executable argument vector, owned working
directory, structured prompt, permission label, timeout and artifact paths before
spawn. The supervisor runs outside the SQLite actor and async socket loop. It
revalidates workspace identity before spawning and stores observed PID, process
group and process-start diagnostics after acquiring the runtime Child handle.
If that metadata cannot be stored, it stops the runtime-owned group.

The runner writes stdin concurrently with fixed-size raw reads from stdout and
stderr. It closes stdin after the prompt. A stalled input consumer, long line or
output flood cannot prevent cancellation checks. Combined stdout/stderr retention
is capped at 1 MiB per invocation. A quota or write failure stops execution and
records a failure. Structured result parsing is capped at 64 KiB. Log reads use
byte offsets and a maximum 16 KiB chunk; the TUI retains one 4 KiB page at a time.
Each displayed page and pending read identifies its execution, stream and byte
offset. Task switches hide other execution logs, late replies cannot replace a
different requested source, and stdout navigation never uses a stderr cursor.

Private per-execution artifacts are stored at:

```text
artifacts/<task-id>/executions/<execution-id>/
    prompt.json
    stdout.log
    stderr.log
    fixture-result.json
    final.json
```

Missing results remain missing; failed results are retained as evidence. The
runner syncs a final manifest under an atomic replacement after stream handling.
The manifest records observed subprocess evidence. SQLite owns final task state,
including a later cancellation that takes precedence over observed success.
A successful exit alone cannot establish a valid result.

## Cancellation and recovery

The cancellation transaction persists intent before acknowledgement. Cancellation
before spawn produces no child. If it races spawn, the runtime supervisor still
records or stops its owned Child. Cancellation after process exit can override a
success that has not yet been committed. Duplicate requests replay their original
acknowledgement; stale decisions and a second Start do not launch another process.

The runtime creates a separate process group and keeps its leader unreaped while
observing and signalling the group. TERM has a bounded grace period, followed by
KILL. Leader exit alone does not prove descendants stopped. Bounded OS process
observation checks for remaining live group members; zombies cannot modify files.
If observation or termination is uncertain, the task stays Blocked with its
cancellation intent, workspace reservation and single invocation slot retained.

Shutdown stops dispatch and terminates runtime-owned groups before draining the
database worker. Shutdown preserves a manual-recovery block; it does not request
task cancellation. After a crash or restart, unfinished launch, running and
cancelling records are fenced. The daemon records whether a stored leader is
observable, but never signals from persisted PID numbers or automatically starts
a replacement. Missing leader metadata cannot prove descendants absent. Resume
for these executions remains disabled. Result files left before a failed final
transaction remain evidence and do not authorize automatic success or replay.
If final state cannot be persisted, the dispatcher stops for that daemon run.
Its active slot and workspace reservation remain retained. Later notifications
and Cancel requests cannot retry that invocation or replace its manifest. Restart
reconciliation keeps the unfinished execution blocked for intervention.

## Current limits

One fixture invocation can be active at a time. A second Start is rejected before
provisioning while that slot is active or uncertain. This delivery does not add
configured multi-agent scheduling, retries, existing-workspace execution, provider
adapters, real approval, cleanup UI or a recovery override.

Process groups coordinate ordinary descendant trees. They do not contain
adversarial code that escapes with a new session or process group. The fixed
fixtures do not escape. Process-group supervision and a working directory are
not filesystem sandboxes; provider-native permissions belong to later adapters.
Linux process-start observations include `/proc` and boot diagnostics. macOS
records runtime ownership and a timestamp. Neither permits signalling after
restart. Tests in this environment ran on macOS; Linux remains unverified here.
