use super::*;
use crate::core::workspace::{Managed, State};
use crate::ipc::VERSION;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git(repo: &Path, args: &[&str]) -> Vec<u8> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .expect("fixture Git");
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}
fn text(repo: &Path, args: &[&str]) -> String {
    String::from_utf8(git(repo, args))
        .expect("Git UTF-8")
        .trim()
        .to_owned()
}
fn request(id: &str, operation: Operation) -> Request {
    Request {
        version: VERSION,
        request_id: id.into(),
        operation,
    }
}
fn fixture() -> (tempfile::TempDir, Store, PathBuf, Todo) {
    let directory = tempfile::tempdir().expect("isolated fixture");
    let repo = directory.path().join("repo");
    fs::create_dir(&repo).expect("repo");
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    fs::write(repo.join("tracked"), "base\n").expect("tracked");
    git(&repo, &["add", "tracked"]);
    git(
        &repo,
        &[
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
            "-m",
            "base",
        ],
    );
    let mut store = Store::open(&directory.path().join("menda.db")).expect("database");
    store.config.worktree_directory = directory.path().join("managed");
    let draft = TodoDraft {
        repo_path: repo.to_str().expect("path").into(),
        base_branch: Some("main".into()),
        title: "Task".into(),
        objective: "Implement".into(),
        acceptance: String::new(),
    };
    let ResponseBody::Mutation { change, .. } = store
        .handle(&request("create", Operation::CreateTodo { draft }))
        .expect("save")
    else {
        panic!("mutation");
    };
    // This fixture represents a legacy Todo saved before normal Start changed to Current.
    let mut task = change.todo;
    task.planned = Some(
        store
            .config
            .planned(repo.to_str().expect("path"), Some("main"))
            .expect("legacy planned base"),
    );
    store
        .connection
        .execute(
            "UPDATE tasks SET planned=?1 WHERE id=?2",
            params![
                serde_json::to_string(&task.planned).expect("legacy settings"),
                task.id
            ],
        )
        .expect("legacy fixture");
    (directory, store, repo, task)
}
/// Save a ready managed worktree as the retired Start operation did.
/// Menda no longer creates these, but it still reconciles, reserves, and releases them.
fn start(store: &mut Store, task: &Todo) -> Result<ResponseBody, Fault> {
    let repo: String = store.connection.query_row(
        "SELECT repo_path FROM projects WHERE id=?1",
        [&task.project_id],
        |row| row.get(0),
    )?;
    let mut effective = store.config.planned(
        &repo,
        task.planned.as_ref().map(|p| p.base_branch_choice.as_str()),
    )?;
    effective.workspace_mode = crate::core::settings::WorkspaceMode::Worktree;
    let source = PathBuf::from(&repo);
    let mut managed = Managed {
        owner: task.id.clone(),
        token: uuid::Uuid::new_v4().to_string(),
        repository: crate::worktrees::repository(&source)?,
        base_commit: crate::worktrees::commit(&source, &effective.base_branch)?,
        path: crate::worktrees::test_fixture::destination(
            &effective.worktree_directory,
            &task.project_id,
            &task.id,
            &source,
        )?,
        source,
        base_branch: effective.base_branch.clone(),
        branch: format!("menda/{}", task.id),
        effective,
        state: State::Intent,
        owned: None,
    };
    store.connection.execute("INSERT INTO workspace_reservations(workstream_id,repository,branch,path,token) VALUES(?1,?2,?3,?4,?5)", params![task.id,serde_json::to_string(&managed.repository)?,managed.branch,managed.path.to_string_lossy(),managed.token])?;
    managed.owned = Some(crate::worktrees::test_fixture::provision(&managed)?);
    managed.state = State::Ready;
    let transaction = store.connection.transaction()?;
    super::reservations::retain_managed(&transaction, &task.id, &managed)?;
    let mut saved = todo(&transaction, &task.id)?;
    saved.status = TodoStatus::Blocked;
    saved.planned = Some(managed.effective.clone());
    saved.managed = Some(managed);
    saved.revision += 1;
    transaction.execute(
        "UPDATE tasks SET status='blocked',managed=?1,planned=?2,revision=?3 WHERE id=?4",
        params![
            serde_json::to_string(&saved.managed)?,
            serde_json::to_string(&saved.planned)?,
            saved.revision,
            saved.id
        ],
    )?;
    let project = transaction.query_row(
        "SELECT id,name,repo_path,created_at,registration FROM projects WHERE id=?1",
        [&saved.project_id],
        read_project,
    )?;
    let response = record_change(
        &transaction,
        &store.database_id,
        "WorkspaceProvisioningFinished",
        Change {
            project,
            todo: saved,
        },
        timestamp()?,
    )?;
    transaction.commit()?;
    Ok(response)
}
fn started(response: ResponseBody) -> Todo {
    let ResponseBody::Mutation { change, .. } = response else {
        panic!("mutation");
    };
    change.todo
}
fn reservations(store: &Store) -> i64 {
    store
        .connection
        .query_row("SELECT count(*) FROM workspace_reservations", [], |row| {
            row.get(0)
        })
        .expect("reservations")
}

#[test]
fn aliases_and_linked_checkouts_have_one_repository_identity() {
    let (directory, mut store, repo, task) = fixture();
    let alias = directory.path().join("alias");
    std::os::unix::fs::symlink(&repo, &alias).expect("alias");
    let registered = store
        .handle(&request(
            "alias",
            Operation::RegisterProject {
                hex: None,
                name: None,
                repo_path: alias.to_str().expect("path").into(),
            },
        ))
        .expect("register alias");
    let ResponseBody::Project { project, .. } = registered else {
        panic!("project");
    };
    assert_eq!(project.id, task.project_id);
    let linked = directory.path().join("linked");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            linked.to_str().expect("path"),
            "HEAD",
        ],
    );
    assert_eq!(
        crate::worktrees::repository(&repo).expect("repo"),
        crate::worktrees::repository(&linked).expect("linked")
    );
}
#[test]
fn ready_workspace_replacement_or_missing_token_blocks_but_keeps_reservation() {
    for tamper in ["token", "lock", "head", "workspace"] {
        let (_directory, mut store, repo, task) = fixture();
        let saved = started(start(&mut store, &task).expect("Start"));
        let managed = saved.managed.expect("managed");
        match tamper {
            "token" => {
                git(
                    &repo,
                    &[
                        "update-ref",
                        "-d",
                        &format!("refs/menda/ownership/{}", managed.token),
                    ],
                );
            }
            "lock" => {
                fs::write(
                    managed
                        .owned
                        .as_ref()
                        .expect("owned")
                        .git_directory
                        .path
                        .join("locked"),
                    "foreign",
                )
                .expect("foreign lock");
            }
            "head" => {
                git(&managed.path, &["checkout", "--quiet", "--detach"]);
            }
            _ => {
                fs::rename(&managed.path, managed.path.with_file_name("saved")).expect("move");
                fs::create_dir(&managed.path).expect("replacement");
            }
        }
        store.reconcile_managed().expect("reconcile");
        let blocked = todo(&store.connection, &task.id).expect("blocked");
        assert!(
            matches!(
                blocked.managed.as_ref().expect("managed").state,
                State::Blocked { .. }
            ),
            "{tamper}"
        );
        assert_eq!(reservations(&store), 1);
        assert_eq!(
            blocked.managed.expect("managed").owned,
            managed.owned,
            "identity evidence must survive blocking"
        );
    }
}

#[test]
fn reservation_uniqueness_rejects_an_alias_of_an_owned_path() {
    let (_directory, mut store, _repo, task) = fixture();
    let saved = started(start(&mut store, &task).expect("Start"));
    let managed = saved.managed.expect("managed");
    let other = store
        .handle(&request(
            "other",
            Operation::CreateTodo {
                draft: TodoDraft {
                    repo_path: managed.source.to_str().expect("source").into(),
                    base_branch: None,
                    title: "Other".into(),
                    objective: "Other task".into(),
                    acceptance: String::new(),
                },
            },
        ))
        .expect("other Todo");
    let other = started(other);
    let result = store.connection.execute("INSERT INTO workspace_reservations(workstream_id,repository,branch,path,token) VALUES(?1,?2,'different',?3,'different')",params![other.id,serde_json::to_string(&managed.repository).expect("repository"),managed.path.to_string_lossy()]);
    assert!(result.is_err(), "owned canonical path must be unique");
    assert_eq!(reservations(&store), 1);
}

fn pending_intent(store: &mut Store, repo: &Path, task: &Todo) -> Managed {
    let effective = store
        .config
        .planned(repo.to_str().expect("source"), Some("main"))
        .expect("effective");
    let managed = Managed {
        owner: task.id.clone(),
        token: uuid::Uuid::new_v4().to_string(),
        repository: crate::worktrees::repository(repo).expect("repository"),
        source: repo.to_owned(),
        base_branch: "main".into(),
        base_commit: text(repo, &["rev-parse", "main"]),
        branch: format!("menda/{}", task.id),
        path: crate::worktrees::test_fixture::destination(
            &effective.worktree_directory,
            &task.project_id,
            &task.id,
            repo,
        )
        .expect("destination"),
        effective,
        state: State::Intent,
        owned: None,
    };
    store
        .connection
        .execute(
            "UPDATE tasks SET managed=?1,status='blocked',revision=2 WHERE id=?2",
            params![serde_json::to_string(&managed).expect("intent"), task.id],
        )
        .expect("intent");
    store.connection.execute("INSERT INTO workspace_reservations(workstream_id,repository,branch,path,token) VALUES(?1,?2,?3,?4,?5)",params![task.id,serde_json::to_string(&managed.repository).expect("repo"),managed.branch,managed.path.to_string_lossy(),managed.token]).expect("reserve");
    let operation = serde_json::json!({
        "kind": "prepare_legacy_fixture", "id": task.id, "expected_revision": task.revision,
    });
    store.connection.execute("INSERT INTO provisioning_requests(request_id,operation,workstream_id) VALUES('start',?1,?2)",params![operation.to_string(),task.id]).expect("receipt");
    managed
}
#[test]
fn restart_fences_absent_branch_only_and_unproven_matching_resources_without_retry() {
    for partial in ["absent", "owned-branch", "unproven-worktree"] {
        let (directory, mut store, repo, task) = fixture();
        let managed = pending_intent(&mut store, &repo, &task);
        if partial == "owned-branch" {
            use std::os::unix::fs::DirBuilderExt;
            let parent = managed.path.parent().expect("claim");
            fs::DirBuilder::new()
                .mode(0o700)
                .create(parent)
                .expect("claim directory");
            fs::write(
                parent.join("owner"),
                format!("menda:{}:{}", managed.owner, managed.token),
            )
            .expect("receipt");
            fs::set_permissions(parent.join("owner"), fs::Permissions::from_mode(0o600))
                .expect("receipt mode");
            crate::git_command::run(&repo,&["update-ref","--stdin"],Some(&format!("start\ncreate refs/heads/{} {}\ncreate refs/menda/ownership/{} {}\nprepare\ncommit\n",managed.branch,managed.base_commit,managed.token,managed.base_commit))).expect("branch claim");
        } else if partial == "unproven-worktree" {
            git(
                &repo,
                &[
                    "worktree",
                    "add",
                    "--quiet",
                    "-b",
                    &managed.branch,
                    managed.path.to_str().expect("path"),
                    &managed.base_commit,
                ],
            );
        }
        let refs = git(&repo, &["for-each-ref"]);
        let listing = git(&repo, &["worktree", "list", "--porcelain"]);
        drop(store);
        let mut reopened = Store::open(&directory.path().join("menda.db")).expect("restart");
        let blocked = todo(&reopened.connection, &task.id).expect("blocked");
        assert!(
            matches!(
                blocked.managed.as_ref().expect("managed").state,
                State::Blocked { .. }
            ),
            "{partial}"
        );
        assert_eq!(reservations(&reopened), 1);
        let conflict = reopened
            .handle(&request("start", Operation::ListTodos))
            .expect_err("the recorded intent keeps its request ID");
        assert_eq!(conflict.code, "request_id_conflict");
        assert_eq!(git(&repo, &["for-each-ref"]), refs);
        assert_eq!(git(&repo, &["worktree", "list", "--porcelain"]), listing);
    }
}

#[test]
fn metadata_created_before_checkout_completion_never_recovers_as_ready() {
    use std::os::unix::fs::DirBuilderExt;
    let (directory, mut store, repo, task) = fixture();
    let managed = pending_intent(&mut store, &repo, &task);
    let parent = managed.path.parent().expect("claim directory");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(parent)
        .expect("private claim");
    fs::write(
        parent.join("owner"),
        format!("menda:{}:{}", managed.owner, managed.token),
    )
    .expect("ownership receipt");
    fs::set_permissions(parent.join("owner"), fs::Permissions::from_mode(0o600))
        .expect("receipt mode");
    crate::git_command::run(
        &repo,
        &["update-ref", "--stdin"],
        Some(&format!(
            "start\ncreate refs/heads/{} {}\ncreate refs/menda/ownership/{} {}\nprepare\ncommit\n",
            managed.branch, managed.base_commit, managed.token, managed.base_commit
        )),
    )
    .expect("atomic branch claim");
    // --no-checkout creates the same ownership/HEAD registration boundary that
    // exists while Git is still populating tracked files and writing its index.
    crate::git_command::run(
        &repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "--no-checkout",
            "--lock",
            "--reason",
            &format!("menda:{}:{}", managed.owner, managed.token),
            managed.path.to_str().expect("path"),
            &managed.branch,
        ],
        None,
    )
    .expect("Git metadata boundary");
    assert!(managed.path.join(".git").is_file());
    assert!(!managed.path.join("tracked").exists());
    let git_directory =
        crate::git_command::text(&managed.path, &["rev-parse", "--absolute-git-dir"])
            .expect("Git directory");
    assert!(!Path::new(&git_directory).join("index").exists());
    assert!(!parent.join("checkout-completed").exists());
    let refs = git(&repo, &["for-each-ref"]);
    drop(store);
    let mut reopened = Store::open(&directory.path().join("menda.db")).expect("restart");
    let blocked = todo(&reopened.connection, &task.id).expect("blocked");
    let recovered = blocked.managed.as_ref().expect("managed intent");
    let State::Blocked { reason } = &recovered.state else {
        panic!(
            "incomplete checkout must remain blocked: {:?}",
            recovered.state
        );
    };
    assert!(reason.contains("completion receipt"), "{reason}");
    assert_eq!(reservations(&reopened), 1);
    reopened.reconcile_managed().expect("reconcile again");
    assert_eq!(
        todo(&reopened.connection, &task.id)
            .expect("still blocked")
            .managed,
        blocked.managed
    );
    assert!(
        !managed.path.join("tracked").exists(),
        "recovery must not finish checkout"
    );
    assert_eq!(git(&repo, &["for-each-ref"]), refs);
}

#[path = "reservation_tests.rs"]
mod reservation_tests;

#[test]
fn deleting_completed_managed_preparation_keeps_workspace_branch_and_completion_receipt() {
    let (_root, mut store, repo, task) = fixture();
    let task = started(start(&mut store, &task).expect("managed preparation"));
    let managed = task.managed.as_ref().expect("managed");
    fs::write(managed.path.join("retained.txt"), "workspace user work").expect("dirty workspace");
    let branch = text(&repo, &["rev-parse", &managed.branch]);
    store
        .handle(&request(
            "delete",
            Operation::DeleteTodo {
                id: task.id.clone(),
                expected_revision: task.revision,
            },
        ))
        .expect("delete proven managed task");
    assert_eq!(reservations(&store), 0);
    assert_eq!(
        fs::read_to_string(managed.path.join("retained.txt")).expect("kept dirty files"),
        "workspace user work"
    );
    assert_eq!(text(&repo, &["rev-parse", &managed.branch]), branch);
    assert!(crate::worktrees::reconcile(managed).is_ok());
}

#[test]
fn deleting_incomplete_managed_intent_never_releases_ownership() {
    let (_root, mut store, repo, task) = fixture();
    pending_intent(&mut store, &repo, &task);
    let task = todo(&store.connection, &task.id).expect("pending managed task");
    assert_eq!(
        store
            .handle(&request(
                "delete",
                Operation::DeleteTodo {
                    id: task.id.clone(),
                    expected_revision: task.revision
                }
            ))
            .expect_err("unproven managed completion")
            .code,
        "delete_uncertain"
    );
    assert_eq!(reservations(&store), 1);
}

#[test]
fn manual_launch_without_a_saved_workspace_starts_in_the_repository() {
    use crate::core::settings::Provider;

    let (_directory, mut store, repo, task) = fixture();
    assert!(task.managed.is_none() && task.checkout.is_none());
    let repo = repo.canonicalize().expect("canonical repository");
    for (provider, command) in [(Provider::Codex, "codex"), (Provider::Claude, "claude")] {
        let ResponseBody::InteractiveLaunch {
            directory,
            command: executable,
            execution_id,
            session_id,
            ..
        } = store
            .handle(&request(
                command,
                Operation::StartInteractive {
                    parent_execution_id: None,
                    owner_pid: std::process::id(),
                    id: task.id.clone(),
                    provider,
                },
            ))
            .expect("manual launch context")
        else {
            panic!("expected interactive launch")
        };
        assert_eq!(directory, repo);
        assert_eq!(executable, Path::new(command));
        assert_eq!(
            session_id.is_some(),
            provider == Provider::Claude,
            "only Claude accepts a session ID chosen by Menda"
        );
        let execution = super::execution::load(&store.connection, &execution_id)
            .expect("saved interactive execution");
        assert!(execution.interactive());
        assert_eq!(execution.spec.directory, repo);
        assert_eq!(execution.lead.expect("provider").workspace.path, repo);
    }
    assert_eq!(reservations(&store), 0, "a manual session reserves nothing");
    assert!(
        todo(&store.connection, &task.id)
            .expect("saved task")
            .managed
            .is_none()
    );
}

#[test]
fn manual_launch_uses_the_saved_worktree_after_restart() {
    use crate::core::settings::Provider;

    let (directory, mut store, repo, task) = fixture();
    let saved = started(start(&mut store, &task).expect("saved managed workspace"));
    let managed = saved.managed.as_ref().expect("managed workspace");
    let workspace = &managed.path;
    assert_ne!(&repo, workspace);
    drop(store);

    let mut store = Store::open(&directory.path().join("menda.db")).expect("reopen fixture store");
    let reopened = todo(&store.connection, &saved.id).expect("saved task after restart");
    let retained = reopened
        .managed
        .as_ref()
        .expect("retained managed workspace");
    assert_eq!(retained.state, State::Ready);
    assert_eq!(retained.effective, managed.effective);
    assert_eq!(retained.owned, managed.owned);

    for (provider, command) in [(Provider::Codex, "codex"), (Provider::Claude, "claude")] {
        let response = store
            .handle(&request(
                command,
                Operation::StartInteractive {
                    parent_execution_id: None,
                    owner_pid: std::process::id(),
                    id: saved.id.clone(),
                    provider,
                },
            ))
            .expect("manual launch context");
        let ResponseBody::InteractiveLaunch {
            directory,
            command: executable,
            execution_id,
            ..
        } = response
        else {
            panic!("expected interactive launch")
        };
        store
            .handle(&request(
                &format!("{command}-pid"),
                Operation::InteractiveStarted {
                    execution_id: execution_id.clone(),
                    pid: i32::MAX as u32,
                },
            ))
            .expect("attach the PTY");
        let message = format!("Update from {command}");
        store
            .handle(&request(
                &format!("{command}-report"),
                Operation::ReportTask {
                    execution_id: execution_id.clone(),
                    report: crate::core::task_report::Status::Update(message.clone()).into(),
                },
            ))
            .expect("interactive report");
        assert_eq!(
            todo(&store.connection, &saved.id)
                .unwrap()
                .task_report
                .unwrap()
                .status,
            crate::core::task_report::Status::Update(message)
        );
        assert_eq!(directory, *workspace);
        assert_eq!(executable, std::path::Path::new(command));
        assert!(
            super::execution::load(&store.connection, &execution_id)
                .unwrap()
                .interactive()
        );
    }
    assert!(
        store
            .reconcile_interactive()
            .expect("check dead desktop processes")
    );
    let interrupted:i64=store.connection.query_row("SELECT count(*) FROM executions WHERE kind='interactive' AND active=0 AND json_extract(record,'$.phase.phase')='interrupted'",[],|row|row.get(0)).unwrap();
    assert_eq!(interrupted, 2);
    let session = todo(&store.connection, &saved.id)
        .unwrap()
        .sessions
        .remove(0);
    assert_eq!(session.attention, crate::core::execution::Attention::Failed);
    assert!(!session.active);
    let bindings: u32 = store
        .connection
        .query_row("SELECT count(*) FROM main_sessions", [], |row| row.get(0))
        .expect("saved bindings");
    assert_eq!(bindings, 0);
}
