//! Child session facts from the provider. These facts do not identify plan steps.

use serde::{Deserialize, Serialize};

/// The maximum number of child transitions retained for a single run.
pub(crate) const MAX_OBSERVATIONS: u32 = 128;

/// The transition that the provider recorded for a child session.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Transition {
    Started,
    Completed,
}

/// An exact, typed child session observation, scoped to its lead run by storage.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Observation {
    pub(crate) record_id: String,
    pub(crate) child_id: uuid::Uuid,
    pub(crate) agent_path: String,
    pub(crate) transition: Transition,
}
