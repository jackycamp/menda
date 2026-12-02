# menda

Restart mendad:

```
cargo build --bins
kill -TERM "$(cat "$HOME/.menda/run/mendad.pid")"
cargo run
```

### Interactive session status

Menda adds status hooks to each terminal launch. Claude Code reports prompt submission, permission and idle notifications, and turn completion. Codex reports the end of the interactive thread’s turn through its notify command. Menda ignores completion from background threads. Its PermissionRequest hook reports pending approval, and its SessionStart hook identifies the conversation for completion tracking and resume. Codex can ask you to review hooks before they run. Until you trust the hooks, the terminal can still report a blocker with `menda task blocked MESSAGE`. Menda's hooks only report status. The provider handles approval decisions. [Codex hooks](https://developers.openai.com/codex/hooks/)

### Autonomous Codex permissions

To let **Run** reach GitHub while keeping workspace file restrictions, add this line to `~/.menda/menda.conf` and restart mendad.

```text
codex_run_workspace_network yes
```

This enables outbound network access for the workspace-write sandbox. Git and GitHub CLI commands still need the usual credentials. Set the value to `no` to disable workspace network access explicitly, or omit it to use the Codex network setting.

`codex_run_sandbox` accepts `read-only`, `workspace-write` (the default), or `danger-full-access`. The last option gives commands the file and network access of the daemon user. `codex_run_approval` accepts `never` (the default) or `on-request`. Autonomous runs use noninteractive Codex exec. Use **Open Codex** when you want to answer approval prompts yourself.
