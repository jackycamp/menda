# Managed worktrees and legacy records

Normal Start now offers Current branch and New branch in the same checkout.
Worktree is visible as Coming soon and is disabled. See [Start options](start-options.md)
for the supported normal flow, dirty-change policy and cancellation controls.
This correction supersedes the previous normal managed-worktree default.

Existing managed records remain unchanged. Their starting commit, frozen settings,
ownership receipts, branch/token refs, worktree locks and completion evidence are
retained. Startup inspects those resources read-only. Matching names alone never
establish ownership; incomplete or conflicting proof remains Blocked. The change
does not adopt, reset, delete or convert a legacy managed workspace.

Retained native checkout and Git-directory identities also reserve those resources.
Startup fills missing reservation keys from committed ownership proof before it
accepts requests. A later path or branch change does not release those keys.
Conflicting native claims stop startup without replacing or releasing either owner.
An interrupted operation without committed native proof still excludes another
owner when its native worktree lock matches the retained reservation token.
This lock check excludes a second owner; it does not adopt the resource.

The explicit `--fixture-execution` mode still provisions managed worktrees as a
technical harness in isolated application storage. It explicitly chooses that
mode rather than relying on normal Start defaults. See [fixture execution](fixture-execution.md)
for disposable commands, supervised subprocesses and its existing Cancel rules.
The normal UI cannot enable this harness by selecting Worktree.

Technical managed resources retain the same layout:

```text
<worktree_directory>/<project-id>/<task-id>/workspace
```

Provisioning commits intent before native Git writes. Exclusive private receipts,
atomic branch/token-ref creation, a worktree lock reason, repository/native
identities and a synced checkout-completion receipt establish proof. Recovery
requires that proof; it never creates missing pieces or adopts uncertain resources.
A partial operation with no committed result stays fenced without automatic retry.

Normal `start` no longer calls this managed provisioning path. A cached request
from an older completed managed Start may return its historical acknowledgement;
it does not create another resource. Explicit simulation still creates no branch,
worktree or workspace reservation.
