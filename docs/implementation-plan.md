# MVP delivery plan

Build a usable UI first. Then prove one task moving from Todo to Done through the real daemon, a managed Git worktree, real agents, and human approval.

The product requirements are in [the MVP spec](/Users/jack/notes/menda/mvp-spec.md). This plan defines delivery order, not additional product scope. Read the relevant spec sections before each task. The [consistency review](spec-consistency-review.md) explains the clarifications made before this breakdown.

## Milestones

| Milestone | Tasks complete | What the user can do |
| --- | --- | --- |
| Visible UI | 01 | Open the board, create a demo Todo, inspect progress and details |
| Durable task preparation | 03 | Save real Todo tasks through the daemon and reopen them later |
| Simulated workflow | 04 | Exercise the full interaction loop without model access |
| First real task | 09 | Start a small task, inspect real changes, approve a retained snapshot, and see Done |
| Both providers | 10 | Use Claude Code or Codex for each configured role |
| Complete MVP | 16 | Use all agreed controls, recovery, workspace modes, and concurrency on macOS and Linux |

The first real-task milestone deliberately uses a managed worktree, one active agent, and one installed provider for all roles. It is an intermediate milestone. Both providers, existing workspaces, configured concurrency, and the remaining acceptance criteria are still required for the MVP.

## How to assign work to an agent

Assign one numbered task at a time. Each task must leave the project building and preserve the preceding demonstrations. Add only modules needed by the task; the proposed source tree is not a scaffolding checklist.

Each handoff should identify the task ID, dependencies, relevant spec sections, deliverables, acceptance checks, and exclusions below. The implementing agent should report changed files, commands run, results, and unresolved limitations. Do not mark a task complete while its acceptance checks fail.

For Rust changes, run formatting, applicable Clippy checks, and focused tests. Run the whole existing test suite when shared runtime behaviour changes. Add tests for meaningful state, I/O, or failure behaviour rather than mirroring private implementation details. Real-provider tests are explicit opt-in checks; deterministic tests use fixtures and fake processes.

Use a test-owned application directory for demonstrations and tests. Never run test orchestration against the user's normal Menda database or development checkout. Demo and fake-agent modes must be visibly labelled and explicitly selected. They must not become an implicit fallback for failed production providers.

## 01 Build the visible TUI

Depends on: none. Spec: sections 6, 10, 12, and 17.

Deliver:

- one Cargo package, a shared library, and thin `menda` and `mendad` entrypoints
- `menda --demo` with an explicit in-memory fixture source
- a keyboard-driven board, selectable cards, a task form, a detail screen, and a read-only progress list
- sensible rendering for empty states and narrow terminals, plus reliable terminal restoration on exit

Accept when: `cargo run --bin menda -- --demo` opens the UI. A user can save and edit a demo Todo, inspect a seeded running task and review screen, and quit. The UI clearly says Demo and launches no agents or Git operations.

Verify: smoke-test the terminal interaction and test task-form validation or navigation where it protects actual behaviour. The production entrypoint must not silently treat demo data as real state.

Exclude: database schema breadth, production process execution, graph editing, and visual polish beyond a readable interface.

## 02 Add a persistent daemon and IPC foundation

Depends on: 01. Spec: sections 2, 4, 6, 13, and 14.

Deliver:

- private application directories, bundled SQLite, an initial migration, projects, and Todo records
- single-daemon ownership, socket readiness, automatic startup, and versioned request/response messages
- create, edit, list, and get operations for Todo tasks, with atomic events and stable request identifiers
- an initial state snapshot, ordered updates, and a reconnect path using a consistent event cursor

Accept when: a client creates a Todo through IPC, disconnects, reconnects, and reads the same record. Racing client startup produces one authoritative daemon. Restart does not dispatch anything.

Verify: database reopening, atomic state and event writes, duplicate mutation requests, incompatible protocol versions, and concurrent daemon startup. Keep blocking SQLite work off the async event loop.

Exclude: real agent launches and recovery that tries to reconstruct uncertain agent work.

## 03 Connect the board to durable Todo tasks

Depends on: 02. Spec: sections 5, 6, 10, 11.3, and 12.

Deliver:

- the small configuration parser, documented defaults, and validation with file and line errors
- project registration by repository path and resolution of the initial base-branch choice
- production task creation and editing through daemon operations, using role and workspace defaults
- real board updates and reconnection without losing saved Todo tasks

Accept when: launch `menda`, register a temporary Git project, save a title and objective, close the UI, and reopen it. The task remains in Todo. No agent, branch, or worktree has been created.

Verify: quoted paths, invalid directives, unavailable defaults, and saving tasks before providers are authenticated. Validate execution readiness on Start, not on saving a draft.

The parser and generated example must agree on `max_process_retries`, `step_timeout_seconds`, and per-task unattended opt-in. Completing later configuration UI is not permission to use unbounded execution in the early real-provider milestone.

Exclude: provider-authentication flows and requiring users to define workflow steps.

## 04 Prove the workflow with deterministic fake agents

Depends on: 03. Spec: sections 6 to 10, 13, and 19.2.

Deliver:

- the explicit workflow state machine and typed planning, implementation, review, and assessment outcomes
- separate execution attempts, persisted continuation state, retry counters, and review-loop counters
- an explicitly selected test daemon configuration using fake agents and test-owned artifacts
- a UI demonstration of Start, running progress, review feedback, approval, and completion using labelled simulated results

Accept when: in test mode, a Todo reaches simulated human review, receives requested changes, completes a revision, and reaches Done only after explicit approval. Another scenario requests clarification and waits for a human response.

Verify: invalid actions, missing verification reports, revision exhaustion, duplicate Start, and no automatic completion. Simulated approval is not a substitute for real snapshot validation in task 08.

Exclude: a generic graph engine and any production path that marks fake output as real work.

## 05 Provision managed worktrees and reserve workspaces

Depends on: 04. Spec: sections 11, 13, and 15.

Deliver:

- resolving a base commit, generating a task branch, and creating a worktree only after Start
- stable repository/workspace identity and durable ownership
- recorded provisioning intent and reconciliation for interrupted Git operations
- retention of ownership through review, pause, and blocked states, without occupying an agent slot while idle

Accept when: Start creates one isolated worktree from the selected commit. Repeating Start does not create another. Changes in a dirty source checkout remain untouched and are not copied into the task workspace.

Verify: temporary-repository tests for creation, path aliases, ownership conflicts, dirty source preservation, and interrupted provisioning. Reconcile known owned resources; block ambiguous resources rather than deleting them.

Exclude: existing-workspace execution and worktree cleanup UI.

## 06 Build supervised subprocess execution

Depends on: 05. Spec: sections 7.3, 13 to 16.

Deliver:

- a shared runner with explicit argument vectors, working directory, prompt input, and streamed stdout/stderr
- durable launch intent, execution identity, process ownership metadata, and result artifacts
- bounded output handling, a timeout, Cancel, and conservative handling of partial or invalid output
- startup fencing: unfinished executions never spawn replacements automatically, and uncertain ownership blocks Resume

Accept when: a test executable writes a file and streams output while the UI remains responsive. Closing the TUI leaves execution running. Cancel stops the owned process tree and preserves the file and logs.

Verify: a process that spawns a child, cancellation during launch, late output after cancellation, timeout, malformed output, and restart during execution. A partial task is not automatically retried.

Exclude: provider-specific command construction and automatic recovery execution. Do not enable real providers before these safety controls work.

## 07 Implement the first provider adapter

Depends on: 06. Spec: sections 5 to 8 and 16.

Implement Codex first unless local availability makes Claude Code the practical first provider. Record any change in order; task 10 still supplies the other adapter.

Deliver:

- a capability note based on installed CLI help and official provider documentation, including tested version and unsupported combinations
- new sessions, explicit session IDs, continuation, structured outcomes, and provider-native permissions
- role-aware requests for planning, implementation, review, and assessment, with fresh review context
- command and event fixtures covering actual provider envelopes separately from Menda's result contracts

Accept when: an opt-in test executes a small task in a disposable worktree and persists a validated result and session ID. Authentication, invalid settings, or unsupported policy combinations yield an actionable failure without a permissive fallback.

Verify: fixtures for missing final output, provider errors with successful process exits, absent verification reports, and permission denial. Resuming a session must reapply the intended working directory and policy.

Exclude: direct model APIs, providers impersonating each other, and needing both CLIs installed to use this intermediate milestone.

## 08 Capture review snapshots and validate approval

Depends on: 05 and 06. Spec: sections 11.7, 12.5, and 13.

Deliver:

- retained snapshot artifacts and metadata relative to the task's starting commit
- capture of committed, staged, unstaged, new, binary, mode, deletion, and symlink changes within the supported Git scope
- an approval operation naming a pending snapshot ID, with workspace revalidation and atomic completion
- a basic review screen for retained diffs, new files, verification gaps, findings, and the Lead's readiness rationale

Accept when: a user can approve a stable snapshot, and can still inspect it after later workspace edits. Editing or staging changes before approval rejects the old snapshot. Unreadable or unsupported changes block approval rather than disappear from the review.

Verify: temporary-repository capture cases, changed HEAD/index/content, stale approvals from a second client, and artifact-write failure. Do not follow captured symlinks outside the workspace.

Exclude: automatic commits or merges. Before task 11 completes, stale approval may safely block rather than automatically continue, but it must never complete the task.

## 09 Deliver the first real Todo-to-Done task

Depends on: 07 and 08. Spec: sections 6 to 16.

Deliver:

- production wiring of the UI, daemon, managed workspace, state machine, runner, provider, and snapshot review
- explicit unattended-execution consent at Start and resolved provider choices for each role
- visible running steps, execution history, streamed logs, and final approval
- one provider configured for all roles and a temporary limit of one active agent

Accept when: through the TUI, create a Todo in a disposable project with the objective “Add a greeting function and a test.” Start it, observe Plan, Implement, Review, and Assess, inspect its real diff and verification report, approve the displayed snapshot, and see Done. Confirm the branch and changes remain for manual integration.

Verify: repeat with the TUI closed during execution and reconnect before approval. Rejecting an approval or losing provider authentication must not produce Done. No manual database edits or terminal handoffs are permitted in the demonstration.

Exclude: declaring the MVP complete. This is the first usable end-to-end milestone; remaining tasks are required to finish the agreed product.

## 10 Add the second provider

Depends on: 09. Spec: sections 5 to 8, 16, and 19.5.

Deliver:

- the other adapter using the existing runner and role contracts
- fixtures and a capability note for its installed CLI version
- role selection that supports either provider alone and mixed-provider workstreams

Accept when: complete a task using the second provider for every role, then demonstrate one mixed-provider implementation/review workflow. Missing an unused provider does not block saving or running a supported workflow.

Verify: opt-in new-session and continuation checks, structured result handling, permissions, and cancellation for both providers. Keep provider-specific behaviour inside adapters.

Exclude: rewriting the workflow engine around provider-specific events.

## 11 Complete revisions and blocked-task resolution

Depends on: 10. Spec: sections 6.5, 8, 9, 11.7, and 12.5.

Deliver:

- focused revision instructions, accepted and disputed findings, and human feedback
- a block reason, requested information, recorded response, and explicit Resume after resolution
- fresh-review routing after approval invalidation, with previous evidence clearly marked as historical
- shared loop-budget enforcement across revisions and renewed reviews

Accept when: an actual task can complete one requested revision without a manual session handoff. A fake scenario proves reviewer pushback, clarification, changed-code re-review, and iteration exhaustion deterministically.

Verify: human change requests cannot be silently dismissed, counters survive retries/restarts, and a Lead cannot mark changed code ready using stale review evidence. Reopening a snapshot does not grant execution permission after restart.

Exclude: autonomous backlog dispatch, graph changes, or a button that blindly clears any block.

## 12 Complete pause and manual recovery

Depends on: 11. Spec: sections 14.5, 14.6, and 15.

Deliver:

- Pause at the next step boundary, saved continuation, and Resume through scheduler guards
- reconciliation of results written before a crash and of surviving or uncertain processes
- manual recovery indicators for queued/running tasks after crash or clean restart
- durable cancellation reconciliation and a new Todo copied from a cancelled objective

Accept when: pause an active task, let its current step finish, and observe no further invocation. Restart the daemon; no new work runs until explicit Resume. Cancelled tasks remain final and preserve their workspace.

Verify: a crash before spawn, after spawn, after result write, and before the state transaction; a surviving child; pending pause; pending cancellation; and a saved human-review checkpoint. Block ambiguity instead of guessing.

Exclude: auto-resume settings and a startup recovery-choice menu.

## 13 Add existing workspaces and configured concurrency

Depends on: 12. Spec: sections 11 and 14.4.

Deliver:

- existing-checkout selection, clean-start validation, and a second check before first dispatch
- stable ownership across path aliases and across daemon restarts
- the configured global agent limit, fair scheduling, and accurate queued activity
- process-slot accounting that includes Lead calls and excludes idle workspace reservations

Accept when: two tasks run in separate workspaces when capacity allows. Tasks sharing a workspace cannot overlap, including while the owner waits for human review. A dirty existing workspace rejects Start and leaves its task in Todo.

Verify: a workspace becoming dirty while queued, limit reduction during execution, queued-task pause/cancellation, and no starvation during review loops. Resuming an existing task preserves its own dirty changes.

Exclude: parallel steps inside one workstream and cross-task dependency scheduling.

## 14 Finish configuration and daily-use controls

Depends on: 13. Spec: sections 5, 10, 12, and 14.

Deliver:

- `config edit`, `get`, and explicit reload using the existing parser and safe application rules
- role/model overrides, timeouts, limits, workspace choices, and explicit unattended consent presented clearly in task creation
- configurable keybindings, basic mouse support, filtering, completed-task inspection, and truthful activity fallbacks
- responsive scrolling of logs and retained review artifacts without loading entire files into memory

Accept when: configure roles and keybindings, create a task with overrides, reload UI settings, and verify an active attempt's recorded settings do not change. Unsupported directives preserve the prior configuration.

Verify: invalid reload, conflicting keybindings, a slow/reconnecting client, large logs, and a narrow terminal. Update help and the generated default configuration.

Exclude: includes, file watchers, `config set`, graph controls, and desktop notifications.

## 15 Add safe retention and managed-worktree cleanup

Depends on: 14. Spec: sections 4, 11.6, 13, and 15.

Deliver:

- immutable per-attempt artifact paths and retention that preserves approved review artifacts
- explicit cleanup for completed Menda-managed worktrees, with ownership and dirty-state checks
- actionable errors for log/artifact storage failure and documented data locations

Accept when: cleanup requires confirmation, refuses to discard dirty work, and never removes an existing user-managed workspace. Old attempts and approved snapshots remain inspectable under the documented retention policy.

Verify: interrupted cleanup, storage failure, a running/uncertain descendant, and attempts to clean an unowned path. Retention must not make a stored approval point at deleted review data.

Exclude: automatic destructive cleanup, branch deletion by default, and deleting historical task data without an explicit operation.

## 16 Verify the complete MVP on both platforms

Depends on: 15. Spec: sections 19 and 20.

Deliver:

- a macOS/Linux CI matrix for build, formatting, Clippy, and deterministic tests
- opt-in provider integration commands and an updated capability record
- installation and usage instructions covering both binaries, configuration, authentication prerequisites, and manual integration
- a traceable check of every section 20 acceptance item, with evidence and any unfulfilled items left open

Accept when: a clean installation completes the task 09 demonstration on supported platforms, both provider adapters pass their opt-in checks where credentials are available, and all deterministic acceptance paths pass. Show a revision, manual restart recovery, and cancellation without losing user changes.

Verify: run the whole suite and document exactly which real-provider checks were run, skipped, or unavailable. A compiled binary or fake workflow alone does not establish provider integration or MVP completion.

Exclude: beginning deferred features to compensate for an unmet core requirement.

## Suggested first assignment

Give the implementing agent task 01 only. The requested result is a working, labelled demo board and task form that you can open and inspect. Review that experience before assigning task 02. The next product checkpoint is durable Todo preparation at task 03, followed by the first real end-to-end task at task 09.
