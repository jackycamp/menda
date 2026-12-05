//! An exact snapshot of the committed database and the durable changes after it.

use rusqlite::{Connection, Transaction, params};
use uuid::Uuid;

use crate::ipc::protocol::{EVENT_BATCH, MAX_RESPONSE};
use crate::ipc::{Change, Cursor, Event, Fault, ResponseBody};

use super::layout;
use super::tasks::{projects, todos};

pub(super) fn record_change(
    transaction: &Transaction<'_>,
    database_id: &str,
    kind: &str,
    mut change: Change,
    now: i64,
) -> Result<ResponseBody, Fault> {
    change.todo.strip_execution();
    transaction.execute(
        "INSERT INTO events(id,workstream_id,event_type,timestamp,payload) VALUES(?1,?2,?3,?4,?5)",
        params![
            Uuid::new_v4().to_string(),
            change.todo.id,
            kind,
            now,
            serde_json::to_string(&change)?
        ],
    )?;
    Ok(ResponseBody::Mutation {
        change: Box::new(change),
        cursor: cursor(transaction, database_id)?,
    })
}

pub(super) fn cursor(connection: &Connection, database_id: &str) -> Result<Cursor, Fault> {
    let sequence =
        connection.query_row("SELECT coalesce(max(sequence),0) FROM events", [], |row| {
            row.get(0)
        })?;
    Ok(Cursor {
        database_id: database_id.into(),
        sequence,
    })
}

pub(super) fn snapshot(connection: &Connection, database_id: &str) -> Result<ResponseBody, Fault> {
    Ok(ResponseBody::Snapshot {
        placements: layout::list(connection)?,
        projects: projects(connection)?,
        todos: todos(connection)?,
        cursor: cursor(connection, database_id)?,
    })
}

pub(super) fn events(
    connection: &Connection,
    after: &Cursor,
    high: i64,
) -> Result<ResponseBody, Fault> {
    let mut statement = connection.prepare("SELECT sequence,id,workstream_id,event_type,timestamp,payload FROM events WHERE sequence>?1 ORDER BY sequence LIMIT ?2")?;
    let mut rows = statement.query(params![after.sequence, EVENT_BATCH as i64])?;
    let mut events = Vec::new();
    let mut bytes = 0;
    let mut next = after.clone();
    while let Some(row) = rows.next()? {
        let payload: String = row.get(5)?;
        let mut event = Event {
            sequence: row.get(0)?,
            id: row.get(1)?,
            workstream_id: row.get(2)?,
            event_type: row.get(3)?,
            timestamp: row.get(4)?,
            payload: serde_json::from_str(&payload)?,
        };
        if let crate::ipc::protocol::EventPayload::Todo(change) = &mut event.payload {
            change.todo.strip_execution();
        }
        bytes += serde_json::to_vec(&event)?.len() + 1;
        if bytes > MAX_RESPONSE / 2 {
            break;
        }
        next.sequence = event.sequence;
        events.push(event);
    }
    let more = next.sequence < high;
    Ok(ResponseBody::Events {
        events,
        cursor: next,
        more,
    })
}
