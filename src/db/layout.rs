//! Placement rows (search itself lives in core/geom.rs).

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, Transaction, params};

use crate::core::geom::{
    HexCell, Placement, Target, in_bounds, next_project, next_task, reserve_owner,
};

use super::Error;

pub(crate) fn list(connection: &Connection) -> Result<Vec<Placement>, Error> {
    let mut query = connection.prepare("SELECT kind,entity_id,x,y,revision,q,r FROM map_positions WHERE kind='project' OR EXISTS(SELECT 1 FROM tasks WHERE tasks.id=entity_id AND deleted_at IS NULL) ORDER BY kind,entity_id")?;
    super::rows::bounded_rows(query.query_map([], |row| {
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

fn read_hex(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Option<HexCell>> {
    Ok(row.get::<_, Option<i32>>(index)?.zip(row.get(index + 1)?))
}

pub(super) fn revise_task(tx: &Transaction<'_>, id: &str) -> Result<Placement, Error> {
    Ok(tx.query_row(
        "UPDATE map_positions SET revision=revision+1 WHERE kind='task' AND entity_id=?1 RETURNING x,y,revision,q,r",
        [id],
        |row| Ok(Placement {
            target: Target::Task { id: id.into() },
            x: row.get(0)?,
            y: row.get(1)?,
            revision: row.get(2)?,
            hex: read_hex(row, 3)?,
        }),
    )?)
}

// The hex backfill runs before migration 14 renames the task table.
pub(super) fn backfill_v12(tx: &Transaction<'_>) -> Result<(), Error> {
    let mut projects = tx.prepare("SELECT id FROM projects ORDER BY rowid")?;
    let mut tasks = tx.prepare(
        "SELECT id FROM todos WHERE project_id=?1 AND deleted_at IS NULL ORDER BY rowid",
    )?;
    for id in projects.query_map([], |r| r.get::<_, String>(0))? {
        let id = id?;
        place_project(tx, &id, None, TaskTable::SchemaTwelve)?;
        for task_id in tasks.query_map([&id], |r| r.get::<_, String>(0))? {
            place_task(tx, &task_id?, &id, None, TaskTable::SchemaTwelve)?;
        }
    }
    Ok(())
}

pub(super) fn project(
    tx: &Transaction<'_>,
    id: &str,
    requested: Option<HexCell>,
) -> Result<(), Error> {
    place_project(tx, id, requested, TaskTable::Current)
}

fn place_project(
    tx: &Transaction<'_>,
    id: &str,
    requested: Option<HexCell>,
    table: TaskTable,
) -> Result<(), Error> {
    let occupied = ownership(tx, None, table)?;
    let target = Target::Project { id: id.into() };
    if let Some(cell) = requested {
        if !in_bounds(cell) {
            return Err(Error::Validation(
                "That hex is outside the map bounds.".into(),
            ));
        }
        if occupied.contains_key(&cell) {
            return Err(Error::HexOccupied);
        }
        if reserve_owner(cell, |neighbor| {
            occupied.get(&neighbor).map(|(owner, _)| owner.as_str())
        })
        .is_some()
        {
            return Err(Error::HexReserved);
        }
        return set(tx, &target, cell);
    }

    set(
        tx,
        &target,
        next_project(occupied.keys()).ok_or(Error::LayoutFull)?,
    )
}

pub(super) fn task(
    tx: &Transaction<'_>,
    id: &str,
    owner: &str,
    requested: Option<HexCell>,
) -> Result<(), Error> {
    place_task(tx, id, owner, requested, TaskTable::Current)
}

fn place_task(
    tx: &Transaction<'_>,
    id: &str,
    owner: &str,
    requested: Option<HexCell>,
    table: TaskTable,
) -> Result<(), Error> {
    let anchor = tx.query_row(
        "SELECT q,r FROM map_positions WHERE kind='project' AND entity_id=?1",
        [owner],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let occupied = ownership(tx, Some(id), table)?;
    let target = Target::Task { id: id.into() };
    if let Some(cell) = requested {
        let anchor_is_free = cell == anchor
            && occupied
                .get(&cell)
                .is_some_and(|(project, task)| project == owner && !task);
        let reserved = reserve_owner(cell, |at| {
            occupied.get(&at).map(|(project, _)| project.as_str())
        });
        if !in_bounds(cell) || (!anchor_is_free && reserved != Some(owner)) {
            return Err(Error::HexNotAvailable);
        }
        return set(tx, &target, cell);
    }
    let mut own_tasks = HashSet::new();
    let mut foreign = HashSet::new();
    for (cell, (project, is_task)) in occupied {
        if project != owner {
            foreign.insert(cell);
        } else if is_task {
            own_tasks.insert(cell);
        }
    }
    let next = next_task(anchor, &own_tasks, &foreign).ok_or(Error::LayoutFull)?;
    set(tx, &target, next)
}

enum TaskTable {
    SchemaTwelve,
    Current,
}

fn ownership(
    tx: &Transaction<'_>,
    ignore_task: Option<&str>,
    table: TaskTable,
) -> Result<HashMap<HexCell, (String, bool)>, Error> {
    let table = match table {
        TaskTable::SchemaTwelve => "todos",
        TaskTable::Current => "tasks",
    };
    let mut query = tx.prepare(&format!(
        "SELECT p.q,p.r,CASE p.kind WHEN 'project' THEN p.entity_id ELSE t.project_id END,p.kind='task'
         FROM map_positions p LEFT JOIN {table} t ON p.kind='task' AND t.id=p.entity_id
         WHERE p.q IS NOT NULL AND (p.kind='project' OR (t.deleted_at IS NULL AND (?1 IS NULL OR t.id<>?1)))
         ORDER BY p.kind='task'"
    ))?;
    let mut cells = HashMap::new();
    for row in query.query_map([ignore_task], |r| {
        Ok(((r.get(0)?, r.get(1)?), (r.get(2)?, r.get(3)?)))
    })? {
        let (cell, owner) = row?;
        cells.insert(cell, owner);
    }
    Ok(cells)
}

fn set(tx: &Transaction<'_>, target: &Target, (q, r): HexCell) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO map_positions(kind,entity_id,x,y,revision,q,r) VALUES(?1,?2,0,0,1,?3,?4)
         ON CONFLICT(kind,entity_id) DO UPDATE SET q=excluded.q,r=excluded.r",
        params![target.kind(), target.id(), q, r],
    )?;
    Ok(())
}
