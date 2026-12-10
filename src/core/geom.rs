//! HexCell, territories, placement search, the saved map view, window and task menu (no SQL).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

/// Axial coordinates on the hex map.
pub type HexCell = (i32, i32);

/// Yields the six adjacent cells in a fixed order.
///
/// Coordinates saturate at the `i32` limits instead of wrapping.
pub fn neighbors((q, r): HexCell) -> impl Iterator<Item = HexCell> {
    [(1, 0), (0, 1), (-1, 1), (-1, 0), (0, -1), (1, -1)]
        .into_iter()
        .map(move |(dq, dr)| (q.saturating_add(dq), r.saturating_add(dr)))
}

pub(crate) fn in_bounds((q, r): HexCell) -> bool {
    let bound = -MAX_COORDINATE..=MAX_COORDINATE;
    bound.contains(&q) && bound.contains(&r)
}

// An empty hex is reserved only when it touches exactly one territory.
pub(crate) fn reserve_owner<T: Copy + Eq>(
    cell: HexCell,
    owner_at: impl Fn(HexCell) -> Option<T>,
) -> Option<T> {
    if !in_bounds(cell) || owner_at(cell).is_some() {
        return None;
    }
    let mut adjacent = neighbors(cell).filter_map(owner_at);
    let first = adjacent.next()?;
    adjacent.all(|owner| owner == first).then_some(first)
}

const MAX_COORDINATE: i32 = 1_000_000;
// In-bounds hex centers lie within 1.7 * MAX_COORDINATE basis units of the origin on each axis.
const MAX_CENTER: f32 = 2.0 * MAX_COORDINATE as f32;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Target {
    Project { id: String },
    Task { id: String },
}
impl Target {
    pub(crate) fn id(&self) -> &str {
        match self {
            Self::Project { id } | Self::Task { id } => id,
        }
    }
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Project { .. } => "project",
            Self::Task { .. } => "task",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Placement {
    pub(crate) target: Target,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) revision: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) hex: Option<HexCell>,
}

// The center is in hex basis units and the scale is the hex radius in points.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct MapView {
    pub(crate) center: (f32, f32),
    pub(crate) scale: f32,
    pub(crate) cursor: HexCell,
    pub(crate) cursor_shown: bool,
}

impl MapView {
    pub(crate) fn is_valid(&self) -> bool {
        let (x, y) = self.center;
        let bound = -MAX_CENTER..=MAX_CENTER;
        bound.contains(&x)
            && bound.contains(&y)
            && self.scale.is_finite()
            && self.scale > 0.0
            && in_bounds(self.cursor)
    }
}

const MAX_SAVED_EXTENT: f32 = 100_000.0;

fn valid_extent((width, height): (f32, f32)) -> bool {
    let extent = 1.0..=MAX_SAVED_EXTENT;
    extent.contains(&width) && extent.contains(&height)
}

fn valid_position((x, y): (f32, f32)) -> bool {
    let bound = -MAX_SAVED_EXTENT..=MAX_SAVED_EXTENT;
    bound.contains(&x) && bound.contains(&y)
}

// Logical points at egui zoom 1: the inner size and the outer top-left corner.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct WindowState {
    pub(crate) size: (f32, f32),
    pub(crate) position: Option<(f32, f32)>,
    pub(crate) maximized: bool,
}

impl WindowState {
    pub(crate) fn is_valid(&self) -> bool {
        valid_extent(self.size) && self.position.is_none_or(valid_position)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct TaskMenuState {
    pub(crate) position: (f32, f32),
    pub(crate) size: (f32, f32),
    pub(crate) menu_size: Option<(f32, f32)>,
    pub(crate) terminal_size: Option<(f32, f32)>,
}

impl TaskMenuState {
    pub(crate) fn is_valid(&self) -> bool {
        valid_position(self.position)
            && valid_extent(self.size)
            && self.menu_size.is_none_or(valid_extent)
            && self.terminal_size.is_none_or(valid_extent)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SavedLayout {
    pub(crate) view: Option<MapView>,
    pub(crate) window: Option<WindowState>,
    pub(crate) task_menu: Option<TaskMenuState>,
}

const PROJECT_SPACING: i32 = 8;

fn distance((q, r): HexCell, (x, y): HexCell) -> i32 {
    let (dq, dr) = (q - x, r - y);
    dq.abs().max(dr.abs()).max((dq + dr).abs())
}

// Rings of well-spaced sites let a second project appear near the first,
// without reserving the empty land between them against future task growth.
pub(crate) fn next_project<'a>(
    occupied: impl Iterator<Item = &'a HexCell> + Clone,
) -> Option<HexCell> {
    (0_i32..=1_000).find_map(|ring| {
        (-ring..=ring)
            .rev()
            .flat_map(|q| (-ring..=ring).map(move |r| (q, r)))
            .filter(|&site| distance((0, 0), site) == ring)
            .map(|(q, r)| (q * PROJECT_SPACING, r * PROJECT_SPACING))
            .find(|&cell| occupied.clone().all(|&other| distance(cell, other) >= 5))
    })
}

pub(crate) fn next_task(
    anchor: HexCell,
    origin: HexCell,
    own_tasks: &HashSet<HexCell>,
    foreign: &HashSet<HexCell>,
) -> Option<HexCell> {
    let free_anchor = (!own_tasks.contains(&anchor)).then_some(anchor);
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
        .chain(free_anchor)
        .min_by_key(|&(q, r)| (distance((q, r), origin), -q, r))
}

pub(crate) fn nearest_cell(q: f64, r: f64) -> HexCell {
    let s = -q - r;
    let (round_q, round_r, round_s) = (q.round(), r.round(), s.round());
    let (dq, dr, ds) = (
        (round_q - q).abs(),
        (round_r - r).abs(),
        (round_s - s).abs(),
    );
    let (q, r) = if dq > dr && dq > ds {
        (-round_r - round_s, round_r)
    } else if dr > ds {
        (round_q, -round_q - round_s)
    } else {
        (round_q, round_r)
    };
    (q as i32, r as i32)
}

// The small offsets break ties where the line runs along a hex edge.
pub(crate) fn hex_line(from: HexCell, to: HexCell) -> impl Iterator<Item = HexCell> {
    let steps = distance(from, to);
    let (dq, dr) = (f64::from(to.0 - from.0), f64::from(to.1 - from.1));
    (0..=steps).map(move |step| {
        let share = f64::from(step) / f64::from(steps.max(1));
        let (q, r) = nearest_cell(dq * share + 1e-6, dr * share + 2e-6);
        (from.0 + q, from.1 + r)
    })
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
            let next = next_task(origin, origin, &tasks, &foreign).expect("free frontier");
            assert!(neighbors(next).any(|cell| tasks.contains(&cell)));
            assert!(foreign.iter().all(|&cell| distance(cell, next) >= 2));
            assert!(tasks.insert(next));
        }
        assert_eq!(tasks.len(), 41);
    }

    #[test]
    fn a_task_takes_the_allowed_free_hex_nearest_its_origin() {
        let anchor = (0, 0);
        let tasks = HashSet::from([anchor, (-1, 0), (-2, 0)]);
        let none = HashSet::new();
        assert_eq!(next_task(anchor, anchor, &tasks, &none), Some((1, -1)));
        assert_eq!(next_task(anchor, (-2, 0), &tasks, &none), Some((-1, -1)));
        let foreign = HashSet::from([(-1, -2)]);
        assert_eq!(next_task(anchor, (-2, 0), &tasks, &foreign), Some((-2, 1)));
        let without_anchor = HashSet::from([(-1, 0), (-2, 0)]);
        assert_eq!(
            next_task(anchor, anchor, &without_anchor, &none),
            Some(anchor)
        );
        assert_eq!(
            next_task(anchor, (-2, 0), &without_anchor, &none),
            Some((-1, -1))
        );
    }

    #[test]
    fn fully_surrounded_territory_cannot_displace_anything() {
        let anchor = (0, 0);
        let foreign = neighbors(anchor).collect();
        assert_eq!(
            next_task(anchor, anchor, &HashSet::from([anchor]), &foreign),
            None
        );
    }
}
