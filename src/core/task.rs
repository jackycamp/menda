//! Task, TaskDraft, TaskStatus, ManualStatus, ExecutionMode.

pub(crate) mod instructions;
pub(crate) mod output;
pub(crate) mod plan;
pub(crate) mod report;
pub(crate) mod title;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct TaskDraft {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) base_branch: Option<String>,
    // Project folder. The saved and wire field name predates folder support.
    pub(crate) repo_path: String,
    pub(crate) title: String,
    pub(crate) objective: String,
    #[serde(default)]
    pub(crate) acceptance: String,
}

impl TaskDraft {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.repo_path.trim().is_empty() || !std::path::Path::new(&self.repo_path).is_absolute()
        {
            return Err("Use an absolute project folder path.".into());
        }
        if self.title.trim().is_empty() || self.objective.trim().is_empty() {
            return Err("title and objective are required".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct UnreadReply {
    // Acknowledgements refer to the revision of the reply, even after later task edits.
    pub(crate) token: i64,
    pub(crate) execution_id: String,
    // An attempted resume can show a startup error instead of the conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pending_resume: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Task {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) unread_reply: Option<UnreadReply>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) execution: Option<super::exec::Execution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) sessions: Vec<super::exec::SessionStatus>,
    // Any session for this task, interactive or retired, has recorded a process.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) has_started_run: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) task_report: Option<report::SavedStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) manual_status: Option<ManualStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) latest_output_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) latest_step_event_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) latest_workflow_id: Option<i64>,
    // Opaque launch metadata from older databases and saved replies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) planned: Option<serde_json::Value>,
    // Retired ownership metadata retained for older clients and saved replies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) managed: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) checkout: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) linked_from: Vec<String>,
    pub(crate) id: String,
    pub(crate) project_id: String,
    pub(crate) title: String,
    pub(crate) objective: String,
    pub(crate) acceptance: String,
    pub(crate) status: TaskStatus,
    pub(crate) revision: i64,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

impl Task {
    // Keep the saved run record on explicit reads, not map snapshots and live events.
    // The desktop reads session state from `sessions`.
    pub(crate) fn strip_execution(&mut self) {
        self.execution = None;
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TaskStatus {
    Todo,
    Queued,
    Running,
    Blocked,
    NeedsReview,
    Completed,
    Cancelling,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ManualStatus {
    Idle,
    Running,
    Waiting,
    Blocked,
    Failed,
    Completed,
    Stopped,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ExecutionMode {
    #[default]
    Preparation,
    Simulation,
    FixtureExecution,
}
