//! Config parser and its tests in one file. Also validates retired settings.

use std::collections::BTreeSet;
use std::fs;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};

use crate::core::agent::Provider;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct AgentCommand {
    pub(crate) command: PathBuf,
}

fn default_key_sequence_timeout() -> Duration {
    Duration::from_millis(1000)
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Config {
    pub(crate) codex: AgentCommand,
    pub(crate) claude: AgentCommand,
    #[serde(skip, default = "default_key_sequence_timeout")]
    pub(crate) key_sequence_timeout: Duration,
    // Accepted for older files, but never used to configure a launch.
    #[serde(skip)]
    pub(crate) retired: BTreeSet<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            codex: AgentCommand {
                command: "codex".into(),
            },
            claude: AgentCommand {
                command: "claude".into(),
            },
            key_sequence_timeout: default_key_sequence_timeout(),
            retired: BTreeSet::new(),
        }
    }
}

impl Config {
    pub(crate) fn load(directory: &Path) -> Result<Self> {
        let path = directory.join("menda.conf");
        let text =
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        parse(&path, &text)
    }

    pub(crate) fn load_or_create(directory: &Path) -> Result<Self> {
        let path = directory.join("menda.conf");
        if !path.exists() {
            // Publish a complete default file without replacing a user's concurrent edit.
            let temporary = directory.join(format!(".menda.conf.{}", uuid::Uuid::new_v4()));
            let result = (|| -> Result<()> {
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&temporary)?;
                file.write_all(include_bytes!("config/default.conf"))?;
                file.sync_all()?;
                match fs::hard_link(&temporary, &path) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
                    Err(error) => Err(error.into()),
                }
            })();
            let _ = fs::remove_file(&temporary);
            result?;
        }
        Self::load(directory)
    }

    pub(crate) fn agent_command(&self, provider: Provider) -> &Path {
        match provider {
            Provider::Codex => &self.codex.command,
            Provider::Claude => &self.claude.command,
        }
    }
}

const EFFORTS: &[&str] = &["default", "low", "medium", "high", "xhigh", "max"];

fn tokenize(line: &str) -> Result<Vec<String>, String> {
    let mut chars = line.trim_matches([' ', '\t']).chars().peekable();
    let mut tokens = Vec::new();
    if chars.peek() == Some(&'#') {
        return Ok(tokens);
    }
    while chars.peek().is_some() {
        while chars.peek().is_some_and(|c| *c == ' ' || *c == '\t') {
            chars.next();
        }
        let Some(first) = chars.next() else {
            break;
        };
        let mut token = String::new();
        if first == '"' {
            loop {
                match chars.next() {
                    Some('"') => break,
                    Some('\\') => match chars.next() {
                        Some(c @ ('\\' | '"')) => token.push(c),
                        _ => {
                            return Err(
                                "only escaped backslashes and double quotes are supported".into()
                            );
                        }
                    },
                    Some(c) => token.push(c),
                    None => return Err("unterminated quoted value".into()),
                }
            }
            if chars.peek().is_some_and(|c| *c != ' ' && *c != '\t') {
                return Err("text appended to a closing quote".into());
            }
        } else {
            token.push(first);
            while chars.peek().is_some_and(|c| *c != ' ' && *c != '\t') {
                let c = chars.next().expect("peek found a character");
                if c == '"' {
                    return Err("quotes must surround the entire token".into());
                }
                token.push(c);
            }
        }
        tokens.push(token);
    }
    Ok(tokens)
}

fn parse(path: &Path, text: &str) -> Result<Config> {
    let directory = path.parent().unwrap_or(Path::new("."));
    let mut config = Config::default();
    for (index, line) in text.lines().enumerate() {
        let result = tokenize(line).and_then(|tokens| apply(&mut config, directory, &tokens));
        if let Err(error) = result {
            return Err(anyhow!("{}:{}: {error}", path.display(), index + 1));
        }
    }
    Ok(config)
}

fn one_of(value: &str, expected: &[&str]) -> Result<(), String> {
    if expected.contains(&value) {
        Ok(())
    } else {
        Err(format!("expected {}", expected.join(", ")))
    }
}

fn number(value: &str, minimum: u32) -> Result<u32, String> {
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err("expected a nonnegative decimal integer".into());
    }
    let value: u32 = value.parse().map_err(|_| "integer is out of range")?;
    if value < minimum {
        return Err(format!("value must be at least {minimum}"));
    }
    Ok(value)
}
fn path(value: &str, directory: &Path) -> Result<PathBuf, String> {
    if value.is_empty() {
        return Err("path cannot be empty".into());
    }
    let value = if let Some(rest) = value.strip_prefix("~/") {
        PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set for ~/ expansion")?)
            .join(rest)
    } else {
        PathBuf::from(value)
    };
    Ok(if value.is_absolute() {
        value
    } else {
        directory.join(value)
    })
}
fn apply(config: &mut Config, directory: &Path, tokens: &[String]) -> Result<(), String> {
    let Some(directive) = tokens.first().map(String::as_str) else {
        return Ok(());
    };
    if directive == "include" {
        return Err("unsupported directive: include".into());
    }
    if directive == "agent" {
        let [_, provider, property, value] = tokens else {
            return Err("agent requires a provider, property, and value".into());
        };
        let provider = Provider::parse(provider)?;
        match property.as_str() {
            "command" if !value.is_empty() => {
                let agent = match provider {
                    Provider::Codex => &mut config.codex,
                    Provider::Claude => &mut config.claude,
                };
                agent.command = if value.contains('/') {
                    path(value, directory)?
                } else {
                    value.into()
                };
            }
            "model" if !value.is_empty() => {
                config.retired.insert(format!("agent {provider} model"));
            }
            "effort" => {
                one_of(value, EFFORTS)?;
                config.retired.insert(format!("agent {provider} effort"));
            }
            _ => return Err("expected agent <codex|claude> command <nonempty value>".into()),
        }
        return Ok(());
    }
    if directive == "key_sequence_timeout_ms" {
        let [_, value] = tokens else {
            return Err(format!("{directive} requires exactly one value"));
        };
        config.key_sequence_timeout = Duration::from_millis(number(value, 1)?.into());
        return Ok(());
    }
    if directive == "map" {
        validate_retired_keybinding(tokens)?;
    } else {
        let [_, value] = tokens else {
            return Err(format!("{directive} requires exactly one value"));
        };
        match directive {
            "codex_run_sandbox" => one_of(
                value,
                &["read-only", "workspace-write", "danger-full-access"],
            )?,
            "codex_run_approval" => one_of(value, &["never", "on-request"])?,
            "default_agent" | "review_agent" | "lead_agent" => {
                Provider::parse(value)?;
            }
            "default_model" | "default_base_branch" | "worktree_directory" if !value.is_empty() => {
            }
            "default_effort" => one_of(value, EFFORTS)?,
            "max_concurrent_agents" | "step_timeout_seconds" | "refresh_interval" => {
                number(value, 1)?;
            }
            "max_review_iterations" | "max_process_retries" => {
                number(value, 0)?;
            }
            "codex_run_workspace_network"
            | "unattended_execution"
            | "resume_sessions"
            | "mouse_enabled"
            | "show_activity" => one_of(value, &["yes", "no"])?,
            "default_workspace_mode" => one_of(value, &["worktree", "existing"])?,
            "cleanup" => one_of(value, &["prompt", "never"])?,
            _ => return Err(format!("unknown directive {directive:?}")),
        }
    }
    config.retired.insert(directive.into());
    Ok(())
}

fn validate_retired_keybinding(tokens: &[String]) -> Result<(), String> {
    let [_, key, action] = tokens else {
        return Err("map requires a keybinding and action".into());
    };
    let terminal_key = key.rsplit('+').next().unwrap_or_default();
    let valid_key = terminal_key.chars().count() == 1
        || ["enter", "escape", "tab", "up", "down", "left", "right"].contains(&terminal_key);
    if !valid_key
        || key
            .split('+')
            .take(key.split('+').count() - 1)
            .any(|m| !["ctrl", "alt", "shift"].contains(&m))
    {
        return Err("invalid keybinding".into());
    }
    if ![
        "new_workstream",
        "review_workstream",
        "quit",
        "open_details",
        "edit_workstream",
        "start_workstream",
        "pause_workstream",
        "resume_workstream",
        "cancel_workstream",
    ]
    .contains(&action.as_str())
    {
        return Err("unknown keybinding action".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executable_paths_preserve_quotes_spaces_literals_and_last_value() {
        let config = parse(
            Path::new("/fixture/config/menda.conf"),
            r#"
# comment
agent codex command replaced
agent codex command "../Agent Tools/codex"
agent claude command "$HOME/Agent Tools/claude"
agent codex model "model # literal"
map ctrl+n open_details
"#,
        )
        .expect("valid configuration");
        assert_eq!(
            config.codex.command,
            PathBuf::from("/fixture/config/../Agent Tools/codex")
        );
        assert_eq!(
            config.claude.command,
            PathBuf::from("/fixture/config/$HOME/Agent Tools/claude")
        );
        assert_eq!(
            config.retired,
            ["agent codex model".into(), "map".into()].into()
        );
    }

    #[test]
    fn malformed_lines_report_path_and_line_without_ignoring_unsupported_directives() {
        for invalid in [
            "codex_run_sandbox all",
            "codex_run_approval always",
            "codex_run_workspace_network true",
            "include other.conf",
            "unknown yes",
            "agent other command tool",
            "default_agent other",
            "refresh_interval 0",
            "step_timeout_seconds 0",
            "max_process_retries -1",
            "unattended_execution true",
            "max_concurrent_agents 0",
            "agent codex model \"x\\n\"",
            "agent codex model \"unterminated",
            "agent codex model \"x\"suffix",
            "agent codex model pre\"quoted\"",
            "lead_agent claude # inline comment",
            "map ctrl+ new_workstream",
            "agent codex command \"\"",
            "key_sequence_timeout_ms",
            "key_sequence_timeout_ms 0",
            "key_sequence_timeout_ms 1.5",
            "key_sequence_timeout_ms \"\"",
        ] {
            let error = parse(
                Path::new("/fixture/menda.conf"),
                &format!("# heading\n{invalid}\n"),
            )
            .expect_err(invalid);
            assert!(
                error.to_string().starts_with("/fixture/menda.conf:2:"),
                "{invalid}: {error}"
            );
        }
    }

    #[test]
    fn the_key_sequence_timeout_is_a_live_setting_in_milliseconds() {
        let path = Path::new("/fixture/menda.conf");
        let missing = parse(path, "").expect("empty configuration");
        assert_eq!(missing.key_sequence_timeout, Duration::from_secs(1));
        let config = parse(
            path,
            "key_sequence_timeout_ms 2000\nkey_sequence_timeout_ms 1500\n",
        )
        .expect("valid timeout");
        assert_eq!(config.key_sequence_timeout, Duration::from_millis(1500));
        assert!(config.retired.is_empty(), "{:?}", config.retired);
    }

    #[test]
    fn generated_defaults_match_typed_defaults_and_existing_files_are_never_overwritten() {
        let directory = tempfile::tempdir().expect("isolated config");
        let config = Config::load_or_create(directory.path()).expect("default file");
        assert_eq!(config, Config::default());
        let path = directory.path().join("menda.conf");
        let contents = "agent codex command existing-provider\nmax_process_retries 4\n";
        fs::write(&path, contents).expect("custom config");
        let existing = Config::load_or_create(directory.path()).expect("custom config preserved");
        assert_eq!(existing.codex.command, PathBuf::from("existing-provider"));
        assert!(existing.retired.contains("max_process_retries"));
        assert_eq!(
            fs::read_to_string(path).expect("read custom file"),
            contents
        );
    }

    #[test]
    fn executable_path_expands_tilde_without_expanding_ignored_settings() {
        let config = parse(
            Path::new("/fixture/menda.conf"),
            "worktree_directory ~/trees\nagent codex command ~/tools/codex\nagent codex model ~/literal\n",
        ).expect("tilde paths");
        let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
        assert_eq!(config.codex.command, home.join("tools/codex"));
        assert!(config.retired.contains("worktree_directory"));
        assert!(config.retired.contains("agent codex model"));
    }

    #[test]
    fn a_default_file_from_before_the_retired_run_settings_still_parses_to_the_defaults() {
        // Copied unchanged from the default file of commit f0c3fc1.
        let previous = include_str!("config/fixtures/f0c3fc1-default.conf");
        assert!(
            previous.contains("codex_run_sandbox") && previous.contains("step_timeout_seconds")
        );
        let config = parse(Path::new("/fixture/menda.conf"), previous).expect("previous defaults");
        let active = Config::default();
        assert_eq!(config.codex, active.codex);
        assert_eq!(config.claude, active.claude);
        assert!(config.retired.contains("codex_run_sandbox"));
        assert!(config.retired.contains("step_timeout_seconds"));
    }
}
