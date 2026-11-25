//! Read-only checkout discovery and constrained new-branch switching at the captured HEAD.
mod baseline;
use crate::core::checkout::{Checkout, Choice, Preview};
use crate::core::workspace::Identity;
use crate::git_command as git;
use crate::ipc::Fault;
pub(crate) use baseline::{Captured, capture, retain};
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
    let (root, _) = crate::git::inspect(path, "current")?;
    let root = Path::new(&root);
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
pub(crate) fn preview(path: &str) -> Result<Preview, Fault> {
    let observed = inspect(path)?;
    let status = baseline::status(&observed.workspace.path)?;
    Ok(Preview {
        execution: None,
        directory: observed.workspace.path,
        branch: observed.branch,
        commit: observed.commit,
        initial_changes: baseline::summary(&status)?,
    })
}
pub(crate) fn validate_choice(observed: &Inspection, choice: &Choice) -> Result<String, Fault> {
    match choice {
        Choice::Current => Ok(observed.branch.clone()),
        Choice::Worktree => Err(Fault::new(
            "worktree_unavailable",
            "Worktree is Coming soon; choose Current branch or New branch",
        )),
        Choice::NewBranch { name } => {
            if name.trim().is_empty() {
                return Err(fault("enter a new branch name"));
            }
            let checked = git::text(
                &observed.workspace.path,
                &["check-ref-format", "--branch", name],
            )
            .map_err(|_| fault("invalid new branch name"))?;
            if checked != *name {
                return Err(fault(
                    "enter a literal new branch name, not a branch shorthand",
                ));
            }
            let reference = format!("refs/heads/{name}");
            let references = git::text(
                &observed.workspace.path,
                &["for-each-ref", "--format=%(refname)", "refs/heads/"],
            )?;
            if references.lines().any(|existing| {
                existing == reference
                    || existing.starts_with(&format!("{reference}/"))
                    || reference.starts_with(&format!("{existing}/"))
            }) {
                return Err(fault(
                    "new branch already exists or conflicts with an existing branch prefix",
                ));
            }
            Ok(name.clone())
        }
    }
}
pub(crate) fn switch(checkout: &Checkout, initial: &Captured) -> Result<(), Fault> {
    let before = inspect(
        checkout
            .workspace
            .path
            .to_str()
            .ok_or_else(|| fault("checkout path must be UTF-8"))?,
    )?;
    let expected = Inspection {
        workspace: checkout.workspace.clone(),
        repository: checkout.repository.clone(),
        git_directory: checkout.git_directory.clone(),
        branch: checkout.original_branch.clone(),
        commit: checkout.starting_commit.clone(),
    };
    if before != expected || capture(&checkout.workspace.path)? != *initial {
        return Err(fault(
            "checkout changed after Start intent; branch switching is blocked",
        ));
    }
    validate_choice(&before, &checkout.choice)?;
    git::run(
        &checkout.workspace.path,
        &[
            "switch",
            "--no-track",
            "-c",
            &checkout.branch,
            &checkout.starting_commit,
        ],
        None,
    )?;
    reconcile(checkout)?;
    if capture(&checkout.workspace.path)? != *initial {
        return Err(fault(
            "pre-existing checkout changes differ after branch preparation; evidence and ownership retained",
        ));
    }
    Ok(())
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
