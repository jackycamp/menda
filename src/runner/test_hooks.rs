use std::path::Path;
use std::time::Duration;

pub(crate) const FAIL_OBSERVATION: &str = ".menda-test-fail-observation";

const MAX_BASE_DELAY_MS: u64 = 60_000;

pub(super) fn check(directory: &Path) -> Result<(), String> {
    if directory.join(FAIL_OBSERVATION).exists() {
        return Err("test hook disabled process observation".into());
    }
    Ok(())
}

pub(super) fn base_delay(directory: &Path) -> Option<Duration> {
    let text = std::fs::read_to_string(directory.join(FAIL_OBSERVATION)).ok()?;
    let milliseconds = text.trim().parse::<u64>().ok()?;
    Some(Duration::from_millis(milliseconds.min(MAX_BASE_DELAY_MS)))
}
