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
    /// The project's directory relative to `repo_path`; empty for the whole repository.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) subdirectory: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Todo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) checkout: Option<super::checkout::Checkout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) execution: Option<super::execution::Execution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) latest_run: Option<super::execution::Summary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) sessions: Vec<super::execution::SessionStatus>,
    /// A supervised run has recorded a process for this task.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) has_started_run: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) task_report: Option<super::task_report::SavedStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) latest_output_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) latest_step_event_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) latest_workflow_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) managed: Option<super::workspace::Managed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) planned: Option<super::settings::Planned>,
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

impl Todo {
    /// Keep invocation details on explicit reads, not map snapshots and live events.
    pub(crate) fn project_run(&mut self) {
        if let Some(summary) = self
            .execution
            .as_ref()
            .and_then(super::execution::Summary::from_run)
        {
            self.latest_run = Some(summary);
            self.execution = None;
        }
    }

    /// A supervised run needs an objective. A manual session can use a title-only task.
    pub(crate) fn validate_supervised_start(&self) -> Result<(), &'static str> {
        if self.objective.trim().is_empty() {
            return Err("Add an objective before starting a supervised run.");
        }
        Ok(())
    }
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
