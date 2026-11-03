//! Lifecycle states shared by records and the workflow.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TodoStatus {
    Todo,
    Queued,
    Running,
    Blocked,
    NeedsReview,
    Completed,
    Cancelling,
    Cancelled,
}
