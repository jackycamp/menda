//! Persisted project and workstream records, independent of transport and rendering.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Registration {
    pub(crate) base_branch_choice: String,
    pub(crate) default_base_branch: String,
    pub(crate) base_branch_issue: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct TodoDraft {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) base_branch: Option<String>,
    pub(crate) repo_path: String,
    pub(crate) title: String,
    pub(crate) objective: String,
    #[serde(default)]
    pub(crate) acceptance: String,
}

impl TodoDraft {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.repo_path.trim().is_empty() || !std::path::Path::new(&self.repo_path).is_absolute()
        {
            return Err("repo_path must be an absolute repository path".into());
        }
        if self.title.trim().is_empty() || self.objective.trim().is_empty() {
            return Err("title and objective are required".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Project {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) registration: Option<Registration>,
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) repo_path: String,
    pub(crate) created_at: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Todo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) production: Option<super::production::Production>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) checkout: Option<super::checkout::Checkout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) execution: Option<super::execution::Execution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) managed: Option<super::workspace::Managed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) planned: Option<super::settings::Planned>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) workflow: Option<super::workflow::Workflow>,
    pub(crate) id: String,
    pub(crate) project_id: String,
    pub(crate) title: String,
    pub(crate) objective: String,
    pub(crate) acceptance: String,
    pub(crate) status: TodoStatus,
    pub(crate) revision: i64,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

pub(crate) use super::status::TodoStatus;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ExecutionMode {
    #[default]
    Preparation,
    Simulation,
    FixtureExecution,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Attempt {
    pub(crate) id: String,
    pub(crate) step: super::workflow::Step,
    pub(crate) pass: u32,
    pub(crate) attempt_number: u32,
    pub(crate) session_id: String,
    pub(crate) started_at: i64,
    pub(crate) finished_at: Option<i64>,
    pub(crate) result: Option<AttemptResult>,
    pub(crate) artifact_path: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum AttemptResult {
    Completed { outcome: super::outcomes::Outcome },
    Invalid { reason: String },
    Interrupted,
}
