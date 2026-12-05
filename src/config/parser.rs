use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};

use super::{Config, Provider};

pub(super) fn tokenize(line: &str) -> Result<Vec<String>, String> {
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

pub(crate) fn parse(path: &Path, text: &str) -> Result<Config> {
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
                one_of(value, &["default", "low", "medium", "high", "xhigh", "max"])?;
                config.retired.insert(format!("agent {provider} effort"));
            }
            _ => return Err("expected agent <codex|claude> command <nonempty value>".into()),
        }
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
            "default_effort" => {
                one_of(value, &["default", "low", "medium", "high", "xhigh", "max"])?
            }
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
