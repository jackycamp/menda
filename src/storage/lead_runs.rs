//! Durable lead runs and exact session lookup. Task status is independent.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use uuid::Uuid;

use super::super::task_workspace;
use super::{Store, persist, read_project, record_change, timestamp, todo};
use crate::core::execution::{Execution, Lead, Phase, Reset, Spec, Update};
use crate::core::settings::Provider;
use crate::core::task_report::{Report, SavedStatus, WorkflowReport};
use crate::core::workspace::Identity;
use crate::ipc::{Change, Fault, Operation, Request, ResponseBody};
use crate::recovery::{Cleanup, Plan, Step};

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
        "SELECT EXISTS(SELECT 1 FROM executions WHERE active=1 AND kind='autonomous')",
        [],
        |row| row.get(0),
    )?;
    if busy {
        return Err(Fault::new(
            "capacity",
            "Another run is still active or its termination is unproven.",
        ));
    }
    let workspace = task_workspace::resolve(transaction, &task)?;
    ensure_workspace_not_fenced(transaction, &workspace)?;
    let agent = config.agent(Provider::Codex);
    let run_id = Uuid::new_v4().to_string();
    let execution = Execution {
        workstream_id: task.id.clone(),
        launch_token: Uuid::new_v4().to_string(),
        fixture: false,
        kind: Default::default(),
        parent_execution_id: None,
        scenario: None,
        spec: Spec {
            executable: crate::adapters::codex::executable(&agent.command)?,
            arguments: crate::adapters::codex::run_arguments(&agent, &config.codex_run),
            directory: workspace.path.clone(),
            prompt: prompt.to_owned(),
            timeout_seconds: config.step_timeout_seconds,
            output_limit: 8 * 1024 * 1024,
            artifacts: root
                .join("artifacts")
                .join(&task.id)
                .join("executions")
                .join(&run_id),
            permission: config.codex_run.description(),
        },
        lead: Some(Lead {
            provider: Provider::Codex,
            workspace,
            session_id: None,
            start: None,
        }),
        phase: Phase::LaunchIntended,
        process: None,
        cancellation_requested: false,
        intended_at: timestamp()?,
        finished_at: None,
        observation_failures: 0,
        reset: None,
        id: run_id,
    };
    transaction.execute(
        "INSERT INTO executions(id,workstream_id,record,active) VALUES(?1,?2,?3,1)",
        params![execution.id, task.id, serde_json::to_string(&execution)?],
    )?;
    persist(transaction, database, &execution, task.status, "RunQueued")
}

fn ensure_workspace_not_fenced(connection: &Connection, workspace: &Identity) -> Result<(), Fault> {
    let mut statement = connection.prepare(
        "SELECT json_extract(e.record,'$.lead.workspace'), t.title FROM executions e
         JOIN tasks t ON t.id=e.workstream_id
         WHERE json_type(e.record,'$.lead')='object'
           AND json_extract(e.record,'$.phase.phase') IN ('interrupted','finished')
           AND coalesce(json_extract(e.record,'$.phase.stopped'),0)=0",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (prior, title) = row?;
        let prior: Identity = serde_json::from_str(&prior)?;
        let same_directory = prior.device == workspace.device && prior.inode == workspace.inode;
        let overlapping_path =
            prior.path.starts_with(&workspace.path) || workspace.path.starts_with(&prior.path);
        if same_directory || overlapping_path {
            return Err(Fault::new(
                "workspace_fenced",
                format!(
                    "Menda cannot confirm that an earlier run in this workspace stopped. Reset the run in task \"{title}\" to start again."
                ),
            ));
        }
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
    if run.interactive() || !run.phase.active() {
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
    task_workspace::verify(&lead.workspace)?;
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
            Update::StartPoint(start) => {
                let lead = run
                    .lead
                    .as_mut()
                    .ok_or_else(|| Fault::new("execution", "Lead metadata missing."))?;
                lead.start = Some(start);
                "RunStartPointRecorded"
            }
            Update::Observation { failures } => {
                run.observation_failures = failures;
                if failures == 0 {
                    "RunConnectionRestored"
                } else {
                    "RunConnectionRetrying"
                }
            }
            Update::Started(process) => {
                run.process = Some(process);
                if !run.cancellation_requested {
                    run.phase = Phase::Running;
                }
                "RunStarted"
            }
            Update::Attention(state) => {
                let tx = self.connection.transaction()?;
                super::set_attention(&tx, &run.id, state)?;
                persist(
                    &tx,
                    &self.database_id,
                    &run,
                    todo(&tx, &run.workstream_id)?.status,
                    "SessionAttentionChanged",
                )?;
                tx.commit()?;
                return Ok(Some(run));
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
                let transaction = self.connection.transaction()?;
                record_task_report(&transaction, &self.database_id, &run, report)?;
                transaction.commit()?;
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
}
pub(in crate::storage::store) fn record_task_report(
    transaction: &Transaction,
    database: &str,
    run: &Execution,
    report: Report,
) -> Result<ResponseBody, Fault> {
    if run.interactive() && run.phase == Phase::LaunchIntended {
        return Err(Fault::new(
            "registration_pending",
            "The desktop is registering the terminal process.",
        ));
    }
    if !matches!(run.phase, Phase::Running | Phase::Cancelling) || run.lead.is_none() {
        return Err(Fault::new(
            "invalid_state",
            "Only an active lead can submit task reports.",
        ));
    }
    report
        .validate()
        .map_err(|error| Fault::new("validation", error.to_string()))?;
    if matches!(
        &report,
        Report::Status(crate::core::task_report::Status::Blocked(_))
    ) {
        super::set_attention(
            transaction,
            &run.id,
            crate::core::execution::Attention::Waiting,
        )?;
    }
    let mut task = todo(transaction, &run.workstream_id)?;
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
                transaction,
                run,
                &output,
                now,
            )?);
            "TaskOutputReported"
        }
        Report::Step(crate::core::task_report::StepReport::Step { id, state }) => {
            transaction.execute("INSERT INTO task_step_events(task_id,run_id,step_id,state,reported_at) VALUES(?1,?2,?3,?4,?5)",params![task.id,run.id,id,serde_json::to_value(state)?.as_str(),now])?;
            task.latest_step_event_id = Some(transaction.last_insert_rowid());
            "TaskStepReported"
        }
        Report::Workflow(WorkflowReport::SetWorkflow(plan)) => {
            task.latest_workflow_id = Some(super::super::task_workflows::append(
                transaction,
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
        transaction,
        database,
        kind,
        Change {
            project,
            todo: task,
        },
        now,
    )
}

fn ensure_resettable(run: &Execution) -> Result<(), Fault> {
    if run.interactive() {
        return Err(Fault::new(
            "invalid_state",
            "Reset applies only to background agent runs.",
        ));
    }
    if run.phase.active() {
        return Err(Fault::new(
            "invalid_state",
            "This agent run is still active. Stop it first.",
        ));
    }
    if run.reset.is_some() {
        return Err(Fault::new("invalid_state", "This run was already reset."));
    }
    if run.phase.stopped() {
        return Err(Fault::new(
            "invalid_state",
            "This run stopped normally. Reset is not necessary.",
        ));
    }
    if run.process.is_none() {
        return Err(Fault::new(
            "reset_unavailable",
            "Menda did not record a process for this run, so it cannot check that the run stopped.",
        ));
    }
    Ok(())
}

/// Returns the saved response when this request ID already completed a Reset.
fn replayed(
    connection: &Connection,
    request: &Request,
    operation: &str,
) -> Result<Option<ResponseBody>, Fault> {
    let cached = connection
        .query_row(
            "SELECT operation,response FROM requests WHERE request_id=?1",
            [&request.request_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    let Some((saved, response)) = cached else {
        return Ok(None);
    };
    if saved != operation {
        return Err(Fault::new(
            "request_id_conflict",
            "request_id was already used for a different mutation",
        ));
    }
    Ok(Some(serde_json::from_str(&response)?))
}

fn reset_target(request: &Request) -> Result<(&str, &str), Fault> {
    match &request.operation {
        Operation::ResetRun { id, execution_id } => Ok((id, execution_id)),
        _ => Err(Fault::new(
            "internal_error",
            "Reset received a different operation.",
        )),
    }
}

impl Store {
    /// Reads the facts that a Reset must check. This changes nothing.
    pub(crate) fn reset_plan(&mut self, request: &Request) -> Result<Step, Fault> {
        request.validate()?;
        let (id, run_id) = reset_target(request)?;
        let operation = serde_json::to_string(&request.operation)?;
        if let Some(response) = replayed(&self.connection, request, &operation)? {
            return Ok(Step::Replay(response));
        }
        let run = owned(&self.connection, id, run_id)?;
        ensure_resettable(&run)?;
        let (Some(lead), Some(process)) = (&run.lead, &run.process) else {
            return Err(Fault::new("execution", "Lead metadata missing."));
        };
        task_workspace::verify(&lead.workspace)?;
        Ok(Step::Check(Box::new(Plan {
            execution_id: run.id.clone(),
            group: process.group,
            workspace: lead.workspace.path.clone(),
            start: lead.start.clone(),
            phase: run.phase.clone(),
            finished_at: run.finished_at,
        })))
    }

    /// Saves a checked Reset: the run counts as stopped and no longer fences its workspace.
    pub(crate) fn reset_commit(
        &mut self,
        request: &Request,
        plan: &Plan,
        cleanup: Cleanup,
    ) -> Result<ResponseBody, Fault> {
        let (id, run_id) = reset_target(request)?;
        let operation = serde_json::to_string(&request.operation)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(response) = replayed(&transaction, request, &operation)? {
            return Ok(response);
        }
        let mut run = owned(&transaction, id, run_id)?;
        ensure_resettable(&run)?;
        if run.phase != plan.phase || run.finished_at != plan.finished_at {
            return Err(Fault::new(
                "stale_run",
                "The run changed during Reset. Check the latest run state.",
            ));
        }
        let reset = Reset {
            at: timestamp()?,
            stash: cleanup.stash,
            rewind: cleanup.rewind,
        };
        let summary = reset.describe();
        match &mut run.phase {
            Phase::Finished {
                stopped, reason, ..
            }
            | Phase::Interrupted { stopped, reason } => {
                *stopped = true;
                reason.push(' ');
                reason.push_str(&summary);
            }
            _ => return Err(Fault::new("invalid_state", "This run is still active.")),
        }
        run.reset = Some(reset);
        transaction.execute(
            "UPDATE tasks SET task_report=NULL
             WHERE id=?1 AND json_extract(task_report,'$.run_id')=?2",
            params![id, run_id],
        )?;
        let status = todo(&transaction, id)?.status;
        let body = persist(&transaction, &self.database_id, &run, status, "RunReset")?;
        transaction.execute(
            "INSERT INTO requests(request_id,operation,response) VALUES(?1,?2,?3)",
            params![request.request_id, operation, serde_json::to_string(&body)?],
        )?;
        transaction.commit()?;
        Ok(body)
    }
}
