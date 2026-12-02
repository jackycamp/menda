//! Durable subprocess intent, cancellation precedence, result persistence, and restart fencing.
#[path = "interactive.rs"]
pub(super) mod interactive;
#[path = "lead_runs.rs"]
mod lead;
pub(super) use lead::{record_task_report, run, session, stop};

use super::{Store, read_project, record_change, task_workspace, timestamp, todo};
use crate::core::execution::{Dispatch, Execution, FixtureScenario, Phase, Spec, Update};
use crate::core::models::{ExecutionMode, TodoStatus};
use crate::ipc::{Change, Fault, ResponseBody, Todo};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use uuid::Uuid;

pub(super) fn prepare(
    transaction: &Transaction<'_>,
    task: &mut Todo,
    root: &std::path::Path,
    scenario: FixtureScenario,
) -> Result<(), Fault> {
    let busy: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM executions WHERE active=1 AND kind='autonomous')",
        [],
        |r| r.get(0),
    )?;
    if busy {
        return Err(Fault::new(
            "capacity",
            "one fixture invocation is already active or uncertain",
        ));
    }
    let managed = task
        .managed
        .as_ref()
        .ok_or_else(|| Fault::new("workspace", "managed workspace missing"))?;
    crate::worktrees::reconcile(managed)?;
    let id = Uuid::new_v4().to_string();
    let token = Uuid::new_v4().to_string();
    let artifacts = root
        .join("artifacts")
        .join(&task.id)
        .join("executions")
        .join(&id);
    let executable = std::env::current_exe().map_err(|e| Fault::new("execution", e.to_string()))?;
    let execution=Execution { id:id.clone(),workstream_id:task.id.clone(),launch_token:token.clone(),fixture:true,kind: Default::default(), parent_execution_id: None, scenario:Some(scenario),lead:None,
        spec:Spec { executable,arguments:vec!["--fixture-child".into(),scenario.name().into(),id.clone(),token.clone(),artifacts.join("fixture-result.json").to_string_lossy().into_owned()],directory:managed.path.clone(),prompt:serde_json::json!({"fixture":true,"execution_id":id,"objective":task.objective,"acceptance":task.acceptance}).to_string(),timeout_seconds:managed.effective.step_timeout_seconds,output_limit:1024*1024,artifacts,permission:"fixed local fixture process; no provider; process-group supervision is not a filesystem sandbox".into() },
        phase:Phase::LaunchIntended,process:None,cancellation_requested:false,intended_at:timestamp()?,finished_at:None,observation_failures:0,reset:None };
    transaction.execute(
        "INSERT INTO executions(id,workstream_id,record,active) VALUES(?1,?2,?3,1)",
        params![execution.id, task.id, serde_json::to_string(&execution)?],
    )?;
    task.execution = Some(execution);
    task.status = TodoStatus::Queued;
    Ok(())
}
pub(super) fn load(connection: &Connection, id: &str) -> Result<Execution, Fault> {
    let json: String = connection
        .query_row("SELECT record FROM executions WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .optional()?
        .ok_or_else(|| Fault::new("not_found", "execution does not exist"))?;
    Ok(serde_json::from_str(&json)?)
}
pub(super) fn owned(
    connection: &Connection,
    id: &str,
    execution_id: &str,
) -> Result<Execution, Fault> {
    let record: Option<String> = connection
        .query_row(
            "SELECT e.record FROM executions e JOIN tasks t ON t.id=e.workstream_id
             WHERE e.id=?1 AND t.id=?2 AND t.deleted_at IS NULL",
            params![execution_id, id],
            |row| row.get(0),
        )
        .optional()?;
    let execution: Execution = serde_json::from_str(
        &record
            .ok_or_else(|| Fault::new("not_found", "Execution does not belong to this task."))?,
    )?;
    if execution.workstream_id != id || execution.id != execution_id {
        return Err(Fault::new(
            "execution",
            "Saved execution identity does not match its owner.",
        ));
    }

    Ok(execution)
}

pub(super) fn history(
    connection: &Connection,
    id: &str,
    after: Option<&str>,
) -> Result<(Vec<Execution>, Option<String>), Fault> {
    let start = if let Some(after) = after {
        connection
            .query_row(
                "SELECT rowid FROM executions WHERE id=?1 AND workstream_id=?2",
                params![after, id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .ok_or_else(|| {
                Fault::new("not_found", "History cursor does not belong to this task.")
            })?
    } else {
        0
    };
    let mut query = connection.prepare(
        "SELECT record FROM executions WHERE workstream_id=?1 AND rowid>?2 ORDER BY rowid",
    )?;
    let mut records: Vec<Execution> = Vec::new();
    let mut size = 0;
    for row in query.query_map(params![id, start], |r| r.get::<_, String>(0))? {
        let record: Execution = serde_json::from_str(&row?)?;
        let bytes = serde_json::to_vec(&record)?.len() + 1;
        if size + bytes > crate::ipc::protocol::MAX_RESPONSE / 2 {
            let previous = records.last().ok_or_else(|| {
                Fault::new(
                    "history_limit",
                    "A saved execution exceeds the history page size.",
                )
            })?;
            let next = previous.id.clone();
            return Ok((records, Some(next)));
        }
        records.push(record);
        size += bytes;
    }
    Ok((records, None))
}
fn persist(
    transaction: &Transaction<'_>,
    database: &str,
    execution: &Execution,
    status: TodoStatus,
    kind: &str,
) -> Result<ResponseBody, Fault> {
    // Preserve unmodeled data in historical rows while recording process state.
    transaction.execute(
        "UPDATE executions SET record=json_set(
             CASE WHEN ?1 IS NULL THEN record ELSE json_set(record,'$.lead',json(?1)) END,
             '$.phase',json(?2), '$.process',json(?3),
             '$.cancellation_requested',json(?4), '$.finished_at',json(?5),
             '$.observation_failures',json(?8), '$.reset',json(?9)),
             active=?6 WHERE id=?7",
        params![
            execution
                .lead
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
            serde_json::to_string(&execution.phase)?,
            serde_json::to_string(&execution.process)?,
            serde_json::to_string(&execution.cancellation_requested)?,
            serde_json::to_string(&execution.finished_at)?,
            if execution.lead.is_some() {
                execution.phase.active()
            } else {
                !execution.phase.stopped()
            },
            execution.id,
            serde_json::to_string(&execution.observation_failures)?,
            serde_json::to_string(&execution.reset)?,
        ],
    )?;
    let attention = match execution.phase {
        Phase::Finished { success: true, .. } => Some(crate::core::execution::Attention::Finished),
        Phase::Finished { .. } | Phase::Interrupted { .. } => {
            Some(crate::core::execution::Attention::Failed)
        }
        _ => None,
    };
    if let Some(attention) = attention {
        set_attention(transaction, &execution.id, attention)?;
    }
    let mut task = todo(transaction, &execution.workstream_id)?;
    task.status = status;
    task.revision += 1;
    task.updated_at = timestamp()?;
    transaction.execute(
        "UPDATE tasks SET status=?1,revision=?2,updated_at=?3 WHERE id=?4",
        params![
            serde_json::to_value(status)?.as_str(),
            task.revision,
            task.updated_at,
            task.id
        ],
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
        timestamp()?,
    )
}
pub(super) fn cancel(
    transaction: &Transaction<'_>,
    database: &str,
    id: &str,
    revision: i64,
    mode: ExecutionMode,
) -> Result<ResponseBody, Fault> {
    if mode != ExecutionMode::FixtureExecution {
        return Err(Fault::new(
            "execution_disabled",
            "Cancel applies only to explicit fixture execution in this delivery",
        ));
    }
    let task = todo(transaction, id)?;
    if task.revision != revision {
        return Err(Fault::new(
            "stale_revision",
            "task changed; inspect the latest state before Cancel",
        ));
    }
    let mut execution = task
        .execution
        .ok_or_else(|| Fault::new("invalid_state", "task has no fixture invocation"))?;
    if task.status == TodoStatus::Cancelled || execution.cancellation_requested {
        return Err(Fault::new(
            "invalid_state",
            "cancellation is already recorded",
        ));
    }
    execution.cancellation_requested = true;
    let status = match execution.phase {
        Phase::Finished { stopped: true, .. } => {
            transaction.execute(
                "DELETE FROM workspace_reservations WHERE workstream_id=?1",
                [id],
            )?;
            TodoStatus::Cancelled
        }
        Phase::Interrupted { .. } | Phase::Finished { stopped: false, .. } => TodoStatus::Blocked,
        _ => {
            execution.phase = Phase::Cancelling;
            TodoStatus::Cancelling
        }
    };
    persist(
        transaction,
        database,
        &execution,
        status,
        "CancellationRequested",
    )
}
impl Store {
    pub(crate) fn dispatch(&mut self) -> Result<crate::core::execution::Dispatch, Fault> {
        let json:Option<String>=self.connection.query_row("SELECT record FROM executions WHERE active=1 AND kind='autonomous' AND (json_extract(record,'$.phase.phase')='launch_intended' OR (json_extract(record,'$.phase.phase')='cancelling' AND json_type(record,'$.process')='null'))",[],|r|r.get(0)).optional()?;
        if let Some(json) = json {
            return Ok(crate::core::execution::Dispatch::Launch(Box::new(
                serde_json::from_str(&json)?,
            )));
        }
        Ok(Dispatch::Idle)
    }
    pub(crate) fn execution_job(
        &mut self,
        id: Option<&str>,
        update: Update,
    ) -> Result<Option<Execution>, Fault> {
        let execution = if let Some(id) = id {
            load(&self.connection, id)?
        } else {
            match self.dispatch()? {
                Dispatch::Launch(execution) => *execution,
                Dispatch::Idle => return Ok(None),
            }
        };
        if matches!(update, Update::Inspect)
            && id.is_some()
            && matches!(execution.phase, Phase::LaunchIntended)
        {
            if let Some(lead) = &execution.lead {
                task_workspace::verify(&lead.workspace)?;
                if lead.workspace.path != execution.spec.directory {
                    return Err(Fault::new(
                        "workspace",
                        "Launch directory does not match the run.",
                    ));
                }
            } else {
                let task = todo(&self.connection, &execution.workstream_id)?;
                let managed = task
                    .managed
                    .as_ref()
                    .ok_or_else(|| Fault::new("workspace", "launch has no managed ownership"))?;
                crate::worktrees::reconcile(managed)?;
                if managed.owner != execution.workstream_id
                    || managed.path != execution.spec.directory
                {
                    return Err(Fault::new(
                        "workspace",
                        "launch specification does not match workspace owner",
                    ));
                }
            }
        }
        if matches!(update, Update::Inspect) {
            return Ok(Some(execution));
        }
        if execution.lead.is_some() {
            return self.lead_update(execution, update);
        }
        let mut execution = execution;
        let transaction = self.connection.transaction()?;
        let (status, kind) = match update {
            Update::Started(process) => {
                execution.process = Some(process);
                if execution.cancellation_requested {
                    execution.phase = Phase::Cancelling;
                    (TodoStatus::Cancelling, "ExecutionSpawnedCancelling")
                } else {
                    execution.phase = Phase::Running;
                    (TodoStatus::Running, "ExecutionStarted")
                }
            }
            Update::Finished {
                success,
                stopped,
                mut reason,
                exit_code,
            } => {
                if execution.cancellation_requested {
                    reason = format!("Cancellation requested. {reason}");
                }
                execution.phase = Phase::Finished {
                    success: success && !execution.cancellation_requested,
                    stopped,
                    reason,
                    exit_code,
                };
                execution.finished_at = Some(timestamp()?);
                let cancelled = execution.cancellation_requested && stopped;
                if cancelled {
                    transaction.execute(
                        "DELETE FROM workspace_reservations WHERE workstream_id=?1",
                        [&execution.workstream_id],
                    )?;
                }
                (
                    if cancelled {
                        TodoStatus::Cancelled
                    } else {
                        TodoStatus::Blocked
                    },
                    "ExecutionFinished",
                )
            }
            Update::Observation { failures } => {
                execution.observation_failures = failures;
                (
                    todo(&transaction, &execution.workstream_id)?.status,
                    if failures == 0 {
                        "ExecutionObservationRestored"
                    } else {
                        "ExecutionObservationRetrying"
                    },
                )
            }
            Update::Inspect => unreachable!("inspection returned before transaction"),
            Update::StartPoint(_)
            | Update::Attention(_)
            | Update::SessionStarted(_)
            | Update::TaskReport(_)
            | Update::Interrupted { .. } => {
                return Err(Fault::new(
                    "execution",
                    "Lead update on a fixture execution.",
                ));
            }
        };
        persist(&transaction, &self.database_id, &execution, status, kind)?;
        transaction.commit()?;
        Ok(Some(execution))
    }
    /// After a clean supervisor exit, complete any lead intent that never spawned.
    pub(crate) fn interrupt_queued_run(&mut self) -> Result<(), Fault> {
        if let Dispatch::Launch(run) = self.dispatch()?
            && run.lead.is_some()
        {
            self.lead_update(
                *run,
                Update::Interrupted {
                    stopped: true,
                    reason: "Daemon shutdown interrupted the run before launch.".into(),
                },
            )?;
        }
        Ok(())
    }

    pub(super) fn interrupt_executions(&mut self) -> Result<(), Fault> {
        let records = {
            let mut stmt = self
                .connection
                .prepare("SELECT record FROM executions WHERE active=1 AND kind='autonomous'")?;
            stmt.query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for record in records {
            let mut execution: Execution = serde_json::from_str(&record)?;
            if matches!(execution.phase, Phase::Interrupted { .. }) {
                // Earlier versions kept interrupted lead runs in the runtime slot.
                if execution.lead.is_some() {
                    self.connection.execute(
                        "UPDATE executions SET active=0 WHERE id=?1",
                        [&execution.id],
                    )?;
                }
                continue;
            }
            let observation = execution
                .process
                .as_ref()
                .map(|p| match rustix::process::Pid::from_raw(p.pid as i32) {
                    Some(pid) => format!(
                        "recorded leader currently observable: {}",
                        rustix::process::test_kill_process(pid).is_ok()
                    ),
                    None => "invalid recorded PID".into(),
                })
                .unwrap_or_else(|| "spawn ownership metadata absent".into());
            execution.phase = Phase::Interrupted {
                stopped: false,
                reason: format!(
                    "The daemon restarted. Menda cannot confirm termination ({observation}). Menda kept ownership and did not start a replacement."
                ),
            };
            execution.finished_at = Some(timestamp()?);
            let transaction = self.connection.transaction()?;
            let (status, kind) = if execution.lead.is_some() {
                (
                    todo(&transaction, &execution.workstream_id)?.status,
                    "RunInterrupted",
                )
            } else {
                (TodoStatus::Blocked, "ExecutionInterrupted")
            };
            persist(&transaction, &self.database_id, &execution, status, kind)?;
            transaction.commit()?;
        }
        Ok(())
    }
}

pub(super) fn set_attention(
    tx: &Transaction,
    id: &str,
    state: crate::core::execution::Attention,
) -> Result<(), Fault> {
    set_attention_at(tx, id, state, crate::core::execution::attention_time())
}
pub(super) fn set_attention_at(
    tx: &Transaction,
    id: &str,
    state: crate::core::execution::Attention,
    observed_at: i64,
) -> Result<(), Fault> {
    tx.execute("UPDATE executions SET attention=?1,attention_observed_at=?3 WHERE id=?2 AND attention_observed_at<=?3",
        params![state.as_str(),id,observed_at.min(crate::core::execution::attention_time())])?;
    Ok(())
}
