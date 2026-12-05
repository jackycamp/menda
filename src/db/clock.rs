//! Read the wall clock as the Unix seconds stored in task and session rows.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::ipc::Fault;

pub(crate) fn timestamp() -> Result<i64, Fault> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_secs()).unwrap_or(i64::MAX))
        .map_err(|error| Fault::new("clock_error", error.to_string()))
}
