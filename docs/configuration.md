# Configuration and preparing Todos

The daemon reads `menda.conf` from its application directory, normally
`~/.menda/menda.conf`. `--data-dir` selects an isolated application directory and
configuration file. It generates the [default file](../src/config/default.conf)
only when no file exists. Existing files are never replaced. Built-in defaults
apply to settings omitted from the file.

Run `menda config validate` to check the file without launching agents or a daemon.
Errors include the file path and physical line number. A missing file validates
the built-in defaults. The daemon applies the same parser on startup. Configuration
reload, edit/get commands, configurable keyboard/mouse behavior, and per-task
provider/workspace overrides belong to later delivery tasks; restart the daemon
to apply file edits for now. Parsed UI preferences and bindings are retained but
not applied yet. The frontend currently uses its documented fixed keys.

## Grammar

Each physical line contains one directive, with space/tab-separated tokens.
Blank lines and lines beginning with `#` after whitespace are ignored. Comments
occupy entire lines; inline comments are not supported. A `#` inside a value is
literal text. A token can be unquoted or fully double quoted. Inside quotes, only
`\\` and `\"` escapes are supported. Unknown escapes, unterminated quotes,
embedded quotes in an unquoted token, and text after a closing quote are errors.
There are no continuations, includes, environment substitutions, shell execution,
or globs. An `include` directive produces an unsupported-directive error.

The simplest configuration selects one provider and shared settings for every role:

```conf
default_agent codex
default_model default
default_effort high
```

Planning, implementation, review, and assessment still have separate appropriate
conversation contexts. To override a role or provider, for example:

```conf
review_agent claude
agent claude model default
agent claude effort medium
agent codex command "/Applications/Agent Tools/codex"
agent codex model default
worktree_directory "worktrees with spaces"
```

Commands are executable names or paths, never shell command lines. Names without
a slash remain names for PATH lookup. Relative executable paths containing
a slash and relative worktree paths resolve against the configuration directory.
A leading `~/` expands only for these path settings; it stays literal in model
names and other text. `model default` means no explicit model override. An explicit
`agent ... model default` or `effort default` disables the corresponding global
override for that provider. Omit provider-level lines to inherit global settings.
Old files with explicit role selections retain those choices. Normal execution currently requires Codex for all roles. A missing unused Claude
installation is allowed. Explicit models and efforts are passed to the CLI;
`default` retains the provider default selector. Capability, policy, authentication
and model failures never fall back to another provider or fake execution.

Duplicate scalar settings use the final value. Agent settings resolve per provider
and property; key mappings resolve per key. Unknown directives, properties, keys,
actions, providers, and malformed values are errors. Provider installation and
authentication are not checked when parsing configuration or saving Todos.

## Supported settings

| Directive | Default | Allowed values |
| --- | --- | --- |
| `default_agent` | `codex` | `codex`, `claude` |
| `default_model` | `default` | nonempty model name, or `default` |
| `default_effort` | `default` | `default`, `low`, `medium`, `high`, `xhigh`, `max` |
| `review_agent` | inherits `default_agent` | optional `codex` or `claude` override |
| `lead_agent` | inherits `default_agent` | optional `codex` or `claude` override |
| `agent <provider> command` | provider name | nonempty executable name/path |
| `agent <provider> model` | inherits `default_model` | nonempty model name, or `default` |
| `agent <provider> effort` | inherits `default_effort` | effort label, or `default` |
| `max_concurrent_agents` | `5` | positive 32-bit integer |
| `default_workspace_mode` | `worktree` | legacy simulation/fixture planning; normal Start ignores it |
| `worktree_directory` | `worktrees` | path relative to configuration directory, or absolute |
| `default_base_branch` | `auto` | `auto`, `default`, `current`, or explicit ref |
| `cleanup` | `prompt` | `prompt`, `never`; automatic destructive cleanup is unsupported |
| `max_review_iterations` | `3` | nonnegative 32-bit integer |
| `max_process_retries` | `0` | nonnegative 32-bit integer |
| `step_timeout_seconds` | `1800` | positive 32-bit integer |
| `unattended_execution` | `no` | `yes`, `no` |
| `resume_sessions` | `yes` | `yes`, `no` |
| `mouse_enabled` | `yes` | `yes`, `no` (applied in a later task) |
| `show_activity` | `yes` | `yes`, `no` (applied in a later task) |
| `refresh_interval` | `250` | positive integer, milliseconds (applied in a later task) |
| `map <key> <action>` | Ctrl-N new, Ctrl-R review | parsed and retained; runtime mapping is deferred |

Supported key tokens are a character or `enter`, `escape`, `tab`, or an arrow name,
with optional `ctrl+`, `alt+`, or `shift+` modifiers. Actions are `new_workstream`,
`review_workstream`, `quit`, `open_details`, `edit_workstream`, `start_workstream`,
`pause_workstream`, `resume_workstream`, and `cancel_workstream`.

## Repository and base branch

Use `p` on the board to register a repository, or enter its path when creating a
Todo. Discovery canonicalizes symlinks and subdirectories to the checkout root.
Bare repositories and non-repository directories are rejected. Saving and registration run read-only Git discovery. Explicit normal Start can
prepare the same checkout using Current branch or New branch at current HEAD. Menda never fetches
or cleans a source checkout. See [Start options](start-options.md).

For `auto` / `default`, prefer a locally available `origin/HEAD` target, then
local `main`, local `master`, then the current branch or detached HEAD commit.
No network discovery occurs. `current` selects the current branch or detached
commit. Explicit refs resolve locally using Git’s commit verification. If a
selected base has no commit, including an unborn repository, the Todo is still
saved with a visible issue to resolve before Start.

Each saved Todo records planned role/model choices, workspace mode, base choice,
timeout, review/process retry limits, and session preference. These are preparation
defaults, not an execution contract. Start resolves and records effective settings for that run. Normal Start
prepares the current checkout and stops before real execution. Simulated Start
keeps its no-Git-mutation contract. Real-provider execution remains deferred. Saving never grants permission to execute. In particular,
`unattended_execution yes` records a preference while the Todo’s explicit
`unattended_opt_in` remains false until a future Start authorization.

Schema-1 records are retained by migration. Their repository metadata and planned
defaults become available when they are edited and saved. Historical events and
successful request IDs are preserved.


Simulation uses the same configuration grammar in its explicitly selected private
application directory. Its mode is persisted separately from configuration; editing
a directive cannot turn a production daemon into a fake one. See
[simulation](simulation.md) for launch commands and controls.

## Normal Start compatibility

Normal Start always defaults to Current branch. New branch creates and switches
to a new name at the same checkout's current HEAD. Worktree is Coming soon and
cannot be submitted. Legacy workspace/base settings and saved Todo base overrides
remain parseable for existing records and technical simulation/fixture use, but
they do not control normal Start. The normal form no longer exposes a base field.
Existing user configuration files are never rewritten.

The fixture harness explicitly selects managed worktree provisioning. Simulation
keeps its no-Git-mutation contract. See [Start options](start-options.md) for initial
dirty evidence, ownership and the narrow safe Cancel of prepared normal tasks.


Normal Start records task consent unless `unattended_execution yes` already permits
agents. It freezes the effective roles, model/effort selectors, timeout and native
policies. The current native workflow limits concurrency to one and disables
transport retries, even if larger general limits are configured. Simulation retains
its separate retry scenarios. `resume_sessions yes` reuses only compatible native
Lead/implementation sessions; reviews are always fresh. Restart never auto-runs
native tasks. See [Codex support](codex-capabilities.md) for supported CLI/config layers.
