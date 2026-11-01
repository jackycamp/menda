use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{Agent, Config, Provider, WorkspaceMode};
use crate::git;
use crate::ipc::Fault;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Role {
    pub(crate) provider: Provider,
    pub(crate) agent: Agent,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Planned {
    pub(crate) workspace_mode: WorkspaceMode,
    pub(crate) worktree_directory: PathBuf,
    pub(crate) base_branch_choice: String,
    pub(crate) base_branch: String,
    pub(crate) base_branch_issue: Option<String>,
    pub(crate) implementation: Role,
    pub(crate) review: Role,
    pub(crate) lead: Role,
    pub(crate) max_concurrent_agents: u32,
    pub(crate) max_review_iterations: u32,
    pub(crate) max_process_retries: u32,
    pub(crate) step_timeout_seconds: u32,
    pub(crate) resume_sessions: bool,
    pub(crate) unattended_default: bool,
    pub(crate) unattended_opt_in: bool,
}

impl Config {
    pub(crate) fn planned(&self, repo: &str, choice: Option<&str>) -> Result<Planned, Fault> {
        let choice = choice
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.default_base_branch);
        let branch = git::branch(Path::new(repo), choice)?;
        let role = |provider| Role {
            provider,
            agent: self.agent(provider).clone(),
        };
        Ok(Planned {
            workspace_mode: self.default_workspace_mode,
            worktree_directory: self.worktree_directory.clone(),
            base_branch_choice: choice.into(),
            base_branch: branch.default_base_branch,
            base_branch_issue: branch.base_branch_issue,
            implementation: role(self.default_agent),
            review: role(self.review_agent),
            lead: role(self.lead_agent),
            max_concurrent_agents: self.max_concurrent_agents,
            max_review_iterations: self.max_review_iterations,
            max_process_retries: self.max_process_retries,
            step_timeout_seconds: self.step_timeout_seconds,
            resume_sessions: self.resume_sessions,
            unattended_default: self.unattended_execution,
            unattended_opt_in: false,
        })
    }
}
