//! Provider choices and planned/effective execution settings; no CLI execution.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Provider {
    Codex,
    Claude,
}
impl Provider {
    pub(crate) fn parse(value: &str) -> Result<Self, String> {
        match value {
            "codex" => Ok(Self::Codex),
            "claude" => Ok(Self::Claude),
            _ => Err(format!(
                "unknown provider {value:?}; expected codex or claude"
            )),
        }
    }
}
impl std::fmt::Display for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Agent {
    #[serde(default)]
    pub(crate) effort: Option<Effort>,
    #[serde(default)]
    pub(crate) model_configured: bool,
    #[serde(default)]
    pub(crate) effort_configured: bool,
    pub(crate) command: PathBuf,
    pub(crate) model: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WorkspaceMode {
    Worktree,
    Existing,
}
impl std::fmt::Display for WorkspaceMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Worktree => "worktree",
            Self::Existing => "existing",
        })
    }
}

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

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}
impl Effort {
    pub(crate) fn parse(value: &str) -> Result<Option<Self>, String> {
        match value {
            "default" => Ok(None),
            "low" => Ok(Some(Self::Low)),
            "medium" => Ok(Some(Self::Medium)),
            "high" => Ok(Some(Self::High)),
            "xhigh" => Ok(Some(Self::Xhigh)),
            "max" => Ok(Some(Self::Max)),
            _ => Err("expected default, low, medium, high, xhigh, or max".into()),
        }
    }
}
