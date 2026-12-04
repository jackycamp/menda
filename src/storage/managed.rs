//! Reconcile legacy managed worktrees at startup and retain their reservations.
use rusqlite::{Transaction, TransactionBehavior, params};

use super::{Store, read_project, record_change, timestamp, todo};
use crate::core::models::TodoStatus;
use crate::core::workspace::State;
use crate::ipc::{Change, Fault, ResponseBody, Todo};

impl Store {
    pub(super) fn reconcile_managed(&mut self) -> Result<(), Fault> {
        let ids = {
            let mut statement = self
                .connection
                .prepare("SELECT id FROM tasks WHERE managed IS NOT NULL AND deleted_at IS NULL")?;
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for id in ids {
            let mut task = todo(&self.connection, &id)?;
            let managed = task
                .managed
                .as_mut()
                .ok_or_else(|| Fault::new("workspace", "managed record missing"))?;
            let previous = managed.clone();
            match crate::worktrees::reconcile(managed) {
                Ok(owned) => {
                    managed.owned = Some(owned);
                    managed.state = State::Ready;
                }
                Err(error) => {
                    managed.state = State::Blocked {
                        reason: format!(
                            "Workspace reconciliation blocked: {}. Ownership retained; manual intervention required.",
                            error.message
                        ),
                    }
                }
            }
            if *managed != previous {
                let transaction = self
                    .connection
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                persist(&transaction, &self.database_id, task, "WorkspaceReconciled")?;
                transaction.commit()?;
            }
        }
        Ok(())
    }
}

fn persist(
    transaction: &Transaction<'_>,
    database: &str,
    mut task: Todo,
    kind: &str,
) -> Result<ResponseBody, Fault> {
    if task.execution.is_none() && task.status != TodoStatus::Cancelled {
        task.status = TodoStatus::Blocked;
    }
    if let Some(managed) = &task.managed {
        super::reservations::retain_managed(transaction, &task.id, managed)?;
    }
    task.revision += 1;
    task.updated_at = timestamp()?;
    transaction.execute(
        "UPDATE tasks SET status=?6,revision=?1,updated_at=?2,managed=?3,planned=?4 WHERE id=?5",
        params![
            task.revision,
            task.updated_at,
            serde_json::to_string(&task.managed)?,
            serde_json::to_string(&task.planned)?,
            task.id,
            serde_json::to_value(task.status)?.as_str()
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
