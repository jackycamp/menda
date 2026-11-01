# MVP spec consistency review

The agreed scope can support a usable first release. The main delivery problem was sequencing: the board and task form appeared late, while infrastructure phases were too broad to assign as bounded agent tasks.

This review updates [the MVP spec](/Users/jack/notes/menda/mvp-spec.md) and supplies a [16-task delivery plan](implementation-plan.md). The first checkpoint is a visible UI at task 01. The first real Todo-to-Done task is task 09. The remaining tasks complete the agreed MVP rather than add deferred scope.

Review scope: the complete specification and decisions recorded in this conversation. The repository contained only a README at review time. No application implementation or provider behaviour was tested as part of this document review.

## Findings and resolutions

| Priority | Finding | Resolution in the spec |
| --- | --- | --- |
| High | Section 18 put substantial infrastructure before usable task preparation and left most UI work until late | Replaced horizontal phases with numbered deliveries, early demo/durable UI checkpoints, and a real one-provider milestone |
| High | Section 7.4 examples omitted the verification reports required by section 7.5; implementation output also selected a redundant next action | Updated the examples and specified role outcomes, required reports, finding IDs, and daemon-owned transition selection |
| High | General failure retries could repeat edits or external side effects after a missing or malformed result | Default automatic process retries to zero. A positive limit permits only proven-safe repetitions; uncertainty blocks for reconciliation |
| High | A blocked task had no usable clarification/remediation path, while Resume was forbidden from clearing its condition | Added recorded clarification/remediation, saved continuation, and explicit guarded Resume. Failed or cancelled tasks do not restart implicitly |
| High | Changed approval snapshots returned to assessment, but there was no route to renew stale automated review without making implementation changes | Added `review_again`, required current review evidence before readiness, and charged renewed review to the same bounded loop budget |
| High | Task Lead and review invocations used coding CLIs without a clear source-mutation contract | Defined read-only Lead work, review source preservation, provider-policy enforcement, mutation checks, and blocking on unsupported policy combinations |
| High | PID files and process IDs were insufficiently distinguished from daemon/execution ownership | Required a single-daemon OS lock, startup serialization, execution/process-start identity, owned process groups, and conservative handling of uncertain launch windows |
| Medium | Reload rules could change a started task's model, permissions, or limits between steps despite its recorded execution settings | Resolve task defaults at Start. Reload affects newly started tasks, while the global dispatch limit changes without killing active attempts |
| Medium | Conversation resumption did not define which session could be reused | Scope sessions to workstream/provider/role, forbid ambient last-session selection, and start automated reviews fresh |
| Medium | Durable events had unspecified ordering scope, and reconnect could miss updates between initial snapshot and subscription | Define a global database sequence, snapshot high-water mark, replay/resnapshot behaviour, and duplicate mutation handling |
| Medium | Artifact examples used shared plan/review filenames despite preserving multiple attempts and approval evidence | Use immutable per-execution and per-snapshot artifact paths so a revision cannot overwrite its predecessors |
| Medium | The board omitted Paused in its sketch and did not map cancelling, failed, and cancelled statuses | Add Paused and explicit presentation rules, keeping cancellation distinct from successful completion |
| Medium | Permission denials, explicit intervention results, timeouts, human waiting, and missing CLI installations could be interpreted as equivalent failures | Separate valid intervention outcomes from retryable failures; validate needed capabilities on Start, not when saving Todo; timeouts apply only to agent attempts |
| Medium | Final human change requests could be treated like reviewer opinions that the Lead may dispute | Require implementation or explicit clarification of human instructions before renewed readiness |

Sections 6 to 16 contain the resulting runtime contracts. Sections 18 to 21 align delivery, tests, acceptance, and implementing-agent instructions with them. Section 22 remains a future-candidate register.

## Conservative implementation choices

The review sets explicit starter defaults where the spec previously left consequential behaviour open:

- no automatic process retries by default
- a 30-minute configurable timeout per agent invocation, with no timeout on human waiting
- a shared limit of 3 additional revision or renewed-review loops by default
- no scope-editing interface for started tasks; clarify within the objective or cancel and prepare a new task
- no source edits by planning or assessment roles, with fresh automated-review conversations

These defaults are documented in the configuration and workflow sections. They do not relax manual restart recovery, final human approval, or the preservation of user work.

## Implementation gates that remain

The spec does not prove the providers behave identically. Tasks 07 and 10 must verify installed CLI versions and official interfaces for structured output, permission combinations, session continuation, authentication, and cancellation. Record the results as capability notes, with deterministic fixtures and explicit opt-in live checks.

Tasks 06 and 12 must demonstrate process ownership and crash behaviour on macOS and Linux. If a detached or surviving process cannot be reconciled confidently, keep the workspace reserved and block. Do not infer safety from a missing PID.

Task 08 must establish the supported Git change types and retain complete review artifacts. Unsupported or unreadable changes must be reported and block approval. Rechecking a workspace cannot exclude every race with an external editor, so approval always names an immutable captured result.

No performance measurements, build results, provider tests, or platform checks are claimed by this review. Those are delivery acceptance checks, not unresolved product-design decisions.

## Scope preserved

The implementation remains one package with 2 binaries, a daemon-owned fixed workflow, a small Kitty-inspired configuration file, a Kanban board, and read-only step progress. Todo tasks stay idle until Start. Restart recovery is manual. Workspaces remain reserved through review and pauses. Human approval is tied to retained changes.

No graph engine, workflow editor, template library, autonomous backlog, Menda-run verification engine, auto-resume menu, or hosted service is required. The first real milestone may use one provider and one active agent; the complete MVP still supports both providers and configured concurrent workstreams.
