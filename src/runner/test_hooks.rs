//! Test-only fault injection for process observation. Default builds compile this out.
use std::path::Path;
use std::time::Duration;

/// While this file exists in a run directory, process observation and the Reset check fail.
/// The file can hold a base retry delay in milliseconds.
pub(crate) const FAIL_OBSERVATION: &str = ".menda-test-fail-observation";

/// The largest base retry delay that the marker can set. It keeps the backoff arithmetic
/// far from overflow.
const MAX_BASE_DELAY_MS: u64 = 60_000;

/// Fails while the marker exists.
pub(super) fn check(directory: &Path) -> Result<(), String> {
    if directory.join(FAIL_OBSERVATION).exists() {
        return Err("test hook disabled process observation".into());
    }
    Ok(())
}

/// The base retry delay that the marker holds, if any.
pub(super) fn base_delay(directory: &Path) -> Option<Duration> {
    let text = std::fs::read_to_string(directory.join(FAIL_OBSERVATION)).ok()?;
    let milliseconds = text.trim().parse::<u64>().ok()?;
    Some(Duration::from_millis(milliseconds.min(MAX_BASE_DELAY_MS)))
}
