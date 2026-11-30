//! Saved task states. Run state is recorded separately.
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
