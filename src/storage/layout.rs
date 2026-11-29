//! Atomic presentation changes; no execution state is written here.
use super::{cursor, timestamp};
use crate::core::layout::{MAX_COORDINATE, Placement, Target};
use crate::ipc::{Fault, ResponseBody};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use uuid::Uuid;

pub(super) fn list(connection: &Connection) -> Result<Vec<Placement>, Fault> {
    let mut query = connection.prepare("SELECT kind,entity_id,x,y,revision,q,r FROM map_positions WHERE kind='project' OR EXISTS(SELECT 1 FROM tasks WHERE tasks.id=entity_id AND deleted_at IS NULL) ORDER BY kind,entity_id")?;
    super::bounded_rows(query.query_map([], |row| {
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

pub(super) fn initialize_project(tx: &Transaction<'_>, id: &str) -> Result<(), Fault> {
    let mut query = tx.prepare("SELECT x,y FROM map_positions WHERE kind='project'")?;
    let occupied = query
        .query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let (x, y) = free_slot(&occupied, (520, 320), (380, 240))?;
    tx.execute(
        "INSERT OR IGNORE INTO map_positions(kind,entity_id,x,y,revision) VALUES('project',?1,?2,?3,1)",
        params![id, x, y],
    )?;
    Ok(())
}
pub(super) fn initialize_task(tx: &Transaction<'_>, id: &str, project: &str) -> Result<(), Fault> {
    let mut query=tx.prepare("SELECT p.x,p.y FROM map_positions p JOIN tasks t ON p.entity_id=t.id WHERE p.kind='task' AND t.project_id=?1 AND t.deleted_at IS NULL")?;
    let occupied = query
        .query_map([project], |r| {
            Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let (x, y) = free_slot(&occupied, (110, 80), (90, 60))?;
    tx.execute(
        "INSERT OR IGNORE INTO map_positions(kind,entity_id,x,y,revision) VALUES('task',?1,?2,?3,1)",
        params![id, x, y],
    )?;
    Ok(())
}
fn free_slot(
    occupied: &[(i32, i32)],
    spacing: (i32, i32),
    extent: (i32, i32),
) -> Result<(i32, i32), Fault> {
    for slot in 0..=occupied.len().saturating_mul(4) + 4 {
        let x = i32::try_from(slot % 3)
            .map_err(|_| Fault::new("layout_full", "map has no free position"))?
            * spacing.0;
        let y = i32::try_from(slot / 3)
            .ok()
            .and_then(|row| row.checked_mul(spacing.1))
            .filter(|y| *y <= MAX_COORDINATE)
            .ok_or_else(|| Fault::new("layout_full", "map has no free position"))?;
        if occupied.iter().all(|&(px, py)| {
            (i64::from(px) - i64::from(x)).abs() >= i64::from(extent.0)
                || (i64::from(py) - i64::from(y)).abs() >= i64::from(extent.1)
        }) {
            return Ok((x, y));
        }
    }
    Err(Fault::new("layout_full", "map has no free position"))
}

type CurrentPlacement = (i32, i32, i64, Option<crate::core::layout::HexCell>);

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

pub(super) fn move_entity(
    tx: &Transaction<'_>,
    database_id: &str,
    target: &Target,
    expected: i64,
    x: i32,
    y: i32,
) -> Result<ResponseBody, Fault> {
    if expected < 1
        || !(-MAX_COORDINATE..=MAX_COORDINATE).contains(&x)
        || !(-MAX_COORDINATE..=MAX_COORDINATE).contains(&y)
    {
        return Err(Fault::new(
            "validation",
            "map coordinates or layout revision are outside their bounds",
        ));
    }
    match target {
        Target::Task { id } => {
            super::todo(tx, id)?;
        }
        Target::Project { id } => {
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [id],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(Fault::new("not_found", "project does not exist"));
            }
        }
    }
    let current: Option<CurrentPlacement> = tx
        .query_row(
            "SELECT x,y,revision,q,r FROM map_positions WHERE kind=?1 AND entity_id=?2",
            params![target.kind(), target.id()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, read_hex(r, 3)?)),
        )
        .optional()?;
    let Some((old_x, old_y, revision, hex)) = current else {
        return Err(Fault::new("not_found", "map position does not exist"));
    };
    if expected != revision {
        return Err(Fault::new(
            "stale_layout",
            "map position changed; inspect it before moving again",
        ));
    }
    let changed = (old_x, old_y) != (x, y);
    let placement = Placement {
        target: target.clone(),
        x,
        y,
        revision: revision + i64::from(changed),
        hex,
    };
    if changed {
        tx.execute(
            "UPDATE map_positions SET x=?3,y=?4,revision=?5 WHERE kind=?1 AND entity_id=?2",
            params![target.kind(), target.id(), x, y, placement.revision],
        )?;
        record_position(tx, placement.clone(), timestamp()?)?;
    }
    Ok(ResponseBody::Layout {
        placement,
        cursor: cursor(tx, database_id)?,
    })
}
