//! Change log rows and cursors.

use std::ops::ControlFlow;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use uuid::Uuid;

use crate::ipc::{Change, Cursor, Fault, ResponseBody};

use super::Error;

pub(super) fn record_change(
    transaction: &Transaction<'_>,
    database_id: &str,
    kind: &str,
    mut change: Change,
    now: i64,
) -> Result<ResponseBody, Fault> {
    change.todo.strip_execution();
    record(
        transaction,
        Some(&change.todo.id),
        kind,
        &serde_json::to_string(&change)?,
        now,
    )?;
    Ok(ResponseBody::Mutation {
        change: Box::new(change),
        cursor: cursor(transaction, database_id)?,
    })
}

pub(crate) fn record(
    transaction: &Transaction<'_>,
    task_id: Option<&str>,
    event_type: &str,
    payload: &str,
    timestamp: i64,
) -> Result<(), Error> {
    transaction.execute(
        "INSERT INTO events(id,workstream_id,event_type,timestamp,payload) VALUES(?1,?2,?3,?4,?5)",
        params![
            Uuid::new_v4().to_string(),
            task_id,
            event_type,
            timestamp,
            payload
        ],
    )?;
    Ok(())
}

pub(super) fn cursor(connection: &Connection, database_id: &str) -> Result<Cursor, Fault> {
    Ok(Cursor {
        database_id: database_id.into(),
        sequence: last_sequence(connection)?,
    })
}

pub(crate) fn last_sequence(connection: &Connection) -> Result<i64, Error> {
    Ok(
        connection.query_row("SELECT coalesce(max(sequence),0) FROM events", [], |row| {
            row.get(0)
        })?,
    )
}

pub(crate) struct Entry {
    pub(crate) sequence: i64,
    pub(crate) id: String,
    pub(crate) task_id: Option<String>,
    pub(crate) event_type: String,
    pub(crate) timestamp: i64,
    pub(crate) payload: String,
}

// Rows arrive in sequence order.
pub(crate) fn replay<E: From<Error>>(
    connection: &Connection,
    after: i64,
    limit: usize,
    mut visit: impl FnMut(Entry) -> Result<ControlFlow<()>, E>,
) -> Result<(), E> {
    let mut statement = connection.prepare("SELECT sequence,id,workstream_id,event_type,timestamp,payload FROM events WHERE sequence>?1 ORDER BY sequence LIMIT ?2").map_err(Error::from)?;
    let entries = statement.query_map(params![after, limit as i64], |row| {
        Ok(Entry {
            sequence: row.get(0)?,
            id: row.get(1)?,
            task_id: row.get(2)?,
            event_type: row.get(3)?,
            timestamp: row.get(4)?,
            payload: row.get(5)?,
        })
    });
    for entry in entries.map_err(Error::from)? {
        if visit(entry.map_err(Error::from)?)?.is_break() {
            break;
        }
    }
    Ok(())
}

pub(crate) struct Receipt {
    pub(crate) operation: String,
    pub(crate) response: String,
}

pub(crate) fn receipt(connection: &Connection, request_id: &str) -> Result<Option<Receipt>, Error> {
    Ok(connection
        .query_row(
            "SELECT operation,response FROM requests WHERE request_id=?1",
            [request_id],
            |row| {
                Ok(Receipt {
                    operation: row.get(0)?,
                    response: row.get(1)?,
                })
            },
        )
        .optional()?)
}

pub(crate) fn save_receipt(
    transaction: &Transaction<'_>,
    request_id: &str,
    operation: &str,
    response: &str,
) -> Result<(), Error> {
    transaction.execute(
        "INSERT INTO requests(request_id,operation,response) VALUES(?1,?2,?3)",
        params![request_id, operation, response],
    )?;
    Ok(())
}
