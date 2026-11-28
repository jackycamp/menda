//! Saved presentation positions, independent of task execution and approval revisions.
use serde::{Deserialize, Serialize};

/// Restricts map positions to a practical, overflow-safe world extent.
pub(crate) type HexCell = (i32, i32);

pub(crate) const MAX_COORDINATE: i32 = 1_000_000;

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
