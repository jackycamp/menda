//! Saved session records, history pages, attention, and the restart fence for retired runs.
#[path = "interactive.rs"]
pub(super) mod interactive;

use super::{Store, read_project, record_change, task_workspace, timestamp, todo};
use crate::core::execution::{Execution, Phase};
use crate::core::models::TodoStatus;
use crate::ipc::{Change, Fault, ResponseBody};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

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
             '$.cancellation_requested',json(?4), '$.finished_at',json(?5)),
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
            execution.id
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
impl Store {
    /// Fence retired runs that a daemon of an earlier version left active.
    /// Menda does not start a replacement or signal the recorded process.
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
