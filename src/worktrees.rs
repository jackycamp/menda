//! Read-only reconciliation of legacy managed worktrees from durable ownership evidence.
//! Only tests create managed worktrees now.
use std::fs::{self, OpenOptions};
use std::io::Read;
#[cfg(test)]
use std::io::Write;
#[cfg(test)]
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::core::workspace::{Identity, Managed, Owned};
use crate::git_command as git;
use crate::ipc::Fault;

fn fault(message: impl Into<String>) -> Fault {
    Fault::new("workspace", message)
}
fn io(error: std::io::Error) -> Fault {
    fault(error.to_string())
}
#[cfg(test)]
fn path_text(path: &Path) -> Result<&str, Fault> {
    path.to_str()
        .ok_or_else(|| fault("workspace paths must be UTF-8"))
}

pub(crate) fn identity(path: &Path) -> Result<Identity, Fault> {
    let path = path.canonicalize().map_err(io)?;
    let metadata = fs::metadata(&path).map_err(io)?;
    Ok(Identity {
        path,
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

pub(crate) fn repository(source: &Path) -> Result<Identity, Fault> {
    identity(Path::new(&git::text(
        source,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?))
}

pub(crate) fn commit(source: &Path, base: &str) -> Result<String, Fault> {
    git::text(
        source,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ],
    )
}

/// Resolve the destination before reserving it. Existing ancestors may be aliases.
/// Only tests create managed worktrees now; Menda keeps reconciling the saved ones.
#[cfg(test)]
pub(crate) fn destination(
    root: &Path,
    project: &str,
    owner: &str,
    source: &Path,
) -> Result<std::path::PathBuf, Fault> {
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

fn token_ref(managed: &Managed) -> String {
    format!("refs/menda/ownership/{}", managed.token)
}
fn branch_ref(managed: &Managed) -> String {
    format!("refs/heads/{}", managed.branch)
}
fn lock_reason(managed: &Managed) -> String {
    format!("menda:{}:{}", managed.owner, managed.token)
}

/// Create resources once. Any failure leaves evidence intact for conservative reconciliation.
/// Tests use this to build the legacy managed worktrees that startup reconciliation checks.
#[cfg(test)]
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

/// Inspect provenance and native Git identity. This function never changes Git or files.
pub(crate) fn reconcile(managed: &Managed) -> Result<Owned, Fault> {
    let owned = inspect_ownership(managed)?;
    let parent = managed
        .path
        .parent()
        .ok_or_else(|| fault("workspace parent missing"))?;
    let receipt = metadata_text(&parent.join("checkout-completed")).map_err(|error| {
        fault(format!(
            "checkout completion receipt unavailable: {}",
            error.message
        ))
    })?;
    let completion: Completion = serde_json::from_str(&receipt)
        .map_err(|error| fault(format!("invalid checkout completion receipt: {error}")))?;
    if completion.token != managed.token
        || completion.owner != managed.owner
        || completion.owned != owned
    {
        return Err(fault(
            "checkout completion receipt differs; ownership retained",
        ));
    }
    Ok(owned)
}

#[derive(Debug, Deserialize, Serialize)]
struct Completion {
    token: String,
    owner: String,
    owned: Owned,
}

fn inspect_ownership(managed: &Managed) -> Result<Owned, Fault> {
    if repository(&managed.source)? != managed.repository {
        return Err(fault(
            "source repository identity changed; ownership retained",
        ));
    }
    let parent = managed
        .path
        .parent()
        .ok_or_else(|| fault("workspace parent missing"))?;
    private_directory(parent)?;
    let receipt = parent.join("owner");
    let receipt_meta = fs::symlink_metadata(&receipt).map_err(io)?;
    if receipt_meta.uid() != rustix::process::geteuid().as_raw()
        || receipt_meta.mode() & 0o077 != 0
        || metadata_text(&receipt)? != lock_reason(managed)
    {
        return Err(fault(
            "workspace ownership receipt differs; refusing adoption",
        ));
    }
    if commit(&managed.source, &token_ref(managed))? != managed.base_commit {
        return Err(fault("Git ownership token differs"));
    }
    let metadata = fs::symlink_metadata(&managed.path).map_err(io)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(fault("workspace path was replaced"));
    }
    let git_file = fs::symlink_metadata(managed.path.join(".git")).map_err(io)?;
    if !git_file.is_file() || git_file.file_type().is_symlink() {
        return Err(fault("linked worktree .git must remain a regular file"));
    }
    let workspace = identity(&managed.path)?;
    if workspace.path != managed.path {
        return Err(fault("workspace path alias changed"));
    }
    if repository(&managed.path)? != managed.repository {
        return Err(fault("workspace belongs to a different repository"));
    }
    let git_directory = identity(Path::new(&git::text(
        &managed.path,
        &["rev-parse", "--absolute-git-dir"],
    )?))?;
    if !git_directory
        .path
        .starts_with(managed.repository.path.join("worktrees"))
    {
        return Err(fault("workspace is not a registered linked worktree"));
    }
    if metadata_text(&git_directory.path.join("locked"))?.trim_end() != lock_reason(managed) {
        return Err(fault("worktree ownership lock differs; refusing adoption"));
    }
    let backref = metadata_text(&git_directory.path.join("gitdir"))?;
    if Path::new(backref.trim_end()).canonicalize().map_err(io)?
        != managed.path.join(".git").canonicalize().map_err(io)?
    {
        return Err(fault("Git worktree registration points elsewhere"));
    }
    if git::text(&managed.path, &["symbolic-ref", "--quiet", "HEAD"])? != branch_ref(managed)
        || commit(&managed.path, "HEAD")? != managed.base_commit
    {
        return Err(fault(
            "workspace branch or HEAD changed; ownership retained",
        ));
    }
    if let Some(previous) = &managed.owned
        && (previous.workspace != workspace || previous.git_directory != git_directory)
    {
        return Err(fault("workspace filesystem identity changed"));
    }
    Ok(Owned {
        workspace,
        git_directory,
    })
}

#[cfg(test)]
fn prospective(path: &Path) -> Result<std::path::PathBuf, Fault> {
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
fn private_directory(path: &Path) -> Result<(), Fault> {
    let metadata = fs::symlink_metadata(path).map_err(io)?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & 0o077 != 0
    {
        return Err(fault(
            "managed directory must be private, owned, and not a symlink",
        ));
    }
    Ok(())
}
/// Read a native lock only as exclusion evidence; this never establishes ownership.
#[cfg(test)]
pub(crate) fn reservation_lock(git_directory: &Path) -> Result<Option<String>, Fault> {
    let path = git_directory.join("locked");
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io(error)),
        Ok(_) => metadata_text(&path).map(|text| Some(text.trim_end().to_owned())),
    }
}

fn metadata_text(path: &Path) -> Result<String, Fault> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
        .open(path)
        .map_err(io)?;
    if !file.metadata().map_err(io)?.is_file() {
        return Err(fault("ownership metadata must be a regular file"));
    }
    let mut value = String::new();
    (&mut file)
        .take(65537)
        .read_to_string(&mut value)
        .map_err(io)?;
    if value.len() > 65536 {
        return Err(fault("ownership metadata exceeds 64 KiB"));
    }
    Ok(value)
}
