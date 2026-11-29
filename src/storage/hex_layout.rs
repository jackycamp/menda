//! Allocate durable Kitty map cells without relocating existing territories.
use crate::core::layout::{HexCell, Target, in_bounds, neighbors, reserve_owner};
use crate::ipc::Fault;
use rusqlite::{Transaction, params};
use std::collections::{HashMap, HashSet};

const PROJECT_SPACING: i32 = 8;

fn distance((q, r): HexCell, (x, y): HexCell) -> i32 {
    let (dq, dr) = (q - x, r - y);
    dq.abs().max(dr.abs()).max((dq + dr).abs())
}

fn full() -> Fault {
    Fault::new(
        "layout_full",
        "No empty hex is available for this territory.",
    )
}

pub(super) fn backfill(tx: &Transaction<'_>) -> Result<(), Fault> {
    let mut projects = tx.prepare("SELECT id FROM projects ORDER BY rowid")?;
    let mut tasks = tx.prepare(
        "SELECT id FROM todos WHERE project_id=?1 AND deleted_at IS NULL ORDER BY rowid",
    )?;
    for id in projects.query_map([], |r| r.get::<_, String>(0))? {
        let id = id?;
        project(tx, &id, None)?;
        for task_id in tasks.query_map([&id], |r| r.get::<_, String>(0))? {
            task(tx, &task_id?, &id, None)?;
        }
    }
    Ok(())
}

pub(super) fn project(
    tx: &Transaction<'_>,
    id: &str,
    requested: Option<HexCell>,
) -> Result<(), Fault> {
    let occupied = ownership(tx, None)?;
    let target = Target::Project { id: id.into() };
    if let Some(cell) = requested {
        if !in_bounds(cell) {
            return Err(Fault::new(
                "validation",
                "That hex is outside the map bounds.",
            ));
        }
        if occupied.contains_key(&cell) {
            return Err(Fault::new(
                "hex_occupied",
                "That hex is occupied. Choose an empty hex.",
            ));
        }
        if reserve_owner(cell, |neighbor| {
            occupied.get(&neighbor).map(|(owner, _)| owner.as_str())
        })
        .is_some()
        {
            return Err(Fault::new(
                "hex_reserved",
                "That hex is reserved for an existing territory.",
            ));
        }
        return set(tx, &target, cell);
    }

    // Rings of well-spaced sites let a second project appear near the first,
    // without reserving the empty land between them against future task growth.
    let candidate = (0_i32..=1_000).find_map(|ring| {
        (-ring..=ring)
            .rev()
            .flat_map(|q| (-ring..=ring).map(move |r| (q, r)))
            .filter(|&site| distance((0, 0), site) == ring)
            .map(|(q, r)| (q * PROJECT_SPACING, r * PROJECT_SPACING))
            .find(|&cell| occupied.keys().all(|&other| distance(cell, other) >= 5))
    });
    set(tx, &target, candidate.ok_or_else(full)?)
}

pub(super) fn task(
    tx: &Transaction<'_>,
    id: &str,
    owner: &str,
    requested: Option<HexCell>,
) -> Result<(), Fault> {
    let anchor = tx.query_row(
        "SELECT q,r FROM map_positions WHERE kind='project' AND entity_id=?1",
        [owner],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let occupied = ownership(tx, Some(id))?;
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
            return Err(Fault::new(
                "hex_not_available",
                "That hex is not available in this territory.",
            ));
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
    let next = next_task(anchor, &own_tasks, &foreign).ok_or_else(full)?;
    set(tx, &target, next)
}

fn ownership(
    tx: &Transaction<'_>,
    ignore_task: Option<&str>,
) -> Result<HashMap<HexCell, (String, bool)>, Fault> {
    let mut query = tx.prepare(
        "SELECT p.q,p.r,CASE p.kind WHEN 'project' THEN p.entity_id ELSE t.project_id END,p.kind='task'
         FROM map_positions p LEFT JOIN todos t ON p.kind='task' AND t.id=p.entity_id
         WHERE p.q IS NOT NULL AND (p.kind='project' OR (t.deleted_at IS NULL AND (?1 IS NULL OR t.id<>?1)))
         ORDER BY p.kind='task'",
    )?;
    let mut cells = HashMap::new();
    for row in query.query_map([ignore_task], |r| {
        Ok(((r.get(0)?, r.get(1)?), (r.get(2)?, r.get(3)?)))
    })? {
        let (cell, owner) = row?;
        cells.insert(cell, owner);
    }
    Ok(cells)
}

fn next_task(
    anchor: HexCell,
    own_tasks: &HashSet<HexCell>,
    foreign: &HashSet<HexCell>,
) -> Option<HexCell> {
    if !own_tasks.contains(&anchor) {
        return Some(anchor);
    }
    own_tasks
        .iter()
        .copied()
        .flat_map(neighbors)
        .filter(|cell| {
            in_bounds(*cell)
                && !own_tasks.contains(cell)
                && !foreign.contains(cell)
                && neighbors(*cell).all(|n| !foreign.contains(&n))
        })
        .min_by_key(|&(q, r)| (distance((q, r), anchor), -q, r))
}

fn set(tx: &Transaction<'_>, target: &Target, (q, r): HexCell) -> Result<(), Fault> {
    tx.execute(
        "UPDATE map_positions SET q=?3,r=?4 WHERE kind=?1 AND entity_id=?2",
        params![target.kind(), target.id(), q, r],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn growing_territory_uses_connected_empty_cells_without_entering_neighboring_territory() {
        let origin = (0, 0);
        let foreign = HashSet::from([(2, 0), (2, 1), (1, 1)]);
        let mut tasks = HashSet::from([origin]);
        for _ in 0..40 {
            let next = next_task(origin, &tasks, &foreign).expect("free frontier");
            assert!(neighbors(next).any(|cell| tasks.contains(&cell)));
            assert!(foreign.iter().all(|&cell| distance(cell, next) >= 2));
            assert!(tasks.insert(next));
        }
        assert_eq!(tasks.len(), 41);
    }

    #[test]
    fn fully_surrounded_territory_cannot_displace_anything() {
        let anchor = (0, 0);
        let foreign = neighbors(anchor).collect();
        assert_eq!(next_task(anchor, &HashSet::from([anchor]), &foreign), None);
    }
}
