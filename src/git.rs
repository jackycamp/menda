//! Read-only repository discovery and branch selection. No refs or worktrees are created.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::ipc::Fault;

pub(crate) use crate::core::models::Registration;

/// A working tree found from a path inside it.
#[derive(Debug)]
pub(crate) struct Discovery {
    /// The canonical working tree root.
    pub(crate) root: String,
    /// The directory of the inspected path relative to `root`, without a trailing slash.
    /// It is empty at the root.
    pub(crate) prefix: String,
    /// The default base branch for this working tree, selected from `choice`.
    pub(crate) registration: Registration,
}

pub(crate) fn inspect(path: &str, choice: &str) -> Result<Discovery, Fault> {
    let path = Path::new(path).canonicalize().map_err(|error| {
        Fault::new(
            "repository",
            format!("cannot open repository {path:?}: {error}"),
        )
    })?;
    let output =
        run(&path, &["rev-parse", "--show-toplevel", "--show-prefix"])?.ok_or_else(|| {
            Fault::new(
                "repository",
                "select a Git working repository; bare repositories are unsupported",
            )
        })?;
    // Git prints the root, then the prefix. `run` removes the empty prefix line at the root.
    let (root, prefix) = output.split_once('\n').unwrap_or((&output, ""));
    let root = PathBuf::from(root)
        .canonicalize()
        .map_err(|error| Fault::new("repository", error.to_string()))?;
    let root_string = root
        .to_str()
        .ok_or_else(|| Fault::new("repository", "repository path must be UTF-8"))?
        .to_owned();
    Ok(Discovery {
        registration: branch(&root, choice)?,
        root: root_string,
        prefix: prefix.trim_end_matches('/').to_owned(),
    })
}

pub(crate) fn branch(root: &Path, choice: &str) -> Result<Registration, Fault> {
    let current = match run(root, &["symbolic-ref", "--quiet", "--short", "HEAD"])? {
        Some(current) => Some(current),
        None => run(root, &["rev-parse", "--verify", "HEAD"])?,
    };
    let name = match choice {
        "auto" | "default" => {
            let remote = run(
                root,
                &[
                    "symbolic-ref",
                    "--quiet",
                    "--short",
                    "refs/remotes/origin/HEAD",
                ],
            )?;
            let mut selected = None;
            for candidate in remote.into_iter().chain(["main".into(), "master".into()]) {
                if commit_exists(root, &candidate)? {
                    selected = Some(candidate);
                    break;
                }
            }
            selected.or(current).unwrap_or_else(|| "HEAD".into())
        }
        "current" => current.unwrap_or_else(|| "HEAD".into()),
        explicit => explicit.into(),
    };
    let issue = if commit_exists(root, &name)? {
        None
    } else {
        Some(format!(
            "Base {name:?} has no available commit. Todo saved; resolve this before Start."
        ))
    };
    Ok(Registration {
        base_branch_choice: choice.into(),
        default_base_branch: name,
        base_branch_issue: issue,
    })
}

fn commit_exists(root: &Path, name: &str) -> Result<bool, Fault> {
    Ok(run(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{name}^{{commit}}"),
        ],
    )?
    .is_some())
}

fn run(root: &Path, args: &[&str]) -> Result<Option<String>, Fault> {
    let mut command = Command::new("git");
    command
        .arg("--no-pager")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Discovery must describe the supplied repository, independent of inherited Git overrides.
    for (key, _) in std::env::vars_os().filter(|(key, _)| key.to_string_lossy().starts_with("GIT_"))
    {
        command.env_remove(key);
    }
    let mut child = command
        .spawn()
        .map_err(|error| Fault::new("repository", format!("cannot run Git: {error}")))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            other => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Fault::new(
                    "repository",
                    format!("Git discovery timed out or failed: {other:?}"),
                ));
            }
        }
    };
    if !status.success() {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        stdout
            .take(64 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| Fault::new("repository", error.to_string()))?;
    }
    if bytes.len() > 64 * 1024 {
        return Err(Fault::new(
            "repository",
            "Git discovery output exceeded 64 KiB",
        ));
    }
    let output = String::from_utf8(bytes)
        .map_err(|_| Fault::new("repository", "Git returned non-UTF-8 metadata"))?;
    Ok(Some(output.trim_end_matches(['\n', '\r']).into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_current_explicit_and_unborn_bases_are_discovered_without_changing_refs() {
        let directory = tempfile::tempdir().expect("fixture repository");
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(directory.path())
                .args(args)
                .output()
                .expect("fixture Git");
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).expect("UTF-8 fixture output")
        };
        git(&["init", "--quiet", "--initial-branch=main"]);
        let unborn = inspect(directory.path().to_str().expect("path"), "current")
            .expect("unborn is a valid project");
        assert_eq!(unborn.registration.default_base_branch, "main");
        assert!(unborn.registration.base_branch_issue.is_some());
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "Initial",
        ]);
        git(&["checkout", "--quiet", "-b", "feature"]);
        let before = git(&["for-each-ref", "--format=%(refname) %(objectname)"]);
        assert_eq!(
            branch(directory.path(), "auto")
                .expect("default")
                .default_base_branch,
            "main"
        );
        assert_eq!(
            branch(directory.path(), "current")
                .expect("current")
                .default_base_branch,
            "feature"
        );
        assert_eq!(
            branch(directory.path(), "main")
                .expect("explicit")
                .default_base_branch,
            "main"
        );
        assert!(
            branch(directory.path(), "unavailable")
                .expect("missing branch is a planning issue")
                .base_branch_issue
                .is_some()
        );
        assert_eq!(
            before,
            git(&["for-each-ref", "--format=%(refname) %(objectname)"])
        );
        assert!(inspect("/path/that/does/not/exist", "auto").is_err());
        let remote_commit = git(&["rev-parse", "HEAD"]);
        git(&[
            "update-ref",
            "refs/remotes/origin/release",
            remote_commit.trim(),
        ]);
        git(&[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/release",
        ]);
        let before = git(&["for-each-ref", "--format=%(refname) %(objectname)"]);
        assert_eq!(
            branch(directory.path(), "default")
                .expect("local remote default")
                .default_base_branch,
            "origin/release"
        );
        assert_eq!(
            before,
            git(&["for-each-ref", "--format=%(refname) %(objectname)"])
        );
    }

    #[test]
    fn prefix_is_relative_to_the_root_without_a_trailing_slash() {
        let directory = tempfile::tempdir().expect("fixture repository");
        let status = Command::new("git")
            .args(["init", "--quiet"])
            .arg(directory.path())
            .status()
            .expect("fixture Git");
        assert!(status.success());
        let nested = directory.path().join("apps").join("web");
        std::fs::create_dir_all(&nested).expect("untracked subdirectory");
        let text = |path: &Path| path.to_str().expect("UTF-8 path").to_owned();
        let found = |path: &str| inspect(path, "current").expect("working tree");
        let root = text(&directory.path().canonicalize().expect("canonical root"));

        let whole = found(&text(directory.path()));
        assert_eq!(
            (whole.root.as_str(), whole.prefix.as_str()),
            (root.as_str(), "")
        );
        let inside = found(&text(&nested));
        assert_eq!(
            (inside.root.as_str(), inside.prefix.as_str()),
            (root.as_str(), "apps/web")
        );
        let aliased = found(&format!("{}/apps/web/../web/", text(directory.path())));
        assert_eq!(aliased.prefix, "apps/web");
        assert!(inspect(&text(&directory.path().join("missing")), "current").is_err());
    }
}
