//! Create legacy managed worktrees with the ownership records that startup checks.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::core::workspace::{Managed, Owned};
use crate::git_command as git;
use crate::ipc::Fault;

use super::{
    Completion, branch_ref, fault, inspect_ownership, io, lock_reason, metadata_text,
    private_directory, repository, token_ref,
};

/// Resolve the destination before reserving it. Existing ancestors may be aliases.
pub(crate) fn destination(
    root: &Path,
    project: &str,
    owner: &str,
    source: &Path,
) -> Result<PathBuf, Fault> {
    let root = prospective(root)?;
    // Never put managed files inside any checkout of this repository.
    let listing = git::run(source, &["worktree", "list", "--porcelain", "-z"], None)?;
    for field in listing.split(|byte| *byte == 0) {
        if let Some(path) = field.strip_prefix(b"worktree ") {
            let path =
                std::str::from_utf8(path).map_err(|_| fault("non-UTF-8 worktree registration"))?;
            if root.starts_with(prospective(Path::new(path))?) {
                return Err(fault(
                    "worktree_directory must be outside the repository's existing checkouts",
                ));
            }
        }
    }
    if root.starts_with(repository(source)?.path) {
        return Err(fault("worktree_directory must be outside Git metadata"));
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&root)
        .map_err(io)?;
    private_directory(&root)?;
    let project_root = root.join(project);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&project_root)
        .or_else(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                Ok(())
            } else {
                Err(e)
            }
        })
        .map_err(io)?;
    private_directory(&project_root)?;
    Ok(project_root
        .canonicalize()
        .map_err(io)?
        .join(owner)
        .join("workspace"))
}

/// Create resources once. Any failure leaves evidence intact for conservative reconciliation.
pub(crate) fn provision(managed: &Managed) -> Result<Owned, Fault> {
    if repository(&managed.source)? != managed.repository {
        return Err(fault("source repository identity changed"));
    }
    let parent = managed
        .path
        .parent()
        .ok_or_else(|| fault("workspace parent missing"))?;
    // Exclusive creation is the filesystem claim. Never reuse even an empty directory.
    fs::DirBuilder::new()
        .mode(0o700)
        .create(parent)
        .map_err(io)?;
    let mut receipt = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(parent.join("owner"))
        .map_err(io)?;
    receipt
        .write_all(lock_reason(managed).as_bytes())
        .and_then(|()| receipt.sync_all())
        .map_err(io)?;
    std::fs::File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(io)?;
    let transaction = format!(
        "start\ncreate {} {}\ncreate {} {}\nprepare\ncommit\n",
        branch_ref(managed),
        managed.base_commit,
        token_ref(managed),
        managed.base_commit
    );
    git::run(
        &managed.source,
        &["update-ref", "--stdin"],
        Some(&transaction),
    )?;
    git::run(
        &managed.source,
        &[
            "worktree",
            "add",
            "--quiet",
            "--lock",
            "--reason",
            &lock_reason(managed),
            "--",
            path_text(&managed.path)?,
            &managed.branch,
        ],
        None,
    )?;
    let owned = inspect_ownership(managed)?;
    // Git creates ownership metadata before checkout finishes. Only successful exit
    // plus verified ownership authorizes this durable completion receipt.
    let completion = Completion {
        token: managed.token.clone(),
        owner: managed.owner.clone(),
        owned: owned.clone(),
    };
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(parent.join("checkout-completed"))
        .map_err(io)?;
    let bytes = serde_json::to_vec(&completion).map_err(|error| fault(error.to_string()))?;
    file.write_all(&bytes)
        .and_then(|()| file.sync_all())
        .map_err(io)?;
    std::fs::File::open(parent)
        .and_then(|file| file.sync_all())
        .map_err(io)?;
    Ok(owned)
}

/// Read a native lock only as exclusion evidence; this never establishes ownership.
pub(crate) fn reservation_lock(git_directory: &Path) -> Result<Option<String>, Fault> {
    let path = git_directory.join("locked");
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io(error)),
        Ok(_) => metadata_text(&path).map(|text| Some(text.trim_end().to_owned())),
    }
}

fn path_text(path: &Path) -> Result<&str, Fault> {
    path.to_str()
        .ok_or_else(|| fault("workspace paths must be UTF-8"))
}

fn prospective(path: &Path) -> Result<PathBuf, Fault> {
    match fs::symlink_metadata(path) {
        Ok(_) => path.canonicalize().map_err(io),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let parent = path
                .parent()
                .ok_or_else(|| fault("destination parent missing"))?;
            let name = path
                .file_name()
                .ok_or_else(|| fault("invalid destination component"))?;
            Ok(prospective(parent)?.join(name))
        }
        Err(error) => Err(io(error)),
    }
}
