//! Durable lead runs and exact session lookup. Task status is independent.

use std::path::Path;

use rusqlite::{Connection, Transaction, params};
use uuid::Uuid;

use super::{Store, persist, read_project, record_change, timestamp, todo};
use crate::core::execution::{Execution, Lead, Phase, Spec, Update};
use crate::core::run_activity::Observation;
use crate::core::settings::Provider;
use crate::core::task_report::{Report, SavedStatus, WorkflowReport};
use crate::core::workspace::Identity;
use crate::ipc::{Change, Fault, ResponseBody, Todo};

/// Record a user-authorized run before the supervisor launches the provider.
pub(in crate::storage::store) fn run(
    transaction: &Transaction<'_>,
    database: &str,
    root: &Path,
    config: &crate::config::Config,
    id: &str,
    revision: i64,
    prompt: &str,
) -> Result<ResponseBody, Fault> {
    if prompt.trim().is_empty() {
        return Err(Fault::new(
            "validation",
            "Enter a prompt before running the agent.",
        ));
    }
    let task = todo(transaction, id)?;
    if task.revision != revision {
        return Err(Fault::new(
            "stale_revision",
            "The task changed. Check the latest run state.",
        ));
    }
    let busy: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM executions WHERE active=1)",
        [],
        |row| row.get(0),
    )?;
    if busy {
        return Err(Fault::new(
            "capacity",
            "Another run is still active or its termination is unproven.",
        ));
    }
    let workspace = workspace(transaction, &task)?;
    ensure_workspace_not_fenced(transaction, &workspace)?;
    let agent = config.agent(Provider::Codex);
    let run_id = Uuid::new_v4().to_string();
    let execution = Execution {
        workstream_id: task.id.clone(),
        launch_token: Uuid::new_v4().to_string(),
        fixture: false,
        scenario: None,
        legacy_contract: None,
        native_result: None,
        spec: Spec {
            executable: crate::adapters::codex::executable(&agent.command)?,
            arguments: crate::adapters::codex::run_arguments(&agent),
            directory: workspace.path.clone(),
            prompt: prompt.to_owned(),
            timeout_seconds: config.step_timeout_seconds,
            output_limit: 8 * 1024 * 1024,
            artifacts: root
                .join("artifacts")
                .join(&task.id)
                .join("executions")
                .join(&run_id),
            permission: "Codex workspace-write sandbox with no interactive approvals".into(),
        },
        lead: Some(Lead {
            provider: Provider::Codex,
            workspace,
            session_id: None,
            activity_revision: 0,
        }),
        phase: Phase::LaunchIntended,
        process: None,
        cancellation_requested: false,
        intended_at: timestamp()?,
        finished_at: None,
        id: run_id,
    };
    transaction.execute(
        "INSERT INTO executions(id,workstream_id,record,active) VALUES(?1,?2,?3,1)",
        params![execution.id, task.id, serde_json::to_string(&execution)?],
    )?;
    persist(transaction, database, &execution, task.status, "RunQueued")
}

fn workspace(connection: &Connection, task: &Todo) -> Result<Identity, Fault> {
    let selected = if let Some(managed) = &task.managed
        && let Some(owned) = &managed.owned
    {
        Some(&owned.workspace)
    } else {
        task.checkout
            .as_ref()
            .filter(|checkout| checkout.preparation_completed_at.is_some())
            .map(|checkout| &checkout.workspace)
    };
    if let Some(selected) = selected {
        verify_workspace(selected)?;
        return Ok(selected.clone());
    }
    let path: String = connection.query_row(
        "SELECT repo_path FROM projects WHERE id=?1",
        [&task.project_id],
        |row| row.get(0),
    )?;
    let identity = crate::worktrees::identity(Path::new(&path))?;
    verify_workspace(&identity)?;
    Ok(identity)
}

fn ensure_workspace_not_fenced(connection: &Connection, workspace: &Identity) -> Result<(), Fault> {
    let mut statement = connection.prepare(
        "SELECT json_extract(record,'$.lead.workspace') FROM executions
         WHERE json_type(record,'$.lead')='object'
           AND json_extract(record,'$.phase.phase') IN ('interrupted','finished')
           AND coalesce(json_extract(record,'$.phase.stopped'),0)=0",
    )?;
    for row in statement.query_map([], |row| row.get::<_, String>(0))? {
        let prior: Identity = serde_json::from_str(&row?)?;
        let same_directory = prior.device == workspace.device && prior.inode == workspace.inode;
        let overlapping_path =
            prior.path.starts_with(&workspace.path) || workspace.path.starts_with(&prior.path);
        if same_directory || overlapping_path {
            return Err(Fault::new(
                "workspace_fenced",
                "Menda cannot confirm that an earlier run in this workspace stopped.",
            ));
        }
    }
    Ok(())
}

pub(super) fn verify_workspace(workspace: &Identity) -> Result<(), Fault> {
    if !workspace.path.is_dir() || crate::worktrees::identity(&workspace.path)? != *workspace {
        return Err(Fault::new(
            "workspace",
            "The original workspace no longer matches the saved directory.",
        ));
    }
    Ok(())
}

fn owned(connection: &Connection, id: &str, run_id: &str) -> Result<Execution, Fault> {
    let run = super::owned(connection, id, run_id)?;
    if run.lead.is_none() {
        return Err(Fault::new(
            "not_found",
            "Agent run does not belong to this task.",
        ));
    }
    Ok(run)
}

pub(in crate::storage::store) fn stop(
    transaction: &Transaction<'_>,
    database: &str,
    id: &str,
    run_id: &str,
) -> Result<ResponseBody, Fault> {
    let mut run = owned(transaction, id, run_id)?;
    if !run.phase.active() {
        return Err(Fault::new(
            "invalid_state",
            "This agent run is no longer active.",
        ));
    }
    run.phase = Phase::Cancelling;
    run.cancellation_requested = true;
    let status = todo(transaction, id)?.status;
    persist(transaction, database, &run, status, "RunStopRequested")
}

pub(in crate::storage::store) fn session(
    connection: &Connection,
    id: &str,
    run_id: &str,
) -> Result<ResponseBody, Fault> {
    let run = owned(connection, id, run_id)?;
    if !run.phase.stopped() {
        return Err(Fault::new(
            "busy",
            "The agent run must be stopped before opening its session.",
        ));
    }
    let lead = run
        .lead
        .ok_or_else(|| Fault::new("session", "Missing lead provider."))?;
    let session_id = lead
        .session_id
        .ok_or_else(|| Fault::new("session", "The provider did not report a session ID."))?;
    verify_workspace(&lead.workspace)?;
    Ok(ResponseBody::RunSession {
        provider: lead.provider,
        session_id,
        directory: lead.workspace.path,
        executable: run.spec.executable,
    })
}

impl Store {
    pub(super) fn lead_update(
        &mut self,
        mut run: Execution,
        update: Update,
    ) -> Result<Option<Execution>, Fault> {
        let kind = match update {
            Update::Started(process) => {
                run.process = Some(process);
                if !run.cancellation_requested {
                    run.phase = Phase::Running;
                }
                "RunStarted"
            }
            Update::SessionStarted(id) => {
                let lead = run
                    .lead
                    .as_mut()
                    .ok_or_else(|| Fault::new("execution", "Lead metadata missing."))?;
                lead.session_id = Some(id);
                "RunSessionStarted"
            }
            Update::TaskReport(report) => {
                self.record_task_report(&run, report)?;
                return Ok(Some(run));
            }
            Update::ChildActivity(observations) => {
                self.record_child_activity(&mut run, &observations)?;
                return Ok(Some(run));
            }
            Update::Finished {
                success,
                stopped,
                reason,
                exit_code,
            } => {
                run.finished_at = Some(timestamp()?);
                run.phase = Phase::Finished {
                    success: success && !run.cancellation_requested,
                    stopped,
                    reason: if run.cancellation_requested && stopped {
                        "Stopped by request.".into()
                    } else {
                        reason
                    },
                    exit_code,
                };
                "RunFinished"
            }
            Update::Interrupted { stopped, reason } => {
                run.finished_at = Some(timestamp()?);
                run.phase = Phase::Interrupted { reason, stopped };
                "RunInterrupted"
            }
            Update::Inspect => unreachable!("inspection returned before transaction"),
        };
        let transaction = self.connection.transaction()?;
        let status = todo(&transaction, &run.workstream_id)?.status;
        persist(&transaction, &self.database_id, &run, status, kind)?;
        transaction.commit()?;
        Ok(Some(run))
    }

    fn record_child_activity(
        &mut self,
        run: &mut Execution,
        observations: &[Observation],
    ) -> Result<(), Fault> {
        if !matches!(run.phase, Phase::Running | Phase::Cancelling)
            || !run
                .lead
                .as_ref()
                .is_some_and(|lead| lead.provider == Provider::Codex && lead.session_id.is_some())
        {
            return Ok(());
        }
        let transaction = self.connection.transaction()?;
        let added = super::super::run_graph::append(&transaction, run, observations)?;
        if added != 0
            && let Some(lead) = run.lead.as_mut()
        {
            lead.activity_revision += added;
            let status = todo(&transaction, &run.workstream_id)?.status;
            persist(
                &transaction,
                &self.database_id,
                run,
                status,
                "RunChildActivity",
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    fn record_task_report(&mut self, run: &Execution, report: Report) -> Result<(), Fault> {
        if !matches!(run.phase, Phase::Running | Phase::Cancelling)
            || run
                .lead
                .as_ref()
                .and_then(|lead| lead.session_id.as_ref())
                .is_none()
        {
            return Err(Fault::new(
                "invalid_state",
                "Only an active lead can submit task reports.",
            ));
        }
        let transaction = self.connection.transaction()?;
        let mut task = todo(&transaction, &run.workstream_id)?;
        let now = timestamp()?;
        let kind = match report {
            Report::Status(status) => {
                let report = SavedStatus {
                    run_id: run.id.clone(),
                    reported_at: now,
                    status,
                };
                transaction.execute(
                    "UPDATE tasks SET task_report=?1 WHERE id=?2",
                    params![serde_json::to_string(&report)?, task.id],
                )?;
                task.task_report = Some(report);
                "TaskStatusReported"
            }
            Report::Output(output) => {
                task.latest_output_id = Some(super::super::task_outputs::append(
                    &transaction,
                    run,
                    &output,
                    now,
                )?);
                "TaskOutputReported"
            }
            Report::Workflow(WorkflowReport::SetWorkflow(plan)) => {
                task.latest_workflow_id = Some(super::super::task_workflows::append(
                    &transaction,
                    run,
                    &plan,
                    now,
                )?);
                "TaskWorkflowReported"
            }
        };
        task.revision += 1;
        task.updated_at = now;
        transaction.execute(
            "UPDATE tasks SET revision=?1,updated_at=?2 WHERE id=?3",
            params![task.revision, now, task.id],
        )?;
        let project = transaction.query_row(
            "SELECT id,name,repo_path,created_at,registration FROM projects WHERE id=?1",
            [&task.project_id],
            read_project,
        )?;
        record_change(
            &transaction,
            &self.database_id,
            kind,
            Change {
                project,
                todo: task,
            },
            now,
        )?;
        transaction.commit()?;
        Ok(())
    }
}
