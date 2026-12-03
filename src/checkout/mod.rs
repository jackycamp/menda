//! Read-only identity checks for saved legacy checkouts.
use crate::core::checkout::Checkout;
use crate::core::workspace::Identity;
use crate::git_command as git;
use crate::ipc::Fault;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Inspection {
    pub(crate) workspace: Identity,
    pub(crate) repository: Identity,
    pub(crate) git_directory: Identity,
    pub(crate) branch: String,
    pub(crate) commit: String,
}
fn fault(message: impl Into<String>) -> Fault {
    Fault::new("checkout", message)
}
pub(crate) fn inspect(path: &str) -> Result<Inspection, Fault> {
    let discovery = crate::git::inspect(path, "current")?;
    let root = Path::new(&discovery.root);
    let branch = git::text(root, &["symbolic-ref", "--quiet", "HEAD"]).map_err(|_| {
        fault("Start requires a named current branch; detached HEAD is unsupported")
    })?;
    let branch = branch
        .strip_prefix("refs/heads/")
        .ok_or_else(|| fault("HEAD must name a local branch"))?
        .to_owned();
    let commit=crate::worktrees::commit(root,"HEAD").map_err(|_|fault("Start requires a commit on the current branch; commit or select a non-empty checkout first"))?;
    let git_directory = crate::worktrees::identity(Path::new(&git::text(
        root,
        &["rev-parse", "--absolute-git-dir"],
    )?))?;
    Ok(Inspection {
        workspace: crate::worktrees::identity(root)?,
        repository: crate::worktrees::repository(root)?,
        git_directory,
        branch,
        commit,
    })
}
pub(crate) fn reconcile(checkout: &Checkout) -> Result<(), Fault> {
    let observed = inspect(
        checkout
            .workspace
            .path
            .to_str()
            .ok_or_else(|| fault("checkout path must be UTF-8"))?,
    )?;
    if observed.workspace != checkout.workspace
        || observed.git_directory != checkout.git_directory
        || observed.repository != checkout.repository
    {
        return Err(fault("checkout or Git directory identity changed"));
    }
    if observed.branch != checkout.branch || observed.commit != checkout.starting_commit {
        return Err(fault(
            "checkout branch or HEAD changed; original starting commit and ownership retained",
        ));
    }
    Ok(())
}
