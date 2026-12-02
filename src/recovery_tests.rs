use std::fs;
use std::process::Command;

use super::*;

struct Repo {
    _directory: tempfile::TempDir,
    path: std::path::PathBuf,
}

impl Repo {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("isolated repository");
        let path = directory.path().join("repo");
        fs::create_dir(&path).expect("repository directory");
        let repo = Self {
            _directory: directory,
            path,
        };
        repo.git(&["init", "-q", "-b", "main"]);
        fs::write(repo.path.join(".gitignore"), "ignored.txt\n").expect("ignore rules");
        fs::write(repo.path.join("tracked.txt"), "start\n").expect("tracked file");
        repo.git(&["add", "."]);
        repo.commit("Start");
        repo
    }

    fn git(&self, arguments: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(&self.path)
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(arguments)
            .output()
            .expect("run fixture Git");
        assert!(
            output.status.success(),
            "fixture Git failed: {arguments:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .expect("UTF-8 Git output")
            .trim()
            .to_owned()
    }

    fn commit(&self, message: &str) -> String {
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
        self.head()
    }

    fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    fn branch(&self) -> String {
        self.git(&["rev-parse", "--abbrev-ref", "HEAD"])
    }

    fn status(&self) -> String {
        self.git(&["status", "--porcelain", "--untracked-files=all"])
    }
}

#[test]
fn start_point_reads_commit_and_branch_and_none_outside_a_repository() {
    let repo = Repo::new();
    let start = start_point(&repo.path).expect("start point");
    assert_eq!(start.commit, repo.head());
    assert_eq!(start.branch.as_deref(), Some("main"));
    repo.git(&["switch", "-q", "--detach"]);
    assert_eq!(start_point(&repo.path).expect("detached").branch, None);
    let outside = tempfile::tempdir().expect("plain directory");
    assert_eq!(start_point(outside.path()), None);
}

#[test]
fn dirty_changes_are_stashed_and_agent_commits_are_rewound_to_the_start_branch() {
    let repo = Repo::new();
    let start = start_point(&repo.path).expect("start point");
    repo.git(&["switch", "-q", "-c", "agent-work"]);
    fs::write(repo.path.join("tracked.txt"), "agent commit\n").expect("agent edit");
    repo.git(&["add", "tracked.txt"]);
    let agent_head = repo.commit("Agent commit");
    fs::write(repo.path.join("tracked.txt"), "dirty\n").expect("tracked change");
    fs::write(repo.path.join("untracked.txt"), "new\n").expect("untracked file");
    fs::write(repo.path.join("ignored.txt"), "keep\n").expect("ignored file");

    let (stash, rewind) = clean(&repo.path, Some(&start), "run-1").expect("reset cleanup");

    let stash = stash.expect("saved changes");
    assert_eq!(stash.message, "menda reset run-1");
    assert_eq!(stash.commit, repo.git(&["rev-parse", "refs/stash"]));
    assert!(repo.git(&["stash", "list"]).contains("menda reset run-1"));
    assert_eq!(
        rewind,
        Rewind::Rewound {
            previous_head: agent_head.clone(),
            previous_branch_tip: None,
        }
    );
    assert_eq!(repo.head(), start.commit);
    assert_eq!(repo.branch(), "main");
    assert_eq!(repo.status(), "");
    assert_eq!(
        fs::read_to_string(repo.path.join("ignored.txt")).expect("ignored file stays"),
        "keep\n"
    );
    assert_eq!(repo.git(&["rev-parse", "agent-work"]), agent_head);

    let (again, rewind) = clean(&repo.path, Some(&start), "run-1").expect("repeat cleanup");
    assert_eq!(again, Some(stash), "a retry reports the earlier stash");
    assert_eq!(rewind, Rewind::AtStart);
    assert_eq!(repo.git(&["stash", "list"]).lines().count(), 1);
}

#[test]
fn commits_on_the_start_branch_are_rewound_and_stay_in_the_reflog() {
    let repo = Repo::new();
    let start = start_point(&repo.path).expect("start point");
    let agent_head = repo.commit("Agent commit on main");

    let (stash, rewind) = clean(&repo.path, Some(&start), "run-2").expect("reset cleanup");

    assert_eq!(stash, None);
    assert_eq!(
        rewind,
        Rewind::Rewound {
            previous_head: agent_head.clone(),
            previous_branch_tip: None,
        }
    );
    assert_eq!(repo.head(), start.commit);
    assert!(repo.git(&["reflog", "--format=%H"]).contains(&agent_head));
}

#[test]
fn a_detached_start_point_returns_to_a_detached_head() {
    let repo = Repo::new();
    repo.git(&["switch", "-q", "--detach"]);
    let start = start_point(&repo.path).expect("start point");
    repo.git(&["switch", "-q", "-c", "agent-branch"]);
    repo.commit("Agent commit");

    let (_, rewind) = clean(&repo.path, Some(&start), "run-3").expect("reset cleanup");

    assert!(matches!(rewind, Rewind::Rewound { .. }));
    assert_eq!(repo.head(), start.commit);
    assert_eq!(repo.branch(), "HEAD");
}

#[test]
fn without_a_start_point_reset_only_stashes() {
    let repo = Repo::new();
    let moved = repo.commit("Later commit");
    fs::write(repo.path.join("untracked.txt"), "new\n").expect("untracked file");

    let (stash, rewind) = clean(&repo.path, None, "old-run").expect("reset cleanup");

    assert!(stash.is_some());
    assert_eq!(rewind, Rewind::NoStartRecorded);
    assert_eq!(repo.head(), moved);
    assert_eq!(repo.status(), "");
}

#[test]
fn a_plain_directory_without_a_start_point_is_left_unchanged() {
    let directory = tempfile::tempdir().expect("plain directory");
    fs::write(directory.path().join("file.txt"), "data\n").expect("plain file");
    let (stash, rewind) = clean(directory.path(), None, "run").expect("no Git cleanup");
    assert_eq!(stash, None);
    assert_eq!(rewind, Rewind::NotRepository);
    assert!(directory.path().join("file.txt").exists());
}

#[test]
fn a_missing_start_commit_fails_before_any_rewind() {
    let repo = Repo::new();
    let head = repo.commit("Current");
    let start = StartPoint {
        commit: "0".repeat(40),
        branch: Some("main".into()),
    };
    let error = clean(&repo.path, Some(&start), "run").expect_err("unknown commit");
    assert_eq!(error.code, "reset_git_failed");
    assert_eq!(repo.head(), head);
}

#[test]
fn a_moved_start_branch_and_a_new_branch_report_both_tips() {
    let repo = Repo::new();
    let start = start_point(&repo.path).expect("start point");
    let branch_tip = repo.commit("Agent commit on main");
    repo.git(&["switch", "-q", "-c", "agent-side"]);
    let agent_head = repo.commit("Agent commit on a new branch");

    let (_, rewind) = clean(&repo.path, Some(&start), "run-4").expect("reset cleanup");

    assert_eq!(
        rewind,
        Rewind::Rewound {
            previous_head: agent_head.clone(),
            previous_branch_tip: Some(branch_tip.clone()),
        }
    );
    assert_eq!(repo.head(), start.commit);
    assert_eq!(repo.branch(), "main");
    let text = crate::core::execution::describe_cleanup(None, &rewind);
    assert!(
        text.contains(&format!("Previous HEAD: {}.", &agent_head[..8])),
        "{text}"
    );
    assert!(
        text.contains(&format!("Previous branch tip: {}.", &branch_tip[..8])),
        "{text}"
    );
}

#[test]
fn a_second_attempt_with_new_changes_names_the_earlier_stash() {
    let repo = Repo::new();
    fs::write(repo.path.join("first.txt"), "first\n").expect("first change");
    let (first, _) = clean(&repo.path, None, "run-5").expect("first attempt");
    let first = first.expect("first stash");
    fs::write(repo.path.join("second.txt"), "second\n").expect("second change");

    let (second, _) = clean(&repo.path, None, "run-5").expect("second attempt");

    let second = second.expect("second stash");
    assert_ne!(second.commit, first.commit);
    assert_eq!(second.earlier.as_deref(), Some(first.commit.as_str()));
    let text = crate::core::execution::describe_cleanup(Some(&second), &Rewind::NoStartRecorded);
    assert!(
        text.contains(&format!(
            "An earlier attempt saved changes in stash {}",
            &first.commit[..8]
        )),
        "{text}"
    );
}

#[test]
fn a_repository_without_commits_needs_the_user_to_save_changes() {
    let directory = tempfile::tempdir().expect("isolated repository");
    let path = directory.path().join("empty");
    fs::create_dir(&path).expect("repository directory");
    assert!(
        Command::new("git")
            .current_dir(&path)
            .args(["init", "-q"])
            .status()
            .expect("init")
            .success()
    );
    assert_eq!(start_point(&path), None);
    assert_eq!(
        clean(&path, None, "run").expect("clean empty repository"),
        (None, Rewind::NoStartRecorded)
    );
    fs::write(path.join("new.txt"), "new\n").expect("untracked file");
    let error = clean(&path, None, "run").expect_err("no commit to stash on");
    assert_eq!(error.code, "reset_git_failed");
    assert!(
        error.message.contains("has no commit yet"),
        "{}",
        error.message
    );
    assert!(path.join("new.txt").exists());
}

#[test]
fn changes_inside_a_submodule_do_not_block_reset() {
    let module = Repo::new();
    let repo = Repo::new();
    repo.git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        module.path.to_str().expect("module path"),
        "module",
    ]);
    repo.commit("Add submodule");
    let start = start_point(&repo.path).expect("start point");
    fs::write(repo.path.join("module/tracked.txt"), "inside\n").expect("submodule change");
    fs::write(repo.path.join("top.txt"), "top\n").expect("superproject change");

    let (stash, rewind) = clean(&repo.path, Some(&start), "run-6").expect("reset cleanup");

    assert!(stash.is_some(), "the superproject change is saved");
    assert_eq!(rewind, Rewind::AtStart);
    assert!(!repo.path.join("top.txt").exists());
    assert_eq!(
        fs::read_to_string(repo.path.join("module/tracked.txt")).expect("submodule file"),
        "inside\n",
        "submodule contents are outside Reset"
    );
}

#[test]
fn only_a_definite_non_repository_skips_cleanup() {
    let bare = tempfile::tempdir().expect("bare repository");
    assert!(
        Command::new("git")
            .current_dir(bare.path())
            .args(["init", "-q", "--bare"])
            .status()
            .expect("init bare")
            .success()
    );
    let error = clean(bare.path(), None, "run").expect_err("not a work tree");
    assert_eq!(error.code, "reset_git_failed");

    let broken = tempfile::tempdir().expect("broken repository link");
    fs::write(broken.path().join(".git"), "not a gitdir line\n").expect("broken .git file");
    let error = clean(broken.path(), None, "run").expect_err("Git refused the directory");
    assert_eq!(error.code, "reset_git_failed", "{}", error.message);
}
