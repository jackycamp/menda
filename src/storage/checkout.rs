//! Reconcile legacy checkout records without switching branches or starting a workflow.
use super::{Store, read_project, record_change, timestamp, todo};
use crate::core::checkout::State;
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
        "UPDATE tasks SET status=?1,revision=?2,updated_at=?3,checkout=?4 WHERE id=?5",
        params![
            serde_json::to_value(task.status)?.as_str(),
            task.revision,
            task.updated_at,
            serde_json::to_string(&task.checkout)?,
            task.id,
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
