use super::*;
use crate::core::snapshot::Entry;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Command;
fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .expect("fixture Git");
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("fixture Git UTF-8")
        .trim()
        .into()
}
fn commit(root: &Path, message: &str) {
    git(
        root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--quiet",
            "-m",
            message,
        ],
    );
}
fn fixture() -> (tempfile::TempDir, std::path::PathBuf, String) {
    let temp = tempfile::tempdir().expect("isolated snapshots/app/repo");
    let repo = temp.path().join("repo");
    fs::create_dir(&repo).expect("repo");
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    fs::write(repo.join("tracked"), b"A\n").expect("source");
    git(&repo, &["add", "tracked"]);
    commit(&repo, "base");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    (temp, repo, base)
}
fn version<'a>(entries: &'a [Entry], path: &str) -> &'a Entry {
    entries
        .iter()
        .find(|entry| entry.path == path)
        .expect("retained file version")
}
#[test]
fn index_and_worktree_are_independent_even_when_the_combined_diff_is_empty() {
    let (temp, repo, base) = fixture();
    let initial = capture(&repo, &base).expect("initial");
    fs::write(repo.join("tracked"), b"B\n").expect("staged version");
    git(&repo, &["add", "tracked"]);
    fs::write(repo.join("tracked"), b"A\n").expect("working version");
    assert!(git(&repo, &["diff", "HEAD", "--", "tracked"]).is_empty());
    let captured = capture(&repo, &base).expect("A/B/A snapshot");
    assert_ne!(captured.source.fingerprint, initial.source.fingerprint);
    let indexed = version(&captured.source.index, "tracked");
    let working = version(&captured.source.worktree, "tracked");
    assert_ne!(indexed.blob, working.blob);
    assert_eq!(captured.blobs[&indexed.blob], b"B\n");
    assert_eq!(captured.blobs[&working.blob], b"A\n");
    let retained = retain(temp.path(), "task", None, &captured).expect("immutable capture");
    fs::write(repo.join("tracked"), b"later\n").expect("later source edit");
    assert_eq!(
        read(&retained, &indexed.blob).expect("retained staged bytes"),
        b"B\n"
    );
    assert_eq!(
        read(&retained, &working.blob).expect("retained working bytes"),
        b"A\n"
    );
}
#[test]
fn captures_committed_staged_unstaged_binary_empty_mode_deleted_and_symlink_versions() {
    let (temp, repo, base) = fixture();
    fs::write(repo.join("committed"), b"committed\n").expect("committed file");
    git(&repo, &["add", "committed"]);
    commit(&repo, "new commit");
    fs::write(repo.join("binary"), b"staged\0\xff").expect("binary");
    git(&repo, &["add", "binary"]);
    fs::write(repo.join("binary"), b"unstaged\0\xfe").expect("binary working");
    fs::remove_file(repo.join("tracked")).expect("deleted");
    fs::write(repo.join("empty"), b"").expect("untracked empty");
    fs::write(repo.join("executable"), b"#!/bin/sh\n").expect("mode");
    fs::set_permissions(repo.join("executable"), fs::Permissions::from_mode(0o755))
        .expect("executable mode");
    let outside = temp.path().join("outside");
    fs::write(&outside, b"must not copy target").expect("external file");
    symlink(&outside, repo.join("link")).expect("symlink");
    fs::write(repo.join(".gitignore"), "ignored\ncommitted\n").expect("ignore rules");
    fs::write(repo.join("ignored"), b"not part of source").expect("ignored");
    let captured = capture(&repo, &base).expect("complete source versions");
    assert_ne!(captured.source.head, base);
    assert!(
        captured
            .source
            .committed
            .iter()
            .any(|e| e.path == "committed")
    );
    assert!(!captured.source.worktree.iter().any(|e| e.path == "tracked"));
    assert!(
        captured
            .source
            .worktree
            .iter()
            .any(|e| e.path == "committed"),
        "tracked files stay included despite ignore rules"
    );
    assert_eq!(
        captured.blobs[&version(&captured.source.index, "binary").blob],
        b"staged\0\xff"
    );
    assert_eq!(
        captured.blobs[&version(&captured.source.worktree, "binary").blob],
        b"unstaged\0\xfe"
    );
    assert!(captured.blobs[&version(&captured.source.untracked, "empty").blob].is_empty());
    assert_eq!(
        version(&captured.source.untracked, "executable").mode,
        "100755"
    );
    let link = version(&captured.source.untracked, "link");
    assert_eq!(link.mode, "120000");
    assert_eq!(
        captured.blobs[&link.blob],
        outside.as_os_str().as_encoded_bytes()
    );
    assert!(
        !captured
            .source
            .untracked
            .iter()
            .any(|e| e.path == "ignored")
    );
    assert!(
        !captured
            .blobs
            .values()
            .any(|bytes| bytes == b"must not copy target")
    );
}
#[test]
fn rejects_parent_symlink_escape_unmerged_index_submodules_and_oversized_content() {
    let (temp, repo, base) = fixture();
    fs::create_dir(repo.join("nested")).expect("nested");
    fs::write(repo.join("nested/file"), b"original").expect("nested tracked");
    git(&repo, &["add", "nested/file"]);
    commit(&repo, "nested");
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).expect("outside");
    fs::write(outside.join("file"), b"external").expect("external");
    fs::remove_dir_all(repo.join("nested")).expect("remove test nested");
    symlink(&outside, repo.join("nested")).expect("parent symlink");
    assert!(
        capture(&repo, &base)
            .expect_err("never follow a parent symlink")
            .contains("parent component")
    );
    fs::remove_file(repo.join("nested")).expect("unlink only symlink");
    fs::create_dir(repo.join("nested")).expect("restore directory");
    fs::write(repo.join("nested/file"), b"original").expect("restore nested");
    git(
        &repo,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{base},submodule"),
        ],
    );
    assert!(
        capture(&repo, &base)
            .expect_err("submodule blocked")
            .contains("submodules")
    );
    git(&repo, &["update-index", "--force-remove", "submodule"]);
    fs::write(repo.join("too-large"), vec![0; files::FILE_LIMIT + 1]).expect("oversize");
    assert!(
        capture(&repo, &base)
            .expect_err("oversize blocked")
            .contains("oversized")
    );
    fs::remove_file(repo.join("too-large")).expect("remove oversized fixture");
    let blob = git(&repo, &["rev-parse", "HEAD:tracked"]);
    git(&repo, &["update-index", "--force-remove", "tracked"]);
    let mut child = Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["update-index", "--index-info"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .expect("index fixture");
    child
        .stdin
        .take()
        .expect("index input")
        .write_all(format!("100644 {blob} 1\ttracked\n100644 {blob} 2\ttracked\n").as_bytes())
        .expect("unmerged entries");
    assert!(child.wait().expect("index wait").success());
    assert!(
        capture(&repo, &base)
            .expect_err("unmerged index blocked")
            .contains("unmerged")
    );
}
#[test]
fn head_index_and_worktree_changes_each_invalidate_the_source_identity() {
    let (_temp, repo, base) = fixture();
    let first = capture(&repo, &base).expect("source");
    fs::write(repo.join("tracked"), b"B\n").expect("edit");
    let changed = capture(&repo, &base).expect("working change");
    assert_ne!(first.source.fingerprint, changed.source.fingerprint);
    git(&repo, &["add", "tracked"]);
    let staged = capture(&repo, &base).expect("stage change");
    assert_ne!(changed.source.fingerprint, staged.source.fingerprint);
    commit(&repo, "commit change");
    let committed = capture(&repo, &base).expect("head change");
    assert_ne!(staged.source.fingerprint, committed.source.fingerprint);
}
#[test]
fn artifact_failures_never_publish_a_snapshot_and_retained_bytes_detect_tampering() {
    let (temp, repo, base) = fixture();
    let captured = capture(&repo, &base).expect("source");
    fs::create_dir(temp.path().join("artifacts")).expect("app artifact root");
    fs::set_permissions(
        temp.path().join("artifacts"),
        fs::Permissions::from_mode(0o700),
    )
    .expect("private");
    fs::write(temp.path().join("artifacts/task"), b"fault").expect("injected artifact fault");
    assert!(retain(temp.path(), "task", None, &captured).is_err());
    fs::remove_file(temp.path().join("artifacts/task")).expect("remove injected fault");
    let retained = retain(temp.path(), "task", None, &captured).expect("retained");
    let blob = &captured.source.worktree[0].blob;
    fs::write(retained.directory.join("blobs").join(blob), b"tampered")
        .expect("external artifact edit");
    assert!(
        read(&retained, blob)
            .expect_err("tampering blocked")
            .contains("digest")
    );
    fs::remove_file(retained.directory.join("blobs").join(blob))
        .expect("remove modified fixture blob");
    symlink(
        repo.join("tracked"),
        retained.directory.join("blobs").join(blob),
    )
    .expect("external blob link");
    assert!(read(&retained, blob).is_err());
}
#[test]
fn mutation_between_capture_passes_is_rejected() {
    let (_temp, repo, base) = fixture();
    assert!(
        capture_between(&repo, &base, || fs::write(
            repo.join("tracked"),
            b"external edit"
        )
        .expect("concurrent editor"))
        .expect_err("concurrent edit blocked")
        .contains("changed during")
    );
}

#[test]
fn retained_review_pages_keep_requirements_original_dirty_work_and_staged_only_content() {
    use crate::core::outcomes::{
        Action, Assessment, Implementation, Review, Verdict, Verification,
    };
    let (temp, repo, base) = fixture();
    fs::write(repo.join("tracked"), b"B\n").expect("user staged");
    git(&repo, &["add", "tracked"]);
    fs::write(repo.join("tracked"), b"A\n").expect("user worktree");
    let initial_capture = capture(&repo, &base).expect("initial dirty bytes");
    let initial = retain(temp.path(), "task", None, &initial_capture).expect("initial snapshot");
    fs::write(
        repo.join("greeting.py"),
        b"def greeting(): return 'hello'\n",
    )
    .expect("task file");
    let current = capture(&repo, &base).expect("task versions");
    let verification = Verification {
        checks: vec![],
        gaps: vec!["Read-only reviewer did not rerun tests".into()],
    };
    let context = crate::core::snapshot::Context {
        execution_evidence: vec![],
        title: "Greeting task".into(),
        objective: "Add a greeting function".into(),
        acceptance: "Greeting test passes".into(),
        implementation_execution: "implementation-id".into(),
        review_execution: "review-id".into(),
        implementation: Implementation {
            summary: "Added greeting".into(),
            files_changed: vec!["greeting.py".into()],
            verification: verification.clone(),
        },
        review: Review {
            verdict: Verdict::Approved,
            summary: "Reviewed greeting".into(),
            findings: vec![],
            verification,
        },
        assessment: Assessment {
            action: Action::ReadyForHuman,
            reason: "Requirements addressed; verification gap shown".into(),
            instructions: None,
            review_execution_id: "review-id".into(),
            accepted_findings: vec![],
            disputed_findings: vec![],
        },
    };
    let snapshot = retain_review(temp.path(), "task", &initial, &current, context)
        .expect("ready snapshot and report");
    let mut offset = 0;
    let mut text = String::new();
    loop {
        let page = review_page(&snapshot, offset, 512).expect("bounded retained page");
        assert!(page.text.len() <= 512);
        text.push_str(&page.text);
        if page.eof {
            break;
        }
        assert!(page.next_offset > offset);
        offset = page.next_offset;
    }
    for expected in [
        "Greeting task",
        "Add a greeting function",
        "Greeting test passes",
        "Added greeting",
        "review-id",
        "Read-only reviewer did not rerun tests",
        "Initial staged changes",
        "+B",
        "Initial working changes",
        "Task untracked changes",
        "def greeting()",
    ] {
        assert!(text.contains(expected), "report missing {expected}");
    }
    fs::write(repo.join("tracked"), b"later\n").expect("external edit");
    assert_eq!(
        review_page(&snapshot, 0, 512)
            .expect("immutable approved view")
            .text,
        &text[..512]
    );
    assert!(review_page(&snapshot, 0, 16385).is_err());
}
