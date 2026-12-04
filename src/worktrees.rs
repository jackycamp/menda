//! Verify the ownership of legacy managed worktrees without changing Git or the filesystem.

#[cfg(test)]
pub(crate) mod test_fixture;

use std::fs;
#[cfg(any(feature = "desktop", test))]
use std::fs::OpenOptions;
#[cfg(any(feature = "desktop", test))]
use std::io::Read;
use std::os::unix::fs::MetadataExt;
#[cfg(any(feature = "desktop", test))]
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

#[cfg(any(feature = "desktop", test))]
use serde::{Deserialize, Serialize};

use crate::core::workspace::Identity;
#[cfg(any(feature = "desktop", test))]
use crate::core::workspace::{Managed, Owned};
#[cfg(any(feature = "desktop", test))]
use crate::git_command as git;
use crate::ipc::Fault;

fn fault(message: impl Into<String>) -> Fault {
    Fault::new("workspace", message)
}
fn io(error: std::io::Error) -> Fault {
    fault(error.to_string())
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

#[cfg(any(feature = "desktop", test))]
pub(crate) fn repository(source: &Path) -> Result<Identity, Fault> {
    identity(Path::new(&git::text(
        source,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?))
}

#[cfg(any(feature = "desktop", test))]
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

#[cfg(any(feature = "desktop", test))]
fn token_ref(managed: &Managed) -> String {
    format!("refs/menda/ownership/{}", managed.token)
}
#[cfg(any(feature = "desktop", test))]
fn branch_ref(managed: &Managed) -> String {
    format!("refs/heads/{}", managed.branch)
}
#[cfg(any(feature = "desktop", test))]
fn lock_reason(managed: &Managed) -> String {
    format!("menda:{}:{}", managed.owner, managed.token)
}

#[cfg(any(feature = "desktop", test))]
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

#[cfg(any(feature = "desktop", test))]
#[derive(Debug, Deserialize, Serialize)]
struct Completion {
    token: String,
    owner: String,
    owned: Owned,
}

#[cfg(any(feature = "desktop", test))]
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

#[cfg(any(feature = "desktop", test))]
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
#[cfg(any(feature = "desktop", test))]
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
