//! Bounded native Git calls without inherited repository overrides or shell parsing.
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use uuid::Uuid;

use crate::ipc::Fault;

const OUTPUT_LIMIT: u64 = 1024 * 1024;
const TIME_LIMIT: Duration = Duration::from_secs(10);

struct Capture {
    path: PathBuf,
    file: File,
}
impl Capture {
    fn new() -> Result<Self, Fault> {
        let path = std::env::temp_dir().join(format!("menda-git-{}", Uuid::new_v4()));
        let file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(&path)
            .map_err(io_fault)?;
        Ok(Self { path, file })
    }
    fn bytes(&self) -> Result<Vec<u8>, Fault> {
        let mut bytes = Vec::new();
        File::open(&self.path)
            .map_err(io_fault)?
            .take(OUTPUT_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(io_fault)?;
        if bytes.len() as u64 > OUTPUT_LIMIT {
            return Err(Fault::new("git", "Git output exceeded 1 MiB"));
        }
        Ok(bytes)
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
fn io_fault(error: std::io::Error) -> Fault {
    Fault::new("git", error.to_string())
}

/// Return the canonical root of the working tree that contains the directory.
pub(crate) fn worktree_root(directory: &Path) -> Result<PathBuf, Fault> {
    let mut command = Command::new("git");
    command
        .args([
            "--no-pager",
            "--no-optional-locks",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-C",
        ])
        .arg(directory)
        .args(["rev-parse", "--show-toplevel"]);
    for (key, _) in std::env::vars_os().filter(|(key, _)| key.to_string_lossy().starts_with("GIT_"))
    {
        command.env_remove(key);
    }
    command.env("GIT_TERMINAL_PROMPT", "0");
    let root = String::from_utf8(capture(command)?)
        .map_err(|_| Fault::new("git", "Git metadata must be UTF-8"))?;
    PathBuf::from(root.trim_end_matches(['\n', '\r']))
        .canonicalize()
        .map_err(io_fault)
}

fn capture(mut command: Command) -> Result<Vec<u8>, Fault> {
    let out = Capture::new()?;
    let err = Capture::new()?;
    command
        .stdin(Stdio::null())
        .stdout(out.file.try_clone().map_err(io_fault)?)
        .stderr(err.file.try_clone().map_err(io_fault)?);
    let deadline = Instant::now() + TIME_LIMIT;
    let mut child = command.spawn().map_err(io_fault)?;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None)
                if Instant::now() < deadline
                    && out.file.metadata().map_err(io_fault)?.len() <= OUTPUT_LIMIT
                    && err.file.metadata().map_err(io_fault)?.len() <= OUTPUT_LIMIT =>
            {
                std::thread::sleep(Duration::from_millis(5))
            }
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Fault::new(
                    "git",
                    format!(
                        "Git discovery timed out, exceeded the output limit, or failed ({result:?})"
                    ),
                ));
            }
        }
    };
    if !status.success() {
        return Err(Fault::new(
            "git",
            format!(
                "Native command failed: {}",
                String::from_utf8_lossy(&err.bytes()?).trim()
            ),
        ));
    }
    out.bytes()
}

#[cfg(test)]
#[path = "git_command_tests.rs"]
mod tests;
