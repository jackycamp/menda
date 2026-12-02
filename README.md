# menda

Restart mendad:

```
cargo build --bins
kill -TERM "$(cat "$HOME/.menda/run/mendad.pid")"
cargo run
```

### Interactive session status

Menda adds status hooks to each terminal launch. Claude Code reports prompt submission, permission and idle notifications, and turn completion. Codex reports the end of the interactive thread’s turn through its notify command. Menda ignores completion from background threads. Its PermissionRequest hook reports pending approval, and its SessionStart hook identifies the conversation for completion tracking and resume. Codex can ask you to review hooks before they run. Until you trust the hooks, the terminal can still report a blocker with `menda task blocked MESSAGE`. Menda's hooks only report status. The provider handles approval decisions. [Codex hooks](https://developers.openai.com/codex/hooks/)
