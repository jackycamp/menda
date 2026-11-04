//! Bounded initial-change evidence, distinct from a review snapshot or task output.
use crate::core::checkout::{Baseline, InitialChanges};
use crate::git_command as git;
use crate::ipc::Fault;
use serde::Serialize;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path};
const STATUS_LIMIT: usize = 64 * 1024;
const FILE_LIMIT: u64 = 1024 * 1024;
const TOTAL_LIMIT: u64 = 8 * 1024 * 1024;
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Captured {
    status: Vec<u8>,
    staged: Vec<u8>,
    unstaged: Vec<u8>,
    untracked: Vec<Fingerprint>,
}
#[derive(Debug, PartialEq, Eq, Serialize)]
struct Fingerprint {
    path: String,
    kind: &'static str,
    bytes: u64,
    git_blob_hash: String,
}
fn fault(message: impl Into<String>) -> Fault {
    Fault::new("initial_changes", message)
}
fn io(error: std::io::Error) -> Fault {
    fault(error.to_string())
}
pub(super) fn status(path: &Path) -> Result<Vec<u8>, Fault> {
    let bytes = git::run(
        path,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        None,
    )?;
    if bytes.len() > STATUS_LIMIT {
        return Err(fault(
            "initial status exceeds 64 KiB; reduce existing changes before Start",
        ));
    }
    Ok(bytes)
}
fn entries(bytes: &[u8]) -> Result<Vec<&[u8]>, Fault> {
    let mut result = Vec::new();
    let mut records = bytes
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty());
    while let Some(record) = records.next() {
        if record.len() < 4 || record[2] != b' ' {
            return Err(fault("unsupported Git status encoding"));
        }
        result.push(record);
        if record[..2].contains(&b'R') || record[..2].contains(&b'C') {
            let _ = records
                .next()
                .ok_or_else(|| fault("incomplete rename status"))?;
        }
    }
    Ok(result)
}
pub(super) fn summary(bytes: &[u8]) -> Result<InitialChanges, Fault> {
    let mut changes = InitialChanges {
        staged: false,
        unstaged: false,
        untracked: 0,
    };
    for record in entries(bytes)? {
        if &record[..2] == b"??" {
            changes.untracked += 1;
        } else {
            changes.staged |= record[0] != b' ';
            changes.unstaged |= record[1] != b' ';
        }
    }
    Ok(changes)
}
pub(crate) fn capture(path: &Path) -> Result<Captured, Fault> {
    let status = status(path)?;
    if status.len() > STATUS_LIMIT {
        return Err(fault("initial status limit exceeded"));
    }
    let staged = git::run(
        path,
        &[
            "diff",
            "--cached",
            "--binary",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
        ],
        None,
    )?;
    let unstaged = git::run(
        path,
        &[
            "diff",
            "--binary",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
        ],
        None,
    )?;
    let mut untracked = Vec::new();
    let mut total = 0;
    for record in entries(&status)? {
        if &record[..2] != b"??" {
            continue;
        }
        if untracked.len() >= 256 {
            return Err(fault(
                "initial evidence supports at most 256 untracked files",
            ));
        }
        let name = std::str::from_utf8(&record[3..])
            .map_err(|_| fault("untracked file paths must be UTF-8 for initial evidence"))?;
        let relative = Path::new(name);
        if relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(fault("untracked file path is not relative to the checkout"));
        }
        let source = path.join(relative);
        let meta = fs::symlink_metadata(&source).map_err(io)?;
        let (kind, bytes) = if meta.file_type().is_symlink() {
            (
                "symlink",
                fs::read_link(&source)
                    .map_err(io)?
                    .as_os_str()
                    .as_bytes()
                    .to_vec(),
            )
        } else if meta.is_file() {
            if meta.len() > FILE_LIMIT {
                return Err(fault(
                    "an untracked file exceeds the 1 MiB initial-evidence limit",
                ));
            }
            let mut bytes = Vec::new();
            OpenOptions::new()
                .read(true)
                .custom_flags(
                    (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32,
                )
                .open(&source)
                .map_err(io)?
                .take(FILE_LIMIT + 1)
                .read_to_end(&mut bytes)
                .map_err(io)?;
            ("file", bytes)
        } else {
            return Err(fault(
                "unsupported untracked file type; Start did not change the checkout",
            ));
        };
        total += bytes.len() as u64;
        if bytes.len() as u64 > FILE_LIMIT || total > TOTAL_LIMIT {
            return Err(fault("initial untracked evidence exceeds its size limit"));
        }
        let hash = String::from_utf8(git::bytes_input(path, &["hash-object", "--stdin"], &bytes)?)
            .map_err(|_| fault("invalid content hash"))?;
        untracked.push(Fingerprint {
            path: name.into(),
            kind,
            bytes: bytes.len() as u64,
            git_blob_hash: hash.trim().into(),
        });
    }
    let json = serde_json::to_vec(&untracked)?;
    if json.len() > STATUS_LIMIT {
        return Err(fault("untracked initial-evidence manifest exceeds 64 KiB"));
    }
    Ok(Captured {
        status,
        staged,
        unstaged,
        untracked,
    })
}
pub(crate) fn retain(
    root: &Path,
    owner: &str,
    token: &str,
    captured: &Captured,
) -> Result<Baseline, Fault> {
    let directory = root
        .join("artifacts")
        .join(owner)
        .join("pre-existing")
        .join(token);
    let mut directories: Vec<_> = directory.ancestors().take(4).collect();
    directories.reverse();
    for directory in directories {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(directory)
            .or_else(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    Ok(())
                } else {
                    Err(error)
                }
            })
            .map_err(io)?;
        let meta = fs::symlink_metadata(directory).map_err(io)?;
        if !meta.is_dir()
            || meta.file_type().is_symlink()
            || meta.uid() != rustix::process::geteuid().as_raw()
            || meta.mode() & 0o077 != 0
        {
            return Err(fault(
                "initial-evidence directories must be private, owned and not symlinks",
            ));
        }
    }
    let hashes = serde_json::to_vec_pretty(&captured.untracked)?;
    for (name, bytes) in [
        ("status.z", captured.status.as_slice()),
        ("staged.patch", captured.staged.as_slice()),
        ("unstaged.patch", captured.unstaged.as_slice()),
        ("untracked-hashes.json", hashes.as_slice()),
    ] {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(directory.join(name))
            .map_err(io)?;
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(io)?;
    }
    File::open(&directory)
        .and_then(|file| file.sync_all())
        .map_err(io)?;
    Ok(Baseline {
        directory,
        initial_changes: summary(&captured.status)?,
        hash_algorithm: "Git blob object ID; untracked original contents are not copied".into(),
    })
}
