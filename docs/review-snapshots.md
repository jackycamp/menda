# Retained review snapshots

A review snapshot names one retained source state. It keeps the starting commit,
current HEAD and branch, index versions, working files and non-ignored untracked
files separately. The index remains independent even when staged content differs
from both the starting commit and the working file.

Before the first provider invocation, Menda retains the complete supported initial
state. This includes staged, unstaged and untracked bytes. Review shows original
changes separately from task changes. Legacy preparation records with hashes alone
do not become running tasks automatically. Before each invocation, Menda compares
the source with the last accepted stopped state. An unexpected edit blocks the
next invocation and retains ownership.

Snapshots include regular text and binary files, executable modes, deletions,
symlink target bytes and empty new files. A rename can appear as deletion/addition.
Tracked files remain included despite ignore rules. Capturing a symlink reads its
target text, never its target file. Directory-relative file reads refuse symlinks
in parent components. Git enumeration and blob reads do not write source objects,
refresh the index, run hooks, or use external diff/text conversion.

Current limits are 512 paths, 1 MiB per retained version, 16 MiB of distinct content
and 1 MiB of source metadata. Unsupported modes, submodules, an unmerged index,
non-UTF-8 paths, unreadable/special files and over-limit content fail visibly.
Two complete capture passes must agree; an observed concurrent edit blocks capture.
External editors can still change files after a check.

Private artifacts use unique directories and exclusive file creation. Blob bytes
have SHA-256 digests. Files and directories are synced before a database reference
can be published. A partial artifact failure creates no pending review. Historical
metadata is immutable; approval decisions change a separate state/decision record.

Fresh provider review receives read-only initial and current snapshot references,
including manifests and retained blob directories. A shared version comparison
identifies task changes independently for HEAD, index, working and untracked
files. Original untracked bytes remain available when the task overwrites them;
Git does not need to contain those original bytes. The bounded handoff excludes
the implementation conversation.

The retained review includes the requirements, implementation summary and
verification, reviewer findings and gaps, evidence references, disputes and the
Lead's rationale. It shows original staged/working/untracked versions followed by
task changes. Staged-only content remains visible when the combined working diff
is empty. Binary content remains in the snapshot; the text view identifies its
version and size. Review text is bounded to 64 MiB and read in pages of at most
16 KiB. Report and blob reads verify retained digests independently of later edits
to the source checkout.

Approval names the pending snapshot and expected task revision. Production wiring
also checks stopped execution ownership and the retained checkout/branch identity,
then revalidates HEAD, index and source contents. Completion and reservation release
share the decision transaction. A stale ID, changed source or uncertain process
cannot produce Done. Invalidated and approved snapshots remain inspectable. Menda
does not create a commit, merge changes, or restore source files during approval.
