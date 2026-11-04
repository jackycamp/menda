# Start in the selected checkout

Normal Start defaults to Current branch. New branch creates and switches to a
new branch at the same current HEAD, in the same checkout. Worktree is visible
as Coming soon and cannot be selected or submitted. No coding agent runs yet;
successful preparation stops as Blocked with a clear execution-unavailable reason.

This product correction supersedes the earlier managed-worktree default and
clean-checkout requirement in the original delivery notes. Existing managed
records remain readable and reserved. The explicit fixture harness still uses
managed worktrees for disposable subprocess tests. Simulation still changes no
Git files, refs or worktrees.

## Try both choices in disposable storage

Build both binaries, create a temporary repository, and launch the normal UI:

```sh
cargo build --bins
menda_start_dir="$(mktemp -d /tmp/menda-start.XXXXXX)"
mkdir "$menda_start_dir/project"
git -C "$menda_start_dir/project" init --quiet --initial-branch=main
git -C "$menda_start_dir/project" -c core.hooksPath=/dev/null -c commit.gpgsign=false -c user.name=Fixture -c user.email=fixture@example.invalid commit --quiet --allow-empty -m "Checkout base"
printf 'Pre-existing untracked work\n' > "$menda_start_dir/project/notes.txt"
printf 'Project path: %s\n' "$menda_start_dir/project"
cargo run --bin menda -- --data-dir "$menda_start_dir/data"
```

Press `n`, enter the printed repository path, title and objective, then save with
`Ctrl-S`. The normal form has no base-branch field. Save acquires no ownership
and performs no branch or worktree operation.

Press `s` to open Start options. The dialog shows the actual checkout, current
branch, HEAD and pre-existing change summary. Current branch is selected by
default. Tab or an arrow selects New branch; type its new name. These keys skip
the disabled Worktree option. Enter prepares the selected checkout. Esc leaves
the task unchanged.

Current branch does not change Git refs, HEAD, the index or working files. New
branch uses `git switch --no-track -c` at the captured current commit. It never
switches to an existing branch or a different tree. Invalid names, existing
branches, ref-prefix conflicts and stale task revisions fail before branch
mutation. Detached HEAD and unborn repositories cannot Start; select a named
branch with a commit first.

Legacy `default_workspace_mode`, `worktree_directory`, `default_base_branch` and
saved Todo base overrides cannot silently select a normal worktree or branch
from `main`. Normal Start always uses the checkout's current HEAD. Existing
configuration files are retained.

## Keep and identify pre-existing changes

Staged, unstaged and untracked changes are allowed. Both choices keep those
changes in the selected checkout. Menda never stashes, resets, cleans or commits
them. Initial status, staged and unstaged binary patches, and untracked file
fingerprints are retained under private application storage:

```text
artifacts/<task-id>/pre-existing/<operation-token>/
    status.z
    staged.patch
    unstaged.patch
    untracked-hashes.json
```

Details label these as changes present before the task. They are initial evidence,
not task output or a review snapshot. Untracked original contents are not copied;
the manifest records names, file/link types, byte lengths and Git blob hashes.
Symlink fingerprints hash the link target text without reading its target.
Future execution must respect this baseline rather than silently attribute the
original changes to an agent.

Evidence is bounded: status is at most 64 KiB, each tracked patch at most 1 MiB,
and there are at most 256 untracked files. Each untracked file is limited to
1 MiB and their combined bytes to 8 MiB. Unsupported or unreadable evidence,
non-UTF-8 untracked paths, or an exceeded limit rejects Start before any branch
mutation. Capturing initial evidence does not implement full review snapshots.

## Ownership and cancellation

A started task reserves the actual checkout. Canonical paths, filesystem identity
and the checkout's own Git directory prevent aliases from acquiring another
owner. Separate linked checkouts have separate identities. A reservation does
not occupy an execution slot. It remains while the task is Blocked or awaiting
manual intervention.

Once preparation has durably completed, press `c` and Enter to Cancel the task
and release its reservation. This control applies only when no workflow, attempt
or execution has ever launched. It changes no Git refs, HEAD, files or retained
evidence. A later task can reserve the checkout. Repeated Cancel cannot release
a later owner's reservation. A later external checkout mismatch may block the
observation, but it does not erase the durable completion proof; this safe Cancel
can still release the reservation.

New branch intent, ownership, frozen settings and pinned HEAD are committed
before Git runs. Successful native completion and preservation checks must commit
before cancellation can release ownership. A crash before that final transaction
leaves an uncertain intent, even if the branch name and HEAD happen to match.
Restart and request replay never adopt, switch, retry or delete that branch.
They retain a Blocked task and its reservation for manual intervention. Cancel
cannot turn matching names into completion proof.

Prepared records retain the original starting commit and initial evidence after
restart. A changed branch, HEAD or checkout identity blocks reconciliation
without changing files. Cancelled tasks stay Cancelled. Existing managed records
keep their original ownership and reconciliation rules.

## Upgrade and validation

IPC version 6 prevents the new UI from authorizing an old daemon's worktree Start
behaviour. Build both binaries and restart the old daemon before using the new
Start dialog. A mismatched daemon produces an error; the client does not start a
second writer. The [IPC guide](ipc.md) explains safe daemon shutdown and restart.
Tests use only disposable repositories and isolated application directories.

```sh
python3 tests/managed_terminal.py
python3 tests/checkout_terminal.py
python3 tests/fixture_terminal.py
```

The compatibility smoke command checks default Current branch. The new checkout
smoke checks New branch, disabled Worktree, dirty preservation, initial evidence,
restart and guarded cancellation. The fixture smoke retains managed-worktree
and subprocess-supervision coverage. Real providers, real execution and cleanup
UI remain outside this correction.
