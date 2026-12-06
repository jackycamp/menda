//! Db change rows -> EventPayload; snapshots.

use std::ops::ControlFlow;

use crate::db::Scope;
use crate::db::events::{last_sequence, replay};
use crate::db::layout;
use crate::db::project::projects;
use crate::db::rows::MAX_LISTED_BYTES;
use crate::db::task::todos;
use crate::ipc::{Cursor, EVENT_BATCH, Event, EventPayload, Fault, MAX_RESPONSE, ResponseBody};

const _: () = assert!(
    MAX_LISTED_BYTES == MAX_RESPONSE / 2,
    "the db list limit must stay half of ipc::MAX_RESPONSE"
);

pub(super) fn cursor(scope: &Scope<'_>) -> Result<Cursor, Fault> {
    Ok(Cursor {
        database_id: scope.database_id().into(),
        sequence: last_sequence(scope.transaction())?,
    })
}

pub(super) fn snapshot(scope: &Scope<'_>) -> Result<ResponseBody, Fault> {
    let connection = scope.transaction();
    Ok(ResponseBody::Snapshot {
        placements: layout::list(connection)?,
        projects: projects(connection)?,
        todos: todos(connection)?,
        cursor: cursor(scope)?,
    })
}

pub(super) fn events(scope: &Scope<'_>, after: &Cursor, high: i64) -> Result<ResponseBody, Fault> {
    let mut events = Vec::new();
    let mut bytes = 0;
    let mut next = after.clone();
    replay::<Fault>(scope.transaction(), after.sequence, EVENT_BATCH, |entry| {
        let mut event = Event {
            sequence: entry.sequence,
            id: entry.id,
            task_id: entry.task_id,
            event_type: entry.event_type,
            timestamp: entry.timestamp,
            payload: serde_json::from_str(&entry.payload)?,
        };
        if let EventPayload::Task(change) = &mut event.payload {
            change.todo.strip_execution();
        }
        bytes += serde_json::to_vec(&event)?.len() + 1;
        if bytes > MAX_LISTED_BYTES {
            return Ok(ControlFlow::Break(()));
        }
        next.sequence = event.sequence;
        events.push(event);
        Ok(ControlFlow::Continue(()))
    })?;
    let more = next.sequence < high;
    Ok(ResponseBody::Events {
        events,
        cursor: next,
        more,
    })
}
