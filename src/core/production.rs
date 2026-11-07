//! Production state links native sessions and immutable human checkpoints without simulated identities.
use super::provider::Session;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Production {
    pub(crate) initial_snapshot: String,
    #[serde(default)]
    pub(crate) expected_fingerprint: Option<String>,
    pub(crate) pending_snapshot: Option<String>,
    pub(crate) approved_snapshot: Option<String>,
    pub(crate) review_snapshot: Option<String>,
    pub(crate) review_fingerprint: Option<String>,
    pub(crate) cancellation_requested: bool,
    pub(crate) sessions: Vec<Session>,
}
