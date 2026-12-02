//! Task removal hides a task or purges its records, and releases only proven stopped ownership.
use super::{cursor, task_artifacts, timestamp, todo};
use crate::core::execution::{Execution, Phase};
use crate::ipc::{Fault, ResponseBody, Todo};
use rusqlite::{OptionalExtension, Transaction, params};
use std::path::{Path, PathBuf};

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

/// Confirms that a task can leave the map and releases its proven reservation.
fn prepare_removal(
    transaction: &Transaction<'_>,
    id: &str,
    expected_revision: i64,
) -> Result<Todo, Fault> {
    let task = todo(transaction, id)?;
    if task.revision != expected_revision {
        return Err(Fault::new(
            "stale_revision",
            "Task changed; inspect its latest revision before deleting",
        ));
    }
    stopped(transaction, &task)?;
    release(transaction, &task)?;
    Ok(task)
}

fn record_deletion(
    transaction: &Transaction<'_>,
    workstream_id: Option<&str>,
    event_type: &str,
    id: &str,
    now: i64,
) -> Result<(), Fault> {
    let payload = crate::ipc::protocol::EventPayload::Deleted {
        deleted_todo_id: id.into(),
    };
    transaction.execute(
        "INSERT INTO events(id,workstream_id,event_type,timestamp,payload) VALUES(?1,?2,?3,?4,?5)",
        params![
            uuid::Uuid::new_v4().to_string(),
            workstream_id,
            event_type,
            now,
            serde_json::to_string(&payload)?
        ],
    )?;
    Ok(())
}

pub(super) fn delete(
    transaction: &Transaction<'_>,
    database_id: &str,
    id: &str,
    expected_revision: i64,
) -> Result<ResponseBody, Fault> {
    prepare_removal(transaction, id, expected_revision)?;
    let now = timestamp()?;
    transaction.execute(
        "UPDATE tasks SET deleted_at=?1 WHERE id=?2",
        params![now, id],
    )?;
    record_deletion(transaction, Some(id), "WorkstreamDeleted", id, now)?;
    Ok(ResponseBody::Deleted {
        deleted_todo_id: id.into(),
        cursor: cursor(transaction, database_id)?,
    })
}

/// Rows that refer to a task, in an order that satisfies foreign keys.
const PURGED_ROWS: &[&str] = &[
    "DELETE FROM approval_decisions WHERE workstream_id=?1",
    "DELETE FROM review_snapshots WHERE workstream_id=?1",
    "DELETE FROM task_outputs WHERE task_id=?1",
    "DELETE FROM task_workflows WHERE task_id=?1",
    "DELETE FROM task_step_events WHERE task_id=?1",
    "DELETE FROM attempts WHERE workstream_id=?1",
    "DELETE FROM main_sessions WHERE task_id=?1",
    "DELETE FROM provisioning_requests WHERE workstream_id=?1",
    "DELETE FROM workspace_reservations WHERE workstream_id=?1",
    "DELETE FROM executions WHERE workstream_id=?1",
    "DELETE FROM events WHERE workstream_id=?1",
    "DELETE FROM events WHERE workstream_id IS NULL
        AND json_extract(payload,'$.placement.target.kind')='task'
        AND json_extract(payload,'$.placement.target.id')=?1",
    "DELETE FROM map_positions WHERE kind='task' AND entity_id=?1",
    // Idempotency records keep task names and objectives in their saved responses.
    "DELETE FROM requests WHERE instr(operation,json_quote(?1))>0 OR instr(response,json_quote(?1))>0",
    "DELETE FROM tasks WHERE id=?1",
];

/// Removes every saved record of a stopped task. Git worktrees and branches stay on disk.
///
/// The deletion event has no task reference, so it outlives the purge and tells
/// subscribers to remove the task. The task's artifacts move to a tombstone, which
/// the caller discards after commit. Dropping the tombstone puts them back.
pub(super) fn purge(
    transaction: &Transaction<'_>,
    database_id: &str,
    root: &Path,
    id: &str,
    expected_revision: i64,
) -> Result<(ResponseBody, Option<Tombstone>), Fault> {
    let artifacts = task_artifacts(root, id)?;
    prepare_removal(transaction, id, expected_revision)?;
    for statement in PURGED_ROWS {
        transaction.execute(statement, [id])?;
    }
    record_deletion(transaction, None, "WorkstreamPurged", id, timestamp()?)?;
    let body = ResponseBody::Deleted {
        deleted_todo_id: id.into(),
        cursor: cursor(transaction, database_id)?,
    };
    Ok((body, Tombstone::new(artifacts, id)?))
}

const TOMBSTONE_PREFIX: &str = ".purged-";

/// Artifacts of a purged task, moved aside until the purge commits.
pub(super) struct Tombstone {
    original: PathBuf,
    moved: PathBuf,
    committed: bool,
}

impl Tombstone {
    /// Moves the artifacts aside. Returns `None` when the task has no artifacts.
    fn new(original: PathBuf, id: &str) -> Result<Option<Self>, Fault> {
        let moved =
            original.with_file_name(format!("{TOMBSTONE_PREFIX}{id}-{}", uuid::Uuid::new_v4()));
        match std::fs::rename(&original, &moved) {
            Ok(()) => Ok(Some(Self {
                original,
                moved,
                committed: false,
            })),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Fault::new(
                "purge_files",
                format!(
                    "Could not move {} aside, so the task was kept: {error}",
                    original.display()
                ),
            )),
        }
    }

    /// Removes the artifacts after the purge commits. A failure is logged, and the
    /// startup sweep removes the tombstone later.
    pub(super) fn discard(mut self) {
        self.committed = true;
        remove_tombstone(&self.moved);
    }
}

impl Drop for Tombstone {
    fn drop(&mut self) {
        if !self.committed
            && let Err(error) = std::fs::rename(&self.moved, &self.original)
        {
            eprintln!(
                "mendad: could not restore {} to {}: {error}",
                self.moved.display(),
                self.original.display()
            );
        }
    }
}

fn remove_tombstone(path: &Path) {
    if let Err(error) = std::fs::remove_dir_all(path) {
        eprintln!(
            "mendad: could not remove purged artifacts {}: {error}",
            path.display()
        );
    }
}

/// Returns the task ID in a tombstone name `.purged-<id>-<uuid>`.
fn tombstone_task(name: &str) -> Option<&str> {
    let rest = name.strip_prefix(TOMBSTONE_PREFIX)?;
    let (id, suffix) = rest.split_at_checked(rest.len().checked_sub(37)?)?;
    let suffix = suffix.strip_prefix('-')?;
    (!id.is_empty() && uuid::Uuid::try_parse(suffix).is_ok()).then_some(id)
}

/// Resolves tombstones that an earlier purge left behind.
///
/// A purge can stop between its rename and its commit. Then the task still exists,
/// so the sweep asks the database before it removes anything:
/// - No task row: the purge committed, so the sweep removes the tombstone.
/// - A task row and no artifacts directory: the sweep puts the tombstone back.
/// - Otherwise the sweep logs the case and keeps the tombstone.
pub(super) fn sweep_purged(connection: &rusqlite::Connection, root: &Path) {
    let Ok(entries) = std::fs::read_dir(root.join("artifacts")) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name
            .to_str()
            .filter(|name| name.starts_with(TOMBSTONE_PREFIX))
        else {
            continue;
        };
        let path = entry.path();
        let Some(id) = tombstone_task(name) else {
            eprintln!("mendad: kept unrecognized tombstone {}", path.display());
            continue;
        };
        let task = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1)",
            [id],
            |row| row.get::<_, bool>(0),
        );
        let original = task_artifacts(root, id);
        match (task, original) {
            (Ok(false), _) => remove_tombstone(&path),
            (Ok(true), Ok(original)) if !original.exists() => {
                if let Err(error) = std::fs::rename(&path, &original) {
                    eprintln!(
                        "mendad: could not restore {} to {}: {error}",
                        path.display(),
                        original.display()
                    );
                }
            }
            _ => eprintln!(
                "mendad: kept tombstone {} because its task state is uncertain",
                path.display()
            ),
        }
    }
}

#[cfg(test)]
#[path = "deletion_tests.rs"]
mod tests;
