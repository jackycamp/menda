//! Read stable map placements and record changes to their hex coordinates.
pub(super) mod hex;

use crate::core::layout::{Placement, Target};
use crate::ipc::Fault;
use rusqlite::{Connection, Transaction, params};
use uuid::Uuid;

pub(super) fn list(connection: &Connection) -> Result<Vec<Placement>, Fault> {
    let mut query = connection.prepare("SELECT kind,entity_id,x,y,revision,q,r FROM map_positions WHERE kind='project' OR EXISTS(SELECT 1 FROM tasks WHERE tasks.id=entity_id AND deleted_at IS NULL) ORDER BY kind,entity_id")?;
    super::store::bounded_rows(query.query_map([], |row| {
        let id = row.get(1)?;
        Ok(Placement {
            target: if row.get::<_, String>(0)? == "project" {
                Target::Project { id }
            } else {
                Target::Task { id }
            },
            x: row.get(2)?,
            y: row.get(3)?,
            revision: row.get(4)?,
            hex: read_hex(row, 5)?,
        })
    })?)
}

fn read_hex(
    row: &rusqlite::Row<'_>,
    index: usize,
) -> rusqlite::Result<Option<crate::core::layout::HexCell>> {
    Ok(row.get::<_, Option<i32>>(index)?.zip(row.get(index + 1)?))
}

pub(super) fn record_hex_change(tx: &Transaction<'_>, id: &str, now: i64) -> Result<(), Fault> {
    let placement = tx.query_row(
        "UPDATE map_positions SET revision=revision+1 WHERE kind='task' AND entity_id=?1 RETURNING x,y,revision,q,r",
        [id],
        |row| Ok(Placement {
            target: Target::Task { id: id.into() },
            x: row.get(0)?,
            y: row.get(1)?,
            revision: row.get(2)?,
            hex: read_hex(row, 3)?,
        }),
    )?;
    record_position(tx, placement, now)
}

fn record_position(tx: &Transaction<'_>, placement: Placement, now: i64) -> Result<(), Fault> {
    tx.execute(
        "INSERT INTO events(id,workstream_id,event_type,timestamp,payload) VALUES(?1,NULL,'MapPositionChanged',?2,?3)",
        params![Uuid::new_v4().to_string(), now, serde_json::to_string(&crate::ipc::protocol::EventPayload::Layout { placement })?],
    )?;
    Ok(())
}
