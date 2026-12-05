//! Persist title-only changes.

use rusqlite::{Transaction, params};

use super::{read_project, todo};
use crate::db::clock::timestamp;
use crate::db::feed::record_change;
use crate::ipc::{Change, Fault, ResponseBody};

pub(in crate::db) fn rename(
    transaction: &Transaction<'_>,
    database_id: &str,
    id: &str,
    revision: i64,
    title: &str,
) -> Result<ResponseBody, Fault> {
    let title = title.trim();
    if title.is_empty() {
        return Err(Fault::new("validation", "A task title is required."));
    }
    let mut todo = todo(transaction, id)?;
    if todo.revision != revision {
        return Err(Fault::new(
            "stale_revision",
            "The task changed. Reopen Rename task and try again.",
        ));
    }
    let project = transaction.query_row(
        "SELECT id,name,repo_path,created_at,registration FROM projects WHERE id=?1",
        [&todo.project_id],
        read_project,
    )?;
    let now = timestamp()?;
    todo.title = title.into();
    todo.revision += 1;
    todo.updated_at = now;
    transaction.execute(
        "UPDATE tasks SET title=?1,revision=?2,updated_at=?3 WHERE id=?4",
        params![todo.title, todo.revision, now, todo.id],
    )?;
    record_change(
        transaction,
        database_id,
        "WorkstreamUpdated",
        Change { project, todo },
        now,
    )
}
