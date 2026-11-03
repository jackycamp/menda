# Managed workspaces

Task 05 adds managed Git worktrees after explicit Start. It does not launch agents.
The task stops as Blocked with the reason ‘Workspace ready; real execution is not
implemented’. Simulation keeps its separate, read-only Git contract.

## Try a disposable project

Build both binaries and create an isolated project and application directory:

```sh
cargo build --bins
menda_task05_dir="$(mktemp -d /tmp/menda-task05.XXXXXX)"
mkdir "$menda_task05_dir/project"
git -C "$menda_task05_dir/project" init --quiet --initial-branch=main
git -C "$menda_task05_dir/project" -c core.hooksPath=/dev/null -c commit.gpgsign=false -c user.name=Fixture -c user.email=fixture@example.invalid commit --quiet --allow-empty -m "Managed workspace base"
printf 'Source-only changes\n' > "$menda_task05_dir/project/notes.txt"
printf 'Project path: %s\n' "$menda_task05_dir/project"
cargo run --bin menda -- --data-dir "$menda_task05_dir/data"
```

Press `n`. Enter the printed project path, a title and an objective. Save with
`Ctrl-S`. The Todo has no branch, worktree or reservation. Press `s` to inspect
the Start confirmation. `Esc` keeps the Todo unchanged. `Enter` authorizes Git
provisioning. Open the resulting Blocked task with `Enter` to inspect its path,
branch, starting commit and ownership.

The source-only `notes.txt` stays in the source checkout. The task worktree starts
from the selected commit and does not contain that untracked file. Staged and
unstaged source changes also stay untouched. Menda does not stash, commit, reset,
clean, merge or rebase the source.

Run the automated acceptance demonstration with:

```sh
python3 tests/managed_terminal.py
```

The test uses temporary repositories, application storage and provider traps.
It checks confirmation, creation, repeated Start, dirty source preservation,
restart reconciliation, retained workspace edits and absence of agent execution.

## Start and ownership

Normal `start` uses the existing IPC operation with a task ID and its inspected
revision. The default `happy` scenario field has no simulation effect in normal
mode. Other scenario values require `--simulate`.

Start resolves configuration and the saved base choice again, then stores the
selected branch and immutable commit. The persisted effective settings remain
fixed if configuration or the selected base branch changes later. Existing
workspace mode is rejected before acquiring a reservation.

Menda records provisioning intent, the request identity, ownership reservation
and a durable event before changing Git. It creates a branch named
`menda/<task-id>` and a worktree at:

```text
<worktree_directory>/<project-id>/<task-id>/workspace
```

The private task directory also contains an ownership receipt. Git records a
separate ownership ref and a worktree lock with an operation token. These are
retained with the worktree. Repository identity uses the canonical Git common
directory and its filesystem identity. Symlinks and linked checkouts therefore
identify the same repository. Destination aliases resolve before reservation.
A destination inside an existing checkout or Git metadata is rejected.

A retry with the same successful request returns its original acknowledgement.
A retry after interrupted provisioning reads the recorded intent and current
state. It does not run Git again. Another Start request for a started task is
rejected. No retry creates a second branch or worktree, or resets workspace edits.

Workspace reservations are durable and independent of agent slots. This delivery
has no release control. A Blocked task retains ownership and cannot be edited,
deleted as an unstarted Todo, resumed into real execution or approved.

## Interrupted provisioning

Startup inspects managed records without changing Git. Recovery verifies the
receipt, token ref, lock reason, registered Git directory, repository identity,
branch and starting commit. A previously recorded native workspace identity must
also match. A separate completion receipt records the token and observed native
identities after Git exits successfully and ownership checks pass. Menda syncs
that receipt and its parent directory before finalizing SQLite. A complete,
proven worktree with this receipt can be reconciled if the final SQLite transaction
fails. Missing completion evidence blocks even if Git metadata already exists;
Git creates that metadata before it finishes checkout.

Missing resources, partial creation and conflicting ownership evidence remain
Blocked. Matching names alone do not prove ownership. Recovery never creates
missing pieces, adopts uncertain resources or deletes files, refs or worktrees.
It retains the original intent, commit, settings and reservation. Inspect the
reported reason and repository before any manual intervention. There is no
cleanup or provisioning retry interface in task 05.

Uncommitted workspace edits survive replays and restart. A changed branch, HEAD,
registration, lock or filesystem identity blocks reconciliation. Ownership
coordinates Menda tasks; it cannot exclude external editors.

Real process supervision, provider execution, real review snapshots, existing
workspace execution, pause and cancellation controls, and cleanup remain later
deliveries. `--simulate` still creates no task branch, worktree or reservation.
