//! Placement rows, the saved map view, window and task menu (search itself lives in core/geom.rs).

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::core::geom::{
    HexCell, MapView, Placement, Target, TaskMenuState, WindowState, in_bounds, next_project,
    next_task, reserve_owner,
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

pub(crate) fn view(connection: &Connection) -> Result<Option<MapView>, Error> {
    Ok(connection
        .query_row(
            "SELECT center_x,center_y,scale,cursor_q,cursor_r,cursor_shown FROM map_view WHERE id=1",
            [],
            |row| {
                Ok(MapView {
                    center: (row.get(0)?, row.get(1)?),
                    scale: row.get(2)?,
                    cursor: (row.get(3)?, row.get(4)?),
                    cursor_shown: row.get(5)?,
                })
            },
        )
        .optional()?)
}

pub(crate) fn save_view(tx: &Transaction<'_>, view: &MapView) -> Result<(), Error> {
    if !view.is_valid() {
        return Err(Error::Validation(
            "The map view needs a position and a cursor inside the map bounds, and a positive zoom.".into(),
        ));
    }
    let MapView {
        center: (x, y),
        scale,
        cursor: (q, r),
        cursor_shown,
    } = *view;
    tx.execute(
        "INSERT INTO map_view(id,center_x,center_y,scale,cursor_q,cursor_r,cursor_shown) VALUES(1,?1,?2,?3,?4,?5,?6)
         ON CONFLICT(id) DO UPDATE SET center_x=excluded.center_x,center_y=excluded.center_y,scale=excluded.scale,
         cursor_q=excluded.cursor_q,cursor_r=excluded.cursor_r,cursor_shown=excluded.cursor_shown",
        params![x, y, scale, q, r, cursor_shown],
    )?;
    Ok(())
}

pub(crate) fn window(connection: &Connection) -> Result<Option<WindowState>, Error> {
    Ok(connection
        .query_row(
            "SELECT width,height,x,y,maximized FROM window_state WHERE id=1",
            [],
            |row| {
                Ok(WindowState {
                    size: (row.get(0)?, row.get(1)?),
                    position: row.get::<_, Option<f32>>(2)?.zip(row.get(3)?),
                    maximized: row.get(4)?,
                })
            },
        )
        .optional()?)
}

pub(crate) fn save_window(tx: &Transaction<'_>, window: &WindowState) -> Result<(), Error> {
    if !window.is_valid() {
        return Err(Error::Validation(
            "The window needs a size from 1 to 100000 points and a position within 100000 points of the origin.".into(),
        ));
    }
    let WindowState {
        size: (width, height),
        position,
        maximized,
    } = *window;
    let (x, y) = position.unzip();
    tx.execute(
        "INSERT INTO window_state(id,width,height,x,y,maximized) VALUES(1,?1,?2,?3,?4,?5)
         ON CONFLICT(id) DO UPDATE SET width=excluded.width,height=excluded.height,x=excluded.x,y=excluded.y,
         maximized=excluded.maximized",
        params![width, height, x, y, maximized],
    )?;
    Ok(())
}

pub(crate) fn task_menu(connection: &Connection) -> Result<Option<TaskMenuState>, Error> {
    Ok(connection
        .query_row(
            "SELECT x,y,width,height,menu_width,menu_height,terminal_width,terminal_height
             FROM task_menu_state WHERE id=1",
            [],
            |row| {
                Ok(TaskMenuState {
                    position: (row.get(0)?, row.get(1)?),
                    size: (row.get(2)?, row.get(3)?),
                    menu_size: row.get::<_, Option<f32>>(4)?.zip(row.get(5)?),
                    terminal_size: row.get::<_, Option<f32>>(6)?.zip(row.get(7)?),
                })
            },
        )
        .optional()?)
}

pub(crate) fn save_task_menu(tx: &Transaction<'_>, task_menu: &TaskMenuState) -> Result<(), Error> {
    if !task_menu.is_valid() {
        return Err(Error::Validation(
            "The task menu needs sizes from 1 to 100000 points and a position within 100000 points of the origin.".into(),
        ));
    }
    let TaskMenuState {
        position: (x, y),
        size: (width, height),
        menu_size,
        terminal_size,
    } = *task_menu;
    let (menu_width, menu_height) = menu_size.unzip();
    let (terminal_width, terminal_height) = terminal_size.unzip();
    tx.execute(
        "INSERT INTO task_menu_state(id,x,y,width,height,menu_width,menu_height,terminal_width,terminal_height)
         VALUES(1,?1,?2,?3,?4,?5,?6,?7,?8)
         ON CONFLICT(id) DO UPDATE SET x=excluded.x,y=excluded.y,width=excluded.width,height=excluded.height,
         menu_width=excluded.menu_width,menu_height=excluded.menu_height,
         terminal_width=excluded.terminal_width,terminal_height=excluded.terminal_height",
        params![x, y, width, height, menu_width, menu_height, terminal_width, terminal_height],
    )?;
    Ok(())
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

#[must_use = "record the placement event"]
pub(crate) struct Moved {
    pub(crate) placement: Placement,
    pub(crate) timestamp: i64,
}

pub(crate) fn move_task(
    tx: &Transaction<'_>,
    id: &str,
    from: HexCell,
    to: HexCell,
) -> Result<Moved, Error> {
    let (owner, saved) = tx
        .query_row(
            "SELECT t.project_id,p.q,p.r FROM tasks t
             LEFT JOIN map_positions p ON p.kind='task' AND p.entity_id=t.id
             WHERE t.id=?1 AND t.deleted_at IS NULL",
            [id],
            |row| Ok((row.get::<_, String>(0)?, read_hex(row, 1)?)),
        )
        .optional()?
        .ok_or(Error::NotFound("The task no longer exists."))?;
    if saved != Some(from) {
        return Err(Error::StaleRevision("The task is no longer at that hex."));
    }
    if to == from {
        return Err(Error::Validation("The task is already at that hex.".into()));
    }
    task(tx, id, &owner, Spot::At(to))?;
    Ok(Moved {
        placement: revise_task(tx, id)?,
        timestamp: super::rows::timestamp()?,
    })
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
            place_task(
                tx,
                &task_id?,
                &id,
                Spot::NearAnchor,
                TaskTable::SchemaTwelve,
            )?;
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

#[derive(Clone, Copy)]
pub(crate) enum Spot<'a> {
    NearAnchor,
    At(HexCell),
    NearTask(&'a str),
}

pub(super) fn task(
    tx: &Transaction<'_>,
    id: &str,
    owner: &str,
    spot: Spot<'_>,
) -> Result<(), Error> {
    place_task(tx, id, owner, spot, TaskTable::Current)
}

fn place_task(
    tx: &Transaction<'_>,
    id: &str,
    owner: &str,
    spot: Spot<'_>,
    table: TaskTable,
) -> Result<(), Error> {
    let anchor = tx.query_row(
        "SELECT q,r FROM map_positions WHERE kind='project' AND entity_id=?1",
        [owner],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let occupied = ownership(tx, Some(id), table)?;
    let target = Target::Task { id: id.into() };
    let origin = match spot {
        Spot::At(cell) => return place_at(tx, &target, cell, owner, anchor, &occupied),
        Spot::NearAnchor => anchor,
        Spot::NearTask(task) => tx
            .query_row(
                "SELECT q,r FROM map_positions WHERE kind='task' AND entity_id=?1",
                [task],
                |row| read_hex(row, 0),
            )
            .optional()?
            .flatten()
            .unwrap_or(anchor),
    };
    let mut own_tasks = HashSet::new();
    let mut foreign = HashSet::new();
    for (cell, (project, is_task)) in occupied {
        if project != owner {
            foreign.insert(cell);
        } else if is_task {
            own_tasks.insert(cell);
        }
    }
    let next = next_task(anchor, origin, &own_tasks, &foreign).ok_or(Error::LayoutFull)?;
    set(tx, &target, next)
}

fn place_at(
    tx: &Transaction<'_>,
    target: &Target,
    cell: HexCell,
    owner: &str,
    anchor: HexCell,
    occupied: &HashMap<HexCell, (String, bool)>,
) -> Result<(), Error> {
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
    set(tx, target, cell)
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
