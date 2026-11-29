//! Durable simulation dispatch, attempts, and private per-attempt artifacts.
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use uuid::Uuid;

use super::{Store, record_change, timestamp, todo};
use crate::core::models::{Attempt, AttemptResult, ExecutionMode};
use crate::core::workflow::{Phase, Scenario, Step, Workflow};
use crate::ipc::{Change, Fault, ResponseBody};

fn fault(message: String) -> Fault {
    Fault::new("workflow", message)
}
fn revision(todo: &crate::ipc::Todo, expected: i64) -> Result<(), Fault> {
    if todo.revision != expected {
        return Err(Fault::new(
            "stale_revision",
            "task changed; inspect its current state before acting",
        ));
    }
    Ok(())
}
fn change(transaction: &Transaction<'_>, todo: crate::ipc::Todo) -> Result<Change, Fault> {
    let project = transaction.query_row(
        "SELECT id,name,repo_path,created_at,registration FROM projects WHERE id=?1",
        [&todo.project_id],
        super::read_project,
    )?;
    Ok(Change { project, todo })
}
fn persist(
    transaction: &Transaction<'_>,
    database_id: &str,
    mut todo: crate::ipc::Todo,
    kind: &str,
) -> Result<ResponseBody, Fault> {
    let workflow = todo
        .workflow
        .as_ref()
        .ok_or_else(|| Fault::new("workflow", "workflow missing"))?;
    todo.status = workflow.status();
    todo.revision += 1;
    todo.updated_at = timestamp()?;
    let status = serde_json::to_value(todo.status)?
        .as_str()
        .ok_or_else(|| Fault::new("workflow", "invalid status"))?
        .to_owned();
    transaction.execute(
        "UPDATE tasks SET status=?1,revision=?2,updated_at=?3,workflow=?4,planned=?5 WHERE id=?6",
        params![
            status,
            todo.revision,
            todo.updated_at,
            serde_json::to_string(workflow)?,
            serde_json::to_string(&todo.planned)?,
            todo.id
        ],
    )?;
    record_change(
        transaction,
        database_id,
        kind,
        change(transaction, todo)?,
        timestamp()?,
    )
}
pub(super) fn start(
    transaction: &Transaction<'_>,
    database_id: &str,
    config: &crate::config::Config,
    id: &str,
    expected: i64,
    scenario: Scenario,
) -> Result<ResponseBody, Fault> {
    let mut todo = todo(transaction, id)?;
    revision(&todo, expected)?;
    if todo.status != crate::ipc::protocol::TodoStatus::Todo || todo.workflow.is_some() {
        return Err(Fault::new("invalid_state", "task has already started"));
    }
    todo.validate_supervised_start()
        .map_err(|message| Fault::new("validation", message))?;
    let project = change(transaction, todo.clone())?.project;
    let effective = config.planned(
        &project.repo_path,
        todo.planned.as_ref().map(|p| p.base_branch_choice.as_str()),
    )?;
    if let Some(issue) = &effective.base_branch_issue {
        return Err(Fault::new("base_branch", issue));
    }
    todo.planned = Some(effective.clone());
    todo.workflow = Some(Workflow::new_simulated(
        effective,
        scenario,
        format!("sim-lead-{}", Uuid::new_v4()),
        format!("sim-implement-{}", Uuid::new_v4()),
    ));
    if let Some(workflow) = &mut todo.workflow {
        workflow.started_at = timestamp()?;
    }
    persist(transaction, database_id, todo, "WorkstreamQueued")
}
pub(super) fn control(
    transaction: &Transaction<'_>,
    database_id: &str,
    id: &str,
    expected: i64,
    apply: impl FnOnce(&mut Workflow) -> Result<(), String>,
    kind: &str,
) -> Result<ResponseBody, Fault> {
    let mut todo = todo(transaction, id)?;
    revision(&todo, expected)?;
    apply(
        todo.workflow
            .as_mut()
            .ok_or_else(|| Fault::new("invalid_state", "task has not started"))?,
    )
    .map_err(fault)?;
    persist(transaction, database_id, todo, kind)
}

impl Store {
    pub(crate) fn tick(&mut self) -> Result<Option<ResponseBody>, Fault> {
        if self.mode != ExecutionMode::Simulation {
            return Ok(None);
        }
        let transaction = self.connection.transaction()?;
        let id:Option<String>=transaction.query_row("SELECT id FROM tasks WHERE deleted_at IS NULL AND status IN ('running','queued') ORDER BY (status='running') DESC,updated_at,rowid LIMIT 1",[],|row|row.get(0)).optional()?;
        let Some(id) = id else {
            return Ok(None);
        };
        let mut todo = todo(&transaction, &id)?;
        let workflow = todo
            .workflow
            .as_mut()
            .ok_or_else(|| Fault::new("workflow", "started task has no continuation"))?;
        if let Err(error) = workflow.validate_version() {
            workflow.block(error);
        }
        let kind = match workflow.phase.clone() {
            Phase::Queued { step } => {
                let attempt = Uuid::new_v4().to_string();
                workflow.begin(attempt.clone()).map_err(fault)?;
                let session = match step {
                    Step::Plan | Step::Assess if workflow.effective.resume_sessions => {
                        workflow.lead_session_id.clone()
                    }
                    Step::Implement if workflow.effective.resume_sessions => {
                        workflow.implementation_session_id.clone()
                    }
                    _ => format!("sim-fresh-{}", Uuid::new_v4()),
                };
                let step_json = serde_json::to_string(&step)?;
                let number: i64 = transaction.query_row(
                    "SELECT count(*)+1 FROM attempts WHERE workstream_id=?1 AND step=?2",
                    params![id, step_json],
                    |row| row.get(0),
                )?;
                transaction.execute("INSERT INTO attempts(id,workstream_id,step,pass,attempt_number,session_id,started_at) VALUES(?1,?2,?3,?4,?5,?6,?7)",params![attempt,id,step_json,workflow.revision_round+1,number,session,timestamp()?])?;
                "StepStarted"
            }
            Phase::Running { step, attempt_id } => {
                let outcome = crate::simulation::agent::invoke(
                    workflow,
                    step,
                    &todo.objective,
                    &todo.acceptance,
                );
                let assignment = workflow
                    .assessment
                    .as_ref()
                    .and_then(|a| a.instructions.as_deref())
                    .or_else(|| workflow.plan.as_ref().map(|p| p.assignment.as_str()));
                let context = serde_json::json!({"simulated":true,"attempt_id":attempt_id,"step":step,"pass":workflow.revision_round+1,"objective":todo.objective,"acceptance":todo.acceptance,"assignment":assignment,"human_feedback":workflow.human_feedback,"clarification_history":workflow.clarification_history,"outcome":outcome});
                let artifact = write_artifact(&self.root, &id, &attempt_id, &context);
                let result = match (outcome, artifact.as_ref()) {
                    (Ok(outcome), Ok(_)) => match workflow.finish(
                        &attempt_id,
                        outcome.clone(),
                        format!("sim-review-{}", Uuid::new_v4()),
                    ) {
                        Ok(()) => AttemptResult::Completed { outcome },
                        Err(reason) => {
                            workflow.block(format!("Invalid simulated result: {reason}"));
                            AttemptResult::Invalid { reason }
                        }
                    },
                    (Err(reason), _) => {
                        workflow.block(format!("Invalid simulated result: {reason}"));
                        AttemptResult::Invalid { reason }
                    }
                    (_, Err(reason)) => {
                        let reason = format!("Simulation artifact write failed: {reason}");
                        workflow.block(reason.clone());
                        AttemptResult::Invalid { reason }
                    }
                };
                transaction.execute("UPDATE attempts SET finished_at=?1,result=?2,artifact_path=?3 WHERE id=?4 AND finished_at IS NULL",params![timestamp()?,serde_json::to_string(&result)?,artifact.ok(),attempt_id])?;
                match workflow.phase {
                    Phase::NeedsReview { .. } => "HumanApprovalRequested",
                    Phase::Blocked { .. } => "WorkflowBlocked",
                    _ => "StepCompleted",
                }
            }
            _ => "WorkflowBlocked",
        };
        let response = persist(&transaction, &self.database_id, todo, kind)?;
        transaction.commit()?;
        Ok(Some(response))
    }

    pub(crate) fn interrupt_simulations(&mut self) -> anyhow::Result<()> {
        let ids = {
            let mut statement = self.connection.prepare(
                "SELECT id FROM tasks WHERE status IN ('queued','running') AND deleted_at IS NULL",
            )?;
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for id in ids {
            let transaction = self.connection.transaction()?;
            let mut todo = todo(&transaction, &id).map_err(|f| anyhow::anyhow!("{}", f.message))?;
            if let Some(workflow) = todo.workflow.as_mut() {
                if let Err(error) = workflow.validate_version() {
                    workflow.block(error);
                } else {
                    workflow.interrupt();
                }
            }
            transaction.execute("UPDATE attempts SET finished_at=?1,result=?2 WHERE workstream_id=?3 AND finished_at IS NULL",params![timestamp().map_err(|f|anyhow::anyhow!("{}",f.message))?,serde_json::to_string(&AttemptResult::Interrupted)?,id])?;
            persist(&transaction, &self.database_id, todo, "WorkflowInterrupted")
                .map_err(|f| anyhow::anyhow!("{}", f.message))?;
            transaction.commit()?;
        }
        Ok(())
    }
}

pub(super) fn history(connection: &Connection, id: &str) -> Result<Vec<Attempt>, Fault> {
    let mut statement=connection.prepare("SELECT id,step,pass,attempt_number,session_id,started_at,finished_at,result,artifact_path FROM attempts WHERE workstream_id=?1 ORDER BY rowid")?;
    let rows = statement.query_map([id], |row| {
        Ok(Attempt {
            id: row.get(0)?,
            step: serde_json::from_str(&row.get::<_, String>(1)?).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    1,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?,
            pass: row.get(2)?,
            attempt_number: row.get(3)?,
            session_id: row.get(4)?,
            started_at: row.get(5)?,
            finished_at: row.get(6)?,
            result: super::read_json(row, 7)?,
            artifact_path: row.get(8)?,
        })
    })?;
    super::bounded_rows(rows)
}
fn write_artifact(
    root: &std::path::Path,
    task: &str,
    attempt: &str,
    result: &serde_json::Value,
) -> Result<String, String> {
    if !task.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err("invalid task artifact key".into());
    }
    let relative = std::path::PathBuf::from("artifacts")
        .join(task)
        .join("executions")
        .join(attempt)
        .join("result.json");
    let path = root.join(&relative);
    let bytes = serde_json::to_vec_pretty(result).map_err(|e| e.to_string())?;
    if bytes.len() > 1024 * 1024 {
        return Err("simulated result exceeds artifact limit".into());
    }
    let parent = path.parent().ok_or("artifact parent missing")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .map_err(|e| e.to_string())?;
    if path.exists() {
        let existing = fs::read(&path).map_err(|e| e.to_string())?;
        if existing != bytes {
            return Err("existing attempt artifact differs; refusing overwrite".into());
        }
    } else {
        let temporary = parent.join(format!(".result-{}.tmp", Uuid::new_v4()));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(|e| e.to_string())?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|e| e.to_string())?;
        fs::rename(temporary, &path).map_err(|e| e.to_string())?;
    }
    Ok(relative.to_string_lossy().into_owned())
}
