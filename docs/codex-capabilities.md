# Codex CLI support

The adapter uses the installed Codex CLI and its existing authentication. It does
not send requests directly to a model API or read or copy authentication files.
The tested CLI version is `codex-cli 0.166.0` on macOS. Other versions fail the
capability check until their command and event contracts are verified. A missing
unused Claude installation does not prevent an all-Codex task.

Commands use argument vectors and a piped prompt. Every invocation records its
command, working directory, schema, prompt, policy and CLI version in private
artifacts. Planning, assessment and review use `read-only`; implementation uses
`workspace-write`. Approval policy is always `never`. Read-only roles can report
checks that their policy prevents as verification gaps. They receive no extra
writable directory to save a result. The CLI writes its final result to private
application storage outside the project; the live probe verified this behavior.

The command uses top-level `--no-daemon` to keep the invocation attached to its
owned process. It ignores user configuration while retaining native
authentication. Per-invocation feature flags disable hooks, apps, plugins and
multi-agent work. Native execpolicy rules remain enabled. No command uses
`--last`, `--all`, automatic approval, full-access sandboxing or permission bypass.
Project instructions and native rules still apply within the declared sandbox.
Applicable project-root-to-cwd `.codex/config.toml` layers are rejected before
execution, without reading their contents. User configuration is not a claim of
complete isolation: managed system/cloud policy may further constrain capability. Managed MCP
integrations are outside the tested configuration scope; this is not a claim
that all external tool configurations are hermetic.
The adapter does not assume an empty MCP configuration table disables servers.

New conversations must return a valid native `thread.started` identity. An exact
session can be reused only for the same task, compatible role, configured agent,
model/effort, directory identity and policy. Lead planning and assessment can share
their read-only session. Implementation revisions can reuse their implementation
session. Every automated review starts a fresh conversation and gets a selected
handoff rather than the implementation conversation. Attempts remain distinct.
Native errors, missing final output, malformed/oversized events, schema violations,
contradictory output or an unexpected resume identity fail without fallback.

The runner retains bounded stdout/stderr logs, waits for stopped processes, and
then validates native JSONL and the role result separately. A zero exit code is
not a successful result. The final file must match the final native agent message.
Role results are bounded to 32 KiB. Role schemas require verification reports for implementation and review. Reports
can reference retained `stdout.log` or `stderr.log`; they do not turn unknown or
skipped checks into passing checks. Workflow guards validate findings and the
current review identity again before advancing.

## Cancellation and native tools

Codex shell tools can use process groups separate from the CLI group. A live test
found that sending TERM directly to the CLI group left an ordinary Python command
and its child running. The native runner therefore first sends SIGINT to its
runtime-owned group and allows a bounded two-second graceful stop. It then sends TERM, allows another 300 ms, and uses
KILL within the bounded stop window. The actual native test verified
that graceful interruption stopped the foreground Python command and its child
and that their files stopped changing.

Runtime descendant observations strengthen stop proof for separate native tool
groups. These observations never authorize signals to recorded PIDs. The owned,
unreaped CLI child anchors group signalling. An observed survivor, lost
observation or unproven termination keeps `stopped=false`, ownership and capacity.
Restart never signals a saved PID or launches a replacement. A deterministic test
covers a surviving separate-group child with closed pipes, which must not be
mistaken for a stopped invocation. Deliberate process escape is outside ordinary
provider operation; no recovery override is supplied here.

## Evidence and commands

The early capability probe used a disposable repository and native authentication.
A new workspace-write invocation created `probe.txt`. An exact-session resume
reapplied read-only policy and `never` approval, read that file, and attempted one
`touch denied.txt`; the sandbox denied the write. Only that new session's effective
turn metadata was inspected. It confirmed the requested cwd, policies, approval
and the provider-selected model `gpt-6.1-sol`.

Final probe artifacts are at `/tmp/menda-codex-probe-a_reep1y/artifacts/`, including
`effective-policy.json`, new/resume JSONL and final schema results. These are test
evidence paths, not required installation files. The probe command is retained in
`/tmp/menda-codex-capability-probe.py`.

Opt-in native adapter acceptance:

```sh
MENDA_CODEX_LIVE=1 cargo test adapters::codex::tests::live_ -- --ignored --test-threads=1 --nocapture
```

The two tests use disposable Git worktrees and private application directories.
One verifies new/exact-resume sessions and retained validated results. The other
runs and cancels an actual Codex shell command and its child. Without the explicit
opt-in, these live tests are ignored, not counted as passed. Command/event unit
fixtures are separate deterministic tests and do not impersonate live acceptance.
Authentication, unavailable models and unsupported policies remain visible failures.

The command and JSONL contracts are based on the official
[non-interactive mode documentation](https://learn.chatgpt.com/docs/non-interactive-mode),
[CLI command reference](https://learn.chatgpt.com/docs/developer-commands?surface=cli)
and [sandbox documentation](https://learn.chatgpt.com/docs/sandboxing), checked on
6 November 2026. Installed help and the live probes establish the tested behavior;
the documentation alone does not prove local authentication or policy enforcement.


Production review receives selected native command records and the implementation
report, not agent messages or the implementation conversation. Human snapshots
retain requirements, reports and selected command output. Evidence excerpts are
labelled when limited; the complete native logs remain retained. A model setting
of `default` records the provider-default selector with the tested CLI version;
it does not claim the probed model is forced. Explicit model/effort overrides are
frozen and remain exact session compatibility keys.
