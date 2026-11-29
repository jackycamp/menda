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
    #[serde(
        rename = "production",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) exec: Option<super::exec::Exec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) checkout: Option<super::checkout::Checkout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) execution: Option<super::execution::Execution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) latest_run: Option<super::execution::Summary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) task_report: Option<super::task_report::SavedStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) latest_output_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) latest_workflow_id: Option<i64>,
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

#[cfg(test)]
mod tests {
    use super::Todo;

    #[test]
    fn exec_state_preserves_the_existing_serialized_production_contract() {
        let legacy = serde_json::json!({
            "id": "01900000-0000-7000-8000-000000000001",
            "project_id": "01900000-0000-7000-8000-000000000002",
            "title": "Add greeting",
            "objective": "Add a greeting function and a test",
            "acceptance": "The greeting test passes",
            "status": "needs_review",
            "revision": 12,
            "created_at": 100,
            "updated_at": 200,
            "production": {
                "initial_snapshot": "01900000-0000-7000-8000-000000000003",
                "expected_fingerprint": "retained-source-fingerprint",
                "pending_snapshot": "01900000-0000-7000-8000-000000000004",
                "approved_snapshot": null,
                "review_snapshot": "01900000-0000-7000-8000-000000000004",
                "review_fingerprint": "retained-source-fingerprint",
                "cancellation_requested": false,
                "sessions": [{
                    "id": "01900000-0000-7000-8000-000000000005",
                    "task": "01900000-0000-7000-8000-000000000001",
                    "step": "plan",
                    "agent": {
                        "command": "/fixture/codex",
                        "model": "fixture-model",
                        "effort": "high",
                        "model_configured": true,
                        "effort_configured": true
                    },
                    "directory": {"path": "/fixture/repo", "device": 1, "inode": 123},
                    "policy": "read-only"
                }]
            }
        });
        let task: Todo = serde_json::from_value(legacy.clone()).expect("existing task record");
        let exec = task.exec.as_ref().expect("native execution state");
        assert_eq!(exec.sessions[0].id, "01900000-0000-7000-8000-000000000005");
        assert_eq!(
            exec.sessions[0].directory.path,
            std::path::Path::new("/fixture/repo")
        );
        let serialized = serde_json::to_value(&task).expect("task record");
        assert_eq!(
            serialized, legacy,
            "saved records and IPC must keep the existing shape"
        );
        assert!(
            serialized.get("exec").is_none(),
            "the internal name must not become a wire key"
        );

        let mut absent = legacy;
        absent
            .as_object_mut()
            .expect("task object")
            .remove("production");
        let without_exec: Todo = serde_json::from_value(absent.clone()).expect("unstarted task");
        assert!(without_exec.exec.is_none());
        assert_eq!(
            serde_json::to_value(&without_exec).expect("unstarted task"),
            absent
        );
        let mut explicit_null = absent.clone();
        explicit_null["production"] = serde_json::Value::Null;
        let without_exec: Todo = serde_json::from_value(explicit_null).expect("null native state");
        assert!(without_exec.exec.is_none());
        assert_eq!(
            serde_json::to_value(&without_exec).expect("null native state"),
            absent
        );
    }
}
