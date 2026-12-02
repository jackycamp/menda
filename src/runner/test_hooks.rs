//! Test-only fault injection for process observation. Default builds compile this out.
use std::path::Path;
use std::time::Duration;

/// While this file exists in a run directory, process observation and the Reset check fail.
/// The file can hold a base retry delay in milliseconds.
pub(crate) const FAIL_OBSERVATION: &str = ".menda-test-fail-observation";

pub(super) const FAILURE: &str = "test hook disabled process observation";

/// Returns `Some` while the marker exists, with the optional base retry delay it holds.
pub(super) fn observation_disabled(directory: &Path) -> Option<Option<Duration>> {
    let text = std::fs::read_to_string(directory.join(FAIL_OBSERVATION)).ok()?;
    Some(text.trim().parse::<u64>().ok().map(Duration::from_millis))
}
