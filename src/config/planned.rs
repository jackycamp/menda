use std::path::Path;

use super::Config;
use crate::core::settings::{Planned, Role};
use crate::git;
use crate::ipc::Fault;

impl Config {
    pub(crate) fn planned(&self, repo: &str, choice: Option<&str>) -> Result<Planned, Fault> {
        let choice = choice
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.default_base_branch);
        let branch = git::branch(Path::new(repo), choice)?;
        let role = |provider| Role {
            provider,
            agent: self.agent(provider),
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
