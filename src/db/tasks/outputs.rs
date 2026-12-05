//! Append-only output records. The task feed carries only the latest record ID.

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::core::execution::Execution;
use crate::core::task_output::{Output, SavedOutput};
use crate::ipc::{Fault, ResponseBody};

use super::todo;

const PAGE_SIZE: u16 = 8;

pub(in crate::db) fn append(
    transaction: &Transaction<'_>,
    run: &Execution,
    output: &Output,
    now: i64,
) -> Result<i64, Fault> {
    transaction.execute(
        "INSERT INTO task_outputs(task_id,run_id,reported_at,output) VALUES(?1,?2,?3,?4)",
        params![
            run.workstream_id,
            run.id,
            now,
            serde_json::to_string(output)?
        ],
    )?;
    Ok(transaction.last_insert_rowid())
}

pub(in crate::db) fn page(
    connection: &Connection,
    task_id: &str,
    before: Option<i64>,
) -> Result<ResponseBody, Fault> {
    let _ = todo(connection, task_id)?;
    let mut statement = connection.prepare(
        "SELECT id,run_id,reported_at,output FROM task_outputs
         WHERE task_id=?1 AND (?2 IS NULL OR id<?2)
         ORDER BY id DESC LIMIT ?3",
    )?;
    let mut outputs = statement
        .query_map(params![task_id, before, PAGE_SIZE + 1], read)?
        .collect::<Result<Vec<_>, _>>()?;
    let next = if outputs.len() > usize::from(PAGE_SIZE) {
        outputs.pop();
        outputs.last().map(|output| output.id)
    } else {
        None
    };
    Ok(ResponseBody::TaskOutputs { outputs, next })
}

pub(in crate::db) fn get(
    connection: &Connection,
    task_id: &str,
    output_id: i64,
) -> Result<ResponseBody, Fault> {
    let _ = todo(connection, task_id)?;
    let output = connection
        .query_row(
            "SELECT id,run_id,reported_at,output FROM task_outputs WHERE task_id=?1 AND id=?2",
            params![task_id, output_id],
            read,
        )
        .optional()?
        .ok_or_else(|| Fault::new("not_found", "Task output does not exist."))?;
    Ok(ResponseBody::TaskOutput { output })
}

fn read(row: &Row<'_>) -> rusqlite::Result<SavedOutput> {
    Ok(SavedOutput {
        id: row.get(0)?,
        run_id: row.get(1)?,
        reported_at: row.get(2)?,
        output: super::read_json(row, 3)?.ok_or_else(|| {
            rusqlite::Error::InvalidColumnType(3, "output".into(), rusqlite::types::Type::Null)
        })?,
    })
}
