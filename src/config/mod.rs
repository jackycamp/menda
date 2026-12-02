//! Typed configuration, with separate tokenization and line validation.

mod parser;
mod planned;

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub(crate) use parser::parse;

pub(crate) use crate::core::settings::{Agent, Effort, Provider, WorkspaceMode};
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Cleanup {
    Prompt,
    Never,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct CodexRunPermissions {
    pub(crate) sandbox: String,
    pub(crate) approval: String,
    pub(crate) network: Option<bool>,
}

impl CodexRunPermissions {
    pub(crate) fn workspace_network(&self) -> Option<bool> {
        self.network.filter(|_| self.sandbox == "workspace-write")
    }

    pub(crate) fn description(&self) -> String {
        let network = match self.workspace_network() {
            Some(true) => ", workspace network enabled",
            Some(false) => ", workspace network disabled",
            None => "",
        };
        format!(
            "Codex sandbox {}, approval policy {}{network}",
            self.sandbox, self.approval
        )
    }
}

impl Default for CodexRunPermissions {
    fn default() -> Self {
        Self {
            sandbox: "workspace-write".into(),
            approval: "never".into(),
            network: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Config {
    pub(crate) default_agent: Provider,
    #[serde(default)]
    pub(crate) default_model: Option<String>,
    #[serde(default)]
    pub(crate) default_effort: Option<Effort>,
    pub(crate) review_agent: Provider,
    pub(crate) lead_agent: Provider,
    #[serde(default)]
    pub(crate) codex_run: CodexRunPermissions,
    pub(crate) codex: Agent,
    pub(crate) claude: Agent,
    pub(crate) max_concurrent_agents: u32,
    pub(crate) default_workspace_mode: WorkspaceMode,
    pub(crate) worktree_directory: PathBuf,
    pub(crate) default_base_branch: String,
    pub(crate) cleanup: Cleanup,
    pub(crate) max_review_iterations: u32,
    pub(crate) max_process_retries: u32,
    pub(crate) step_timeout_seconds: u32,
    pub(crate) unattended_execution: bool,
    pub(crate) resume_sessions: bool,
    // Keep reading and reporting these fields for existing configuration files and IPC clients.
    pub(crate) mouse_enabled: bool,
    pub(crate) show_activity: bool,
    pub(crate) refresh_interval: u32,
    pub(crate) keybindings: BTreeMap<String, String>,
}

impl Config {
    pub(crate) fn defaults(directory: &Path) -> Self {
        Self {
            default_agent: Provider::Codex,
            default_model: None,
            default_effort: None,
            review_agent: Provider::Codex,
            lead_agent: Provider::Codex,
            codex_run: CodexRunPermissions::default(),
            codex: Agent {
                command: "codex".into(),
                model: None,
                effort: None,
                model_configured: false,
                effort_configured: false,
            },
            claude: Agent {
                command: "claude".into(),
                model: None,
                effort: None,
                model_configured: false,
                effort_configured: false,
            },
            max_concurrent_agents: 5,
            default_workspace_mode: WorkspaceMode::Worktree,
            worktree_directory: directory.join("worktrees"),
            default_base_branch: "auto".into(),
            cleanup: Cleanup::Prompt,
            max_review_iterations: 3,
            max_process_retries: 0,
            step_timeout_seconds: 1800,
            unattended_execution: false,
            resume_sessions: true,
            mouse_enabled: true,
            show_activity: true,
            refresh_interval: 250,
            keybindings: BTreeMap::from([
                ("ctrl+n".into(), "new_workstream".into()),
                ("ctrl+r".into(), "review_workstream".into()),
            ]),
        }
    }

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
                file.write_all(include_bytes!("default.conf"))?;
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

    pub(crate) fn agent(&self, provider: Provider) -> Agent {
        let mut agent = match provider {
            Provider::Codex => self.codex.clone(),
            Provider::Claude => self.claude.clone(),
        };
        if !agent.model_configured {
            agent.model.clone_from(&self.default_model);
        }
        if !agent.effort_configured {
            agent.effort = self.default_effort;
        }
        agent
    }
}

#[cfg(test)]
mod tests;
