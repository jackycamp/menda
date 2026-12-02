//! Workspace start points and the Git cleanup that Reset performs on a lost run.
//!
//! Reset saves every uncommitted change in a stash, then moves HEAD back to the commit and
//! branch that the run started from. Old commits stay reachable through the reflog. Every
//! step is idempotent, so a failed Reset can run again.
use std::path::Path;

use std::path::PathBuf;

use crate::core::execution::{Phase, Rewind, StartPoint, Stash};
use crate::git_command::text;
use crate::ipc::{Fault, ResponseBody};

/// The saved facts that a Reset checks before it changes the workspace.
#[derive(Clone, Debug)]
pub(crate) struct Plan {
    pub(crate) execution_id: String,
    /// The recorded process group of the run.
    pub(crate) group: u32,
    pub(crate) workspace: PathBuf,
    pub(crate) start: Option<StartPoint>,
    /// The saved phase. A different phase at commit time makes the Reset stale.
    pub(crate) phase: Phase,
    pub(crate) finished_at: Option<i64>,
}

/// The first Reset step: a replayed response, or the plan to check and clean.
#[derive(Debug)]
pub(crate) enum Step {
    Replay(ResponseBody),
    Check(Box<Plan>),
}

/// The workspace changes that a Reset made.
#[derive(Clone, Debug)]
pub(crate) struct Cleanup {
    pub(crate) stash: Option<Stash>,
    pub(crate) rewind: Rewind,
}

/// Confirms that the recorded process group has no live member, then cleans the workspace.
///
/// This never signals a process.
///
/// # Errors
///
/// Returns `reset_unverified` when the process table cannot be read, `reset_refused` when
/// group members still run, and `reset_git_failed` when the Git cleanup fails.
pub(crate) fn check_and_clean(plan: &Plan) -> Result<Cleanup, Fault> {
    let members = crate::runner::group_members(plan.group, &plan.workspace).map_err(|error| {
        Fault::new(
            "reset_unverified",
            format!(
                "Menda could not check the agent's processes ({error}). Nothing changed. Try Reset again."
            ),
        )
    })?;
    if !members.is_empty() {
        let pids: Vec<String> = members.iter().map(u32::to_string).collect();
        return Err(Fault::new(
            "reset_refused",
            format!(
                "Processes in the agent's process group still run (PIDs {}). Menda does not stop them. Stop them, then try Reset again.",
                pids.join(", ")
            ),
        ));
    }
    let (stash, rewind) = clean(&plan.workspace, plan.start.as_ref(), &plan.execution_id)?;
    Ok(Cleanup { stash, rewind })
}

/// Identity for the stash commit when the repository has no committer identity.
const FALLBACK_IDENTITY: [&str; 4] = [
    "-c",
    "user.name=Menda",
    "-c",
    "user.email=menda@localhost.invalid",
];

/// Reads the workspace commit and branch, or `None` outside a repository with commits.
pub(crate) fn start_point(directory: &Path) -> Option<StartPoint> {
    let commit = head(directory).ok()?;
    Some(StartPoint {
        commit,
        branch: branch(directory),
    })
}

/// The stash message that identifies the changes of one reset run.
pub(crate) fn stash_message(execution_id: &str) -> String {
    format!("menda reset {execution_id}")
}

/// Saves all uncommitted changes and rewinds HEAD to `start`.
///
/// Ignored files stay in place. Without a recorded start point, Reset only saves changes.
///
/// # Errors
///
/// Returns a `reset_git_failed` fault when a Git step fails. Menda then has not rewound
/// anything after the failed step, and the caller must keep the run fenced.
pub(crate) fn clean(
    directory: &Path,
    start: Option<&StartPoint>,
    execution_id: &str,
) -> Result<(Option<Stash>, Rewind), Fault> {
    let repository = text(directory, &["rev-parse", "--is-inside-work-tree"]);
    match (repository.as_deref(), start) {
        (Ok("true"), _) => {}
        (_, None) => return Ok((None, Rewind::NotRepository)),
        (Ok(_), Some(_)) => return Err(failure("The workspace is no longer a Git work tree.")),
        (Err(error), Some(_)) => return Err(failure(&error.message)),
    }
    let message = stash_message(execution_id);
    let stash = save(directory, &message)?;
    let Some(start) = start else {
        return Ok((stash, Rewind::NoStartRecorded));
    };
    let rewind = rewind(directory, start)?;
    Ok((stash, rewind))
}

fn save(directory: &Path, message: &str) -> Result<Option<Stash>, Fault> {
    if !dirty(directory)? {
        // An earlier attempt can have saved the changes before a later step failed.
        return earlier_stash(directory, message);
    }
    let mut arguments: Vec<&str> = Vec::new();
    if text(directory, &["var", "GIT_COMMITTER_IDENT"]).is_err() {
        arguments.extend(FALLBACK_IDENTITY);
    }
    arguments.extend([
        "stash",
        "push",
        "--include-untracked",
        "--quiet",
        "-m",
        message,
    ]);
    git(directory, &arguments)?;
    if dirty(directory)? {
        return Err(failure(
            "Git did not save all changes, so Menda did not rewind the workspace.",
        ));
    }
    let commit = git(directory, &["rev-parse", "--verify", "refs/stash"])?;
    Ok(Some(Stash {
        commit,
        message: message.to_owned(),
    }))
}

fn earlier_stash(directory: &Path, message: &str) -> Result<Option<Stash>, Fault> {
    let list = git(directory, &["stash", "list", "--format=%H%x09%s"])?;
    let suffix = format!(": {message}");
    Ok(list.lines().find_map(|line| {
        let (commit, subject) = line.split_once('\t')?;
        subject.ends_with(&suffix).then(|| Stash {
            commit: commit.to_owned(),
            message: message.to_owned(),
        })
    }))
}

fn rewind(directory: &Path, start: &StartPoint) -> Result<Rewind, Fault> {
    if start.commit.len() < 40 || !start.commit.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(failure("The recorded start commit is not a commit ID."));
    }
    let target = format!("{}^{{commit}}", start.commit);
    git(directory, &["rev-parse", "--verify", "--quiet", &target])
        .map_err(|_| failure("The recorded start commit no longer exists."))?;
    let previous_head = head(directory).map_err(|error| failure(&error.message))?;
    let previous_branch = branch(directory);
    let mut previous_branch_tip = None;
    match &start.branch {
        Some(name) => {
            if previous_branch.as_deref() != Some(name) {
                git(directory, &["switch", "--quiet", "--no-guess", name])?;
            }
            let tip = head(directory).map_err(|error| failure(&error.message))?;
            if tip != start.commit {
                if tip != previous_head {
                    previous_branch_tip = Some(tip);
                }
                git(directory, &["reset", "--quiet", "--hard", &start.commit])?;
            }
        }
        None => {
            if previous_branch.is_some() || previous_head != start.commit {
                git(directory, &["switch", "--quiet", "--detach", &start.commit])?;
            }
        }
    }
    if head(directory).map_err(|error| failure(&error.message))? != start.commit
        || branch(directory) != start.branch
    {
        return Err(failure("HEAD did not return to the recorded start point."));
    }
    let moved = previous_head != start.commit
        || previous_branch != start.branch
        || previous_branch_tip.is_some();
    Ok(if moved {
        Rewind::Rewound {
            previous_head,
            previous_branch_tip,
        }
    } else {
        Rewind::AtStart
    })
}

fn head(directory: &Path) -> Result<String, Fault> {
    text(
        directory,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
    )
}

/// The checked-out branch, or `None` for a detached HEAD.
fn branch(directory: &Path) -> Option<String> {
    text(directory, &["symbolic-ref", "--quiet", "--short", "HEAD"]).ok()
}

fn dirty(directory: &Path) -> Result<bool, Fault> {
    Ok(!git(
        directory,
        &["status", "--porcelain", "-z", "--untracked-files=all"],
    )?
    .is_empty())
}

fn git(directory: &Path, arguments: &[&str]) -> Result<String, Fault> {
    text(directory, arguments).map_err(|error| failure(&error.message))
}

fn failure(detail: &str) -> Fault {
    Fault::new(
        "reset_git_failed",
        format!("Reset could not clean the workspace. The run stays fenced. {detail}"),
    )
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
