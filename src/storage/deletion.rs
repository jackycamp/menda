//! Hide or purge a task after verifying that its execution has stopped.
use super::{cursor, timestamp, todo};
use crate::core::execution::{Execution, Phase};
use crate::ipc::{Fault, ResponseBody, Todo};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::path::Path;

pub(super) fn check_request(connection: &Connection, request_id: &str) -> Result<(), Fault> {
    let retired: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM retired_requests WHERE request_id=?1)",
        [request_id],
        |row| row.get(0),
    )?;
    if retired {
        return Err(Fault::new(
            "request_retired",
            "The original request belongs to a permanently deleted task.",
        ));
    }
    Ok(())
}

fn uncertain(message: &str) -> Fault {
    Fault::new("delete_uncertain", message)
}
fn stopped(transaction: &Transaction<'_>, task: &Todo) -> Result<(), Fault> {
    let mut statement =
        transaction.prepare("SELECT record,active FROM executions WHERE workstream_id=?1")?;
    for row in statement.query_map([&task.id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
    })? {
        let (json, active) = row?;
        let execution: Execution = serde_json::from_str(&json)?;
        if execution.workstream_id != task.id {
            return Err(uncertain(
                "Execution ownership differs from this task. Keep it for inspection.",
            ));
        }
        match execution.phase {
            ref phase if phase.stopped() && !active => {}
            Phase::LaunchIntended | Phase::Running | Phase::Cancelling => {
                return Err(Fault::new(
                    "delete_active",
                    "Cancel this task first. Delete is available after its execution stops.",
                ));
            }
            _ => {
                return Err(uncertain(
                    "Execution termination is unproven. The task and its ownership must be kept; inspect its blocked reason.",
                ));
            }
        }
    }
    let unexplained: bool = transaction.query_row("SELECT EXISTS(SELECT 1 FROM events WHERE workstream_id=?1 AND event_type IN ('StepStarted','WorkflowStarted')) AND NOT EXISTS(SELECT 1 FROM executions WHERE workstream_id=?1) AND NOT EXISTS(SELECT 1 FROM attempts WHERE workstream_id=?1)", [&task.id], |r| r.get(0))?;
    if unexplained {
        return Err(uncertain(
            "Execution history has no confirmed stopped record. Keep this task for inspection.",
        ));
    }
    let (unfinished, has_retired_workflow): (bool, bool) = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE workstream_id=?1 AND (finished_at IS NULL OR result IS NULL)),
                workflow IS NOT NULL AND workflow!='null'
         FROM tasks WHERE id=?1",
        [&task.id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if unfinished {
        return Err(Fault::new(
            "delete_active",
            "Cancel or wait for this task to stop before deleting it.",
        ));
    }
    if has_retired_workflow {
        return Err(uncertain(
            "A retired workflow does not prove execution stopped. Keep the task for inspection.",
        ));
    }
    if task.status == crate::ipc::protocol::TodoStatus::Running
        || task.status == crate::ipc::protocol::TodoStatus::Cancelling
    {
        return Err(uncertain(
            "The task has no confirmed stopped state. Keep it until execution termination is confirmed.",
        ));
    }
    Ok(())
}
fn release(transaction: &Transaction<'_>, task: &Todo) -> Result<(), Fault> {
    let token = match (&task.checkout, &task.managed) {
        (Some(checkout), None)
            if checkout.owner == task.id
                && checkout.preparation_completed_at.is_some()
                && !matches!(checkout.state, crate::core::checkout::State::Intent) =>
        {
            Some(checkout.token.as_str())
        }
        (None, Some(managed))
            if managed.owner == task.id
                && managed.owned.is_some()
                && !matches!(managed.state, crate::core::workspace::State::Intent) =>
        {
            Some(managed.token.as_str())
        }
        (None, None) if task.execution.as_ref().is_none_or(|run| run.lead.is_some()) => {
            // Keep any old ownership evidence without interpreting retired role results.
            let saved_ownership: bool = transaction.query_row(
                "SELECT production IS NOT NULL AND production!='null' FROM tasks WHERE id=?1",
                [&task.id],
                |row| row.get(0),
            )?;
            if saved_ownership {
                return Err(uncertain(
                    "Workspace ownership is unproven. Keep the task for inspection.",
                ));
            }
            None
        }
        _ => {
            return Err(uncertain(
                "Checkout preparation or workspace ownership is unproven. The task and reservation must be kept for inspection.",
            ));
        }
    };
    let saved: Option<String> = transaction
        .query_row(
            "SELECT token FROM workspace_reservations WHERE workstream_id=?1",
            [&task.id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(saved) = saved {
        if token != Some(saved.as_str()) {
            return Err(uncertain(
                "The workspace reservation differs from the saved task owner. No reservation was released.",
            ));
        }
        let changed = transaction.execute(
            "DELETE FROM workspace_reservations WHERE workstream_id=?1 AND token=?2",
            params![task.id, saved],
        )?;
        if changed != 1 {
            return Err(uncertain(
                "The workspace reservation changed. No reservation was released.",
            ));
        }
    } else if token.is_some()
        && !matches!(
            task.status,
            crate::ipc::protocol::TodoStatus::Completed
                | crate::ipc::protocol::TodoStatus::Cancelled
        )
    {
        return Err(uncertain(
            "The task's workspace reservation is missing. Ownership must be inspected before deletion.",
        ));
    }
    Ok(())
}

fn check_removal(
    transaction: &Transaction<'_>,
    id: &str,
    expected_revision: i64,
) -> Result<(), Fault> {
    let task = todo(transaction, id)?;
    if task.revision != expected_revision {
        return Err(Fault::new(
            "stale_revision",
            "Task changed; inspect its latest revision before deleting",
        ));
    }
    stopped(transaction, &task)?;
    release(transaction, &task)
}

pub(super) fn delete(
    transaction: &Transaction<'_>,
    database_id: &str,
    id: &str,
    expected_revision: i64,
) -> Result<ResponseBody, Fault> {
    check_removal(transaction, id, expected_revision)?;
    let now = timestamp()?;
    transaction.execute(
        "UPDATE tasks SET deleted_at=?1 WHERE id=?2",
        params![now, id],
    )?;
    record_removal(transaction, database_id, id, Some(id), now)
}

pub(super) fn purge(
    transaction: &Transaction<'_>,
    database_id: &str,
    id: &str,
    expected_revision: i64,
) -> Result<ResponseBody, Fault> {
    check_removal(transaction, id, expected_revision)?;
    // These rows do not all have foreign keys. Match their structured task references
    // before removing execution/provisioning IDs needed to identify cached requests.
    transaction.execute(include_str!("retire_task_requests.sql"), [id])?;
    transaction.execute(
        "DELETE FROM requests WHERE request_id IN (SELECT request_id FROM retired_requests)",
        [],
    )?;
    for sql in [
        "DELETE FROM task_outputs WHERE task_id=?1",
        "DELETE FROM task_workflows WHERE task_id=?1",
        "DELETE FROM approval_decisions WHERE workstream_id=?1",
        "DELETE FROM review_snapshots WHERE workstream_id=?1",
        "DELETE FROM executions WHERE workstream_id=?1",
        "DELETE FROM attempts WHERE workstream_id=?1",
        "DELETE FROM provisioning_requests WHERE workstream_id=?1",
        "DELETE FROM map_positions WHERE kind='task' AND entity_id=?1",
        "DELETE FROM events WHERE workstream_id=?1 OR
           (event_type='MapPositionChanged' AND json_extract(payload,'$.placement.target.kind')='task'
             AND json_extract(payload,'$.placement.target.id')=?1)",
        // main_sessions cascades and reservations were released by check_removal.
        "DELETE FROM tasks WHERE id=?1",
    ] {
        transaction.execute(sql, [id])?;
    }
    transaction.execute(
        "INSERT INTO pending_task_artifact_removals(task_id) VALUES(?1)",
        [id],
    )?;
    // A minimal event removes the hex from open maps and keeps the cursor increasing.
    record_removal(transaction, database_id, id, None, timestamp()?)
}

pub(super) fn finish_artifact_removal(
    connection: &Connection,
    root: &Path,
    id: &str,
) -> Result<(), Fault> {
    let cleanup = || -> anyhow::Result<()> {
        let pending: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pending_task_artifact_removals WHERE task_id=?1)",
            [id],
            |row| row.get(0),
        )?;
        if !pending {
            return Ok(());
        }
        crate::paths::remove_task_artifacts(root, id)?;
        connection.execute(
            "DELETE FROM pending_task_artifact_removals WHERE task_id=?1",
            [id],
        )?;
        Ok(())
    };
    cleanup().map_err(|error| {
        Fault::new(
            "delete_artifacts_pending",
            format!("The task was deleted, but its saved files could not be cleaned up. Retry Delete task and data. {error:#}"),
        )
    })
}

pub(super) fn retry_artifact_removals(
    connection: &Connection,
    root: &Path,
) -> rusqlite::Result<()> {
    let ids = {
        let mut query = connection.prepare("SELECT task_id FROM pending_task_artifact_removals")?;
        query
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for id in ids {
        // Keep the durable cleanup entry for later retries if the path is still unavailable.
        if let Err(error) = finish_artifact_removal(connection, root, &id) {
            eprintln!("mendad: {}", error.message);
        }
    }
    Ok(())
}

fn record_removal(
    transaction: &Transaction<'_>,
    database_id: &str,
    id: &str,
    workstream_id: Option<&str>,
    now: i64,
) -> Result<ResponseBody, Fault> {
    let payload = crate::ipc::protocol::EventPayload::Deleted {
        deleted_todo_id: id.into(),
    };
    transaction.execute("INSERT INTO events(id,workstream_id,event_type,timestamp,payload) VALUES(?1,?2,'WorkstreamDeleted',?3,?4)", params![uuid::Uuid::new_v4().to_string(), workstream_id, now, serde_json::to_string(&payload)?])?;
    Ok(ResponseBody::Deleted {
        deleted_todo_id: id.into(),
        cursor: cursor(transaction, database_id)?,
    })
}

#[cfg(test)]
#[path = "deletion_tests.rs"]
mod tests;
