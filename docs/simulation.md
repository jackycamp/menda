# Simulated workflow

Task 04 implements `implement-review` as a fixed state machine with deterministic
in-process agents. It demonstrates workflow control; it does not perform coding
work. Real provider execution remains disabled.

## Launch

Build both binaries and select a separate private application directory:

```sh
cargo build --bins
menda_sim_dir="$(mktemp -d /tmp/menda-sim.XXXXXX)"
cargo run --bin menda -- --simulate --data-dir "$menda_sim_dir"
```

Register a disposable Git repository with a commit, then create a Todo. For example,
prepare a fixture repository before launching the UI:

```sh
mkdir "$menda_sim_dir/project"
git -C "$menda_sim_dir/project" init --quiet --initial-branch=main
git -C "$menda_sim_dir/project" -c core.hooksPath=/dev/null -c commit.gpgsign=false -c user.name=Fixture -c user.email=fixture@example.invalid commit --quiet --allow-empty -m "Simulation base"
```

Enter that repository path in the task form, or register it with `p`. The normal `menda` command supports durable preparation and same-checkout Current/New branch
preparation after Start, then stops before agent execution. See
[Start options](start-options.md). The
simulation flag requires an explicit absolute `--data-dir`. The normal `~/.menda`
directory is rejected, and existing preparation/simulation databases cannot be
opened in the other mode. There is no implicit fallback to fake agents.

For an automated terminal demonstration, run:

```sh
python3 tests/simulated_terminal.py
```

It creates all application data and its repository in a temporary directory. It
exercises creation, Start, progress, review, human feedback, revision, explicit
approval into Done, clarification, and manual Resume. It checks that a configured
provider trap executable was never invoked, source content and refs are unchanged,
and no worktree was created. Fixture setup creates an initial Git commit; the
application only reads repository metadata.

## Controls

| Key | Action |
| --- | --- |
| `n`, `e`, `Ctrl-S` | Create/edit/save an unstarted Todo as before |
| `s` on a Todo | Open the explicit Start simulation dialog |
| Tab / Shift-Tab in Start | Select a deterministic scenario |
| Enter in Start | Authorize that simulated run |
| Enter on a card | Open details and fetch attempt history |
| `r` on Needs review | Inspect simulated review and verification gaps |
| `f` on Needs review | Write a human change request; Ctrl-S submits it |
| `a` on Needs review | Open approval for the displayed simulated review token |
| Enter in approval | Approve that simulation and move it to Done |
| `f` on a clarification block | Record a response; Ctrl-S submits it |
| `s` on a recoverable block | Explicitly Resume after responding |
| `h` in details/review | Refresh chronological attempt history |
| Esc | Return to the board or dismiss an unsubmitted dialog |

The board, dialogs, details, reviews, artifacts, and session identifiers identify
simulation. Every verification check is reported as not run, with its reason and
gaps. No source code, real diff, native session, or Git snapshot is produced.
Simulation approval is not an approval of real code and does not implement task 08.

The workflow runs Plan → Implement → Review → Assess → Human approval → Completion.
It never marks a task Done automatically. A human change request returns to Assess
with the feedback recorded, then revisits implementation and fresh review. Every
visit is a distinct attempt. The progress list describes the latest pass; earlier
attempts and artifacts remain historical evidence.

## Scenarios

- Happy path reaches human review and waits for approval.
- Needs clarification blocks during planning. Record an answer, then Resume.
- Reviewer requests revision produces a finding in the first pass, then a fresh
  review after one bounded revision.
- Missing verification omits the required implementation verification report and
  blocks as invalid output. Successful process metadata cannot substitute for it.
- Revision budget exhausted keeps requesting revisions until the configured
  `max_review_iterations` limit is reached, then blocks.
- Safe process retry simulates a failure proven to occur before agent work. Set
  `max_process_retries 1` to see a retry; the default zero blocks instead.

The simulated dispatcher runs one invocation at a time. Configured production
concurrency, real process supervision/timeouts, pause/cancel, and real-provider
adapters belong to later tasks. Normal checkout preparation and the explicit managed fixture harness have their
own ownership paths; simulation does not create or reserve workspaces. Results are typed
planning, implementation, review, assessment, and intervention contracts. Invalid
step results, stale approvals, unknown findings, missing reports, invalid actions,
revision exhaustion, and unresolved human feedback cannot bypass the human gate.

## Persistence and interruption

Start resolves role/model/effort, base branch, workspace, retry, and iteration
settings and records them in the workflow. Later config edits/restarts do not alter
that started task's effective settings. Each invocation records a simulated session
ID, step, pass, per-step visit number, start/end timestamp, and result. Native
provider IDs will be added by the real adapters; the `sim-*` IDs cannot be passed
to `codex resume` or `claude --resume`.

With `resume_sessions yes`, planning and assessment reuse a simulated Lead identity,
and implementation revisions reuse their implementation identity. Reviews always
use fresh identities. With reuse disabled, every invocation has a fresh simulated
identity. Each workstream owns its own identities.

Completed fake results are written under private immutable paths:

```text
artifacts/<task-id>/executions/<attempt-id>/result.json
```

The database owns authoritative workflow state, counters, continuation, and attempt
history. State changes and durable events are atomic. Client reconnects replay
those events, and delayed mutation responses cannot overwrite newer revisions.

On daemon restart, queued/running simulations are fenced as Blocked. Unfinished
attempts are recorded as interrupted. Nothing automatically restarts: inspect the
block and explicitly Resume. Human review, clarification responses, feedback,
counters, historical artifacts, and completed records survive restart. Invalid
results and exhausted budgets cannot be cleared blindly with Resume. This limited
simulation continuation is not recovery for real or uncertain agent processes.
