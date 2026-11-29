//! Append-only plan revisions. The task feed carries only the latest revision ID.

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::core::execution::Execution;
use crate::core::task_plan::{Plan, SavedPlan};
use crate::ipc::{Fault, ResponseBody};

use super::todo;

const PAGE_SIZE: u16 = 8;

pub(super) fn latest(connection: &Connection, task_id: &str) -> Result<Option<SavedPlan>, Fault> {
    Ok(connection
        .query_row(
            "SELECT id,run_id,reported_at,plan FROM task_workflows
             WHERE task_id=?1 ORDER BY id DESC LIMIT 1",
            [task_id],
            read,
        )
        .optional()?)
}

pub(super) fn append(
    transaction: &Transaction<'_>,
    run: &Execution,
    plan: &Plan,
    now: i64,
) -> Result<i64, Fault> {
    transaction.execute(
        "INSERT INTO task_workflows(task_id,run_id,reported_at,plan) VALUES(?1,?2,?3,?4)",
        params![run.workstream_id, run.id, now, serde_json::to_string(plan)?],
    )?;
    Ok(transaction.last_insert_rowid())
}

pub(super) fn page(
    connection: &Connection,
    task_id: &str,
    before: Option<i64>,
) -> Result<ResponseBody, Fault> {
    let _ = todo(connection, task_id)?;
    let mut statement = connection.prepare(
        "SELECT id,run_id,reported_at,plan FROM task_workflows
         WHERE task_id=?1 AND (?2 IS NULL OR id<?2)
         ORDER BY id DESC LIMIT ?3",
    )?;
    let mut workflows = statement
        .query_map(params![task_id, before, PAGE_SIZE + 1], read)?
        .collect::<Result<Vec<_>, _>>()?;
    let next = if workflows.len() > usize::from(PAGE_SIZE) {
        workflows.pop();
        workflows.last().map(|workflow| workflow.id)
    } else {
        None
    };
    Ok(ResponseBody::TaskWorkflows { workflows, next })
}

fn read(row: &Row<'_>) -> rusqlite::Result<SavedPlan> {
    Ok(SavedPlan {
        id: row.get(0)?,
        run_id: row.get(1)?,
        reported_at: row.get(2)?,
        plan: super::read_json(row, 3)?.ok_or_else(|| {
            rusqlite::Error::InvalidColumnType(3, "plan".into(), rusqlite::types::Type::Null)
        })?,
    })
}
