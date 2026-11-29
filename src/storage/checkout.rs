//! Reconcile legacy checkout records without switching branches or starting a workflow.
use super::{Store, read_project, record_change, timestamp, todo};
use crate::core::checkout::State;
use crate::core::models::TodoStatus;
use crate::ipc::{Change, Fault, ResponseBody, Todo};
use rusqlite::{Transaction, params};

fn persist(
    transaction: &Transaction<'_>,
    database: &str,
    mut task: Todo,
    kind: &str,
) -> Result<ResponseBody, Fault> {
    task.revision += 1;
    task.updated_at = timestamp()?;
    transaction.execute(
        "UPDATE tasks SET status=?1,revision=?2,updated_at=?3,checkout=?4,planned=?5,workflow=?7,production=?8 WHERE id=?6",
        params![
            serde_json::to_value(task.status)?.as_str(),
            task.revision,
            task.updated_at,
            serde_json::to_string(&task.checkout)?,
            serde_json::to_string(&task.planned)?,
            task.id,
            serde_json::to_string(&task.workflow)?,serde_json::to_string(&task.exec)?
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
    pub(super) fn reconcile_checkouts(&mut self) -> Result<(), Fault> {
        let ids = {
            let mut statement=self.connection.prepare("SELECT id FROM tasks WHERE checkout IS NOT NULL AND deleted_at IS NULL AND status NOT IN ('cancelled','completed') AND (production IS NULL OR production='null')")?;
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for id in ids {
            let mut task = todo(&self.connection, &id)?;
            let checkout = task
                .checkout
                .as_mut()
                .ok_or_else(|| Fault::new("checkout", "checkout record missing"))?;
            let previous = checkout.state.clone();
            checkout.state = if checkout.preparation_completed_at.is_none() {
                State::Blocked{reason:"Interrupted New branch intent has no committed completion proof; manual intervention required. Matching branch names do not establish ownership. No branch was adopted, switched or retried.".into()}
            } else {
                match crate::checkout::reconcile(checkout) {
                    Ok(()) => State::Ready,
                    Err(error) => State::Blocked {
                        reason: format!(
                            "Checkout reconciliation blocked: {}. Original changes and ownership retained.",
                            error.message
                        ),
                    },
                }
            };
            if previous != checkout.state {
                let transaction = self.connection.transaction()?;
                persist(&transaction, &self.database_id, task, "CheckoutReconciled")?;
                transaction.commit()?;
            }
        }
        Ok(())
    }
}
pub(super) fn cancel(
    transaction: &Transaction<'_>,
    database: &str,
    id: &str,
    revision: i64,
) -> Result<ResponseBody, Fault> {
    let mut task = todo(transaction, id)?;
    if task.revision != revision {
        return Err(Fault::new(
            "stale_revision",
            "task changed; inspect the latest revision before Cancel",
        ));
    }
    if task.status == TodoStatus::Cancelled {
        return Err(Fault::new(
            "invalid_state",
            "checkout task is already cancelled",
        ));
    }
    let checkout = task.checkout.as_ref().ok_or_else(|| {
        Fault::new(
            "execution_disabled",
            "normal Cancel applies only to a prepared checkout",
        )
    })?;
    let launched:bool=transaction.query_row("SELECT EXISTS(SELECT 1 FROM executions WHERE workstream_id=?1) OR EXISTS(SELECT 1 FROM attempts WHERE workstream_id=?1)",[id],|row|row.get(0))?;
    if checkout.owner != task.id
        || checkout.preparation_completed_at.is_none()
        || launched
        || task.execution.is_some()
        || task.workflow.is_some()
    {
        return Err(Fault::new(
            "checkout_uncertain",
            "preparation completion is unproven or execution history exists; ownership must remain reserved",
        ));
    }
    transaction.execute(
        "DELETE FROM workspace_reservations WHERE workstream_id=?1",
        [id],
    )?;
    task.status = TodoStatus::Cancelled;
    persist(transaction, database, task, "CheckoutCancelled")
}
