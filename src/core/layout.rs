//! Saved presentation positions, independent of task execution and approval revisions.
use serde::{Deserialize, Serialize};

/// Axial coordinates on the hex map.
pub type HexCell = (i32, i32);

/// Return the six neighboring cells in axial coordinates.
#[cfg(any(feature = "desktop", test))]
pub fn neighbors((q, r): HexCell) -> impl Iterator<Item = HexCell> {
    [(1, 0), (0, 1), (-1, 1), (-1, 0), (0, -1), (1, -1)]
        .into_iter()
        .map(move |(dq, dr)| (q.saturating_add(dq), r.saturating_add(dr)))
}

#[cfg(any(feature = "desktop", test))]
pub(crate) fn in_bounds((q, r): HexCell) -> bool {
    let bound = -MAX_COORDINATE..=MAX_COORDINATE;
    bound.contains(&q) && bound.contains(&r)
}

/// An empty hex is reserved only when it touches exactly one territory.
#[cfg(any(feature = "desktop", test))]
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

#[cfg(any(feature = "desktop", test))]
pub(crate) const MAX_COORDINATE: i32 = 1_000_000;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Target {
    Project { id: String },
    Task { id: String },
}
#[cfg(any(feature = "desktop", test))]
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
