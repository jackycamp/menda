use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};

use super::{Cleanup, Config, Effort, Provider, WorkspaceMode};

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
    let mut config = Config::defaults(directory);
    let mut review_override = false;
    let mut lead_override = false;
    for (index, line) in text.lines().enumerate() {
        let result = tokenize(line).and_then(|tokens| {
            review_override |= tokens.first().is_some_and(|t| t == "review_agent");
            lead_override |= tokens.first().is_some_and(|t| t == "lead_agent");
            apply(&mut config, directory, &tokens)
        });
        if let Err(error) = result {
            return Err(anyhow!("{}:{}: {error}", path.display(), index + 1));
        }
    }
    if !review_override {
        config.review_agent = config.default_agent;
    }
    if !lead_override {
        config.lead_agent = config.default_agent;
    }
    Ok(config)
}

fn boolean(value: &str) -> Result<bool, String> {
    match value {
        "yes" => Ok(true),
        "no" => Ok(false),
        _ => Err("expected yes or no".into()),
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
    if tokens.is_empty() {
        return Ok(());
    }
    let directive = tokens[0].as_str();
    if directive == "include" {
        return Err("unsupported directive: include".into());
    }
    if directive == "agent" {
        if tokens.len() != 4 {
            return Err("agent requires a provider, property, and value".into());
        }
        let provider = Provider::parse(&tokens[1])?;
        let agent = match provider {
            Provider::Codex => &mut config.codex,
            Provider::Claude => &mut config.claude,
        };
        match tokens[2].as_str() {
            "command" if !tokens[3].is_empty() => {
                agent.command = if tokens[3].contains('/') {
                    path(&tokens[3], directory)?
                } else {
                    tokens[3].clone().into()
                }
            }
            "model" if !tokens[3].is_empty() => {
                agent.model = (tokens[3] != "default").then(|| tokens[3].clone());
                agent.model_configured = true;
            }
            "effort" => {
                agent.effort = Effort::parse(&tokens[3])?;
                agent.effort_configured = true;
            }
            _ => {
                return Err(
                    "expected agent <codex|claude> <command|model|effort> <nonempty value>".into(),
                );
            }
        }
        return Ok(());
    }
    if directive == "map" {
        if tokens.len() != 3 {
            return Err("map requires a keybinding and action".into());
        }
        let key = &tokens[1];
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
        .contains(&tokens[2].as_str())
        {
            return Err("unknown keybinding action".into());
        }
        config.keybindings.insert(key.clone(), tokens[2].clone());
        return Ok(());
    }
    if tokens.len() != 2 {
        return Err(format!("{directive} requires exactly one value"));
    }
    let value = &tokens[1];
    match directive {
        // Retired autonomous run settings. Check each value, then ignore it.
        "codex_run_sandbox" => {
            if !matches!(
                value.as_str(),
                "read-only" | "workspace-write" | "danger-full-access"
            ) {
                return Err("expected read-only, workspace-write, or danger-full-access".into());
            }
        }
        "codex_run_approval" => {
            if !matches!(value.as_str(), "never" | "on-request") {
                return Err("expected never or on-request".into());
            }
        }
        "codex_run_workspace_network" => {
            boolean(value)?;
        }
        "default_agent" => config.default_agent = Provider::parse(value)?,
        "default_model" if !value.is_empty() => {
            config.default_model = (value != "default").then(|| value.clone())
        }
        "default_effort" => config.default_effort = Effort::parse(value)?,
        "review_agent" => config.review_agent = Provider::parse(value)?,
        "lead_agent" => config.lead_agent = Provider::parse(value)?,
        "max_concurrent_agents" => config.max_concurrent_agents = number(value, 1)?,
        "max_review_iterations" => config.max_review_iterations = number(value, 0)?,
        "max_process_retries" => config.max_process_retries = number(value, 0)?,
        "step_timeout_seconds" => config.step_timeout_seconds = number(value, 1)?,
        "refresh_interval" => config.refresh_interval = number(value, 1)?,
        "unattended_execution" => config.unattended_execution = boolean(value)?,
        "resume_sessions" => config.resume_sessions = boolean(value)?,
        "mouse_enabled" => config.mouse_enabled = boolean(value)?,
        "show_activity" => config.show_activity = boolean(value)?,
        "worktree_directory" => config.worktree_directory = path(value, directory)?,
        "default_workspace_mode" => {
            config.default_workspace_mode = match value.as_str() {
                "worktree" => WorkspaceMode::Worktree,
                "existing" => WorkspaceMode::Existing,
                _ => return Err("expected worktree or existing".into()),
            }
        }
        "default_base_branch" if !value.is_empty() => config.default_base_branch = value.clone(),
        "cleanup" => {
            config.cleanup =
                match value.as_str() {
                    "prompt" => Cleanup::Prompt,
                    "never" => Cleanup::Never,
                    _ => return Err(
                        "expected prompt or never; automatic destructive cleanup is unsupported"
                            .into(),
                    ),
                }
        }
        _ => return Err(format!("unknown directive {directive:?}")),
    }
    Ok(())
}
