use super::super::{Store, todo};
use crate::core::execution::{Execution, Update};
use crate::ipc::{Operation, Request, ResponseBody, Todo, TodoDraft};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
fn git(repo: &Path, args: &[&str]) {
    assert!(
        std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .status()
            .expect("fixture Git")
            .success()
    );
}
fn request(id: &str, operation: Operation) -> Request {
    Request {
        version: crate::ipc::VERSION,
        request_id: id.into(),
        operation,
    }
}
fn fixture() -> (tempfile::TempDir, Store, PathBuf, Todo) {
    let root = tempfile::tempdir().expect("isolated native storage fixture");
    let repo = root.path().join("repo");
    fs::create_dir(&repo).expect("repo");
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "base",
        ],
    );
    fs::write(repo.join("user.txt"), b"original dirty bytes").expect("dirty source");
    let executable = root.path().join("explicit-native-fixture.py");
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/native_codex_fixture.py"),
        &executable,
    )
    .expect("selected fixture executable");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).expect("executable");
    fs::write(
        root.path().join("menda.conf"),
        format!(
            "agent codex command {}\nstep_timeout_seconds 20\n",
            executable.display()
        ),
    )
    .expect("fixture configuration");
    let mut store = Store::open(&root.path().join("menda.db")).expect("store");
    let ResponseBody::Mutation { change, .. } = store
        .handle(&request(
            "save",
            Operation::CreateTodo {
                draft: TodoDraft {
                    repo_path: repo.to_string_lossy().into_owned(),
                    base_branch: None,
                    title: "Greeting".into(),
                    objective: "Add a greeting and a test".into(),
                    acceptance: "Tests pass".into(),
                },
            },
        ))
        .expect("save")
    else {
        panic!("mutation")
    };
    (root, store, repo, change.todo)
}
fn start(store: &mut Store, task: &Todo) -> Result<ResponseBody, crate::ipc::Fault> {
    store.handle(&request(
        "start",
        Operation::Start {
            consent: true,
            choice: Default::default(),
            id: task.id.clone(),
            expected_revision: task.revision,
            scenario: Default::default(),
        },
    ))
}
fn complete(store: &mut Store) -> Execution {
    let execution = store
        .execution_job(None, Update::Inspect)
        .expect("dispatch")
        .expect("queued invocation");
    let id = execution.id.clone();
    let outcome = crate::runner::run(execution, Default::default(), |update| {
        store
            .execution_job(Some(&id), update)
            .map_err(|e| e.message)?
            .ok_or_else(|| "execution missing".into())
    });
    assert!(outcome.success && outcome.stopped, "{outcome:?}");
    store
        .execution_job(
            Some(&id),
            Update::Finished {
                success: outcome.success,
                stopped: outcome.stopped,
                reason: outcome.reason,
                exit_code: outcome.exit_code,
            },
        )
        .expect("persist safely stopped result")
        .expect("execution")
}
#[test]
fn external_edit_after_implementation_blocks_review_without_adopting_the_edit() {
    let (_root, mut store, repo, task) = fixture();
    start(&mut store, &task).expect("authorized Start");
    let initial = todo(&store.connection, &task.id)
        .expect("initial")
        .production
        .expect("native state")
        .expected_fingerprint;
    complete(&mut store);
    complete(&mut store);
    let accepted = todo(&store.connection, &task.id)
        .expect("implemented")
        .production
        .expect("native state")
        .expected_fingerprint;
    assert_ne!(
        initial, accepted,
        "implementation changes are accepted only after its validated stopped finish"
    );
    fs::write(repo.join("user.txt"), b"external edit between steps").expect("external editor");
    assert!(matches!(
        store.dispatch().expect("blocked boundary"),
        crate::core::execution::Dispatch::Changed
    ));
    let blocked = todo(&store.connection, &task.id).expect("blocked task");
    assert_eq!(blocked.status, crate::core::models::TodoStatus::Blocked);
    assert_eq!(
        blocked
            .production
            .expect("native state")
            .expected_fingerprint,
        accepted
    );
    let count: i64 = store
        .connection
        .query_row(
            "SELECT count(*) FROM executions WHERE workstream_id=?1",
            [task.id],
            |r| r.get(0),
        )
        .expect("history");
    assert_eq!(count, 2, "Review was not launched");
    assert_eq!(
        store
            .connection
            .query_row("SELECT count(*) FROM workspace_reservations", [], |r| r
                .get::<_, i64>(0))
            .expect("reservation"),
        1
    );
}

#[test]
fn ancestor_sync_failure_never_publishes_an_initial_snapshot_reference() {
    let (root, mut store, repo, task) = fixture();
    crate::snapshots::fail_next_directory_sync(root.path());
    let error = start(&mut store, &task)
        .expect_err("ancestor durability is required before initial publication");
    assert!(error.message.contains("ancestor sync failure"), "{error:?}");
    let unchanged = todo(&store.connection, &task.id).expect("unchanged Todo");
    assert_eq!(unchanged.status, crate::core::models::TodoStatus::Todo);
    assert!(
        unchanged.production.is_none()
            && unchanged.workflow.is_none()
            && unchanged.checkout.is_none()
    );
    for table in ["review_snapshots", "executions", "workspace_reservations"] {
        let count: i64 = store
            .connection
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .expect("unpublished records");
        assert_eq!(count, 0, "no {table} after failed ancestor sync");
    }
    assert_eq!(
        fs::read(repo.join("user.txt")).expect("original user content"),
        b"original dirty bytes"
    );
}

#[test]
fn ancestor_sync_failure_never_publishes_a_pending_review_reference() {
    let (root, mut store, _repo, task) = fixture();
    start(&mut store, &task).expect("authorized Start");
    complete(&mut store);
    complete(&mut store);
    complete(&mut store);
    crate::snapshots::fail_next_directory_sync(root.path());
    complete(&mut store);
    let blocked = todo(&store.connection, &task.id).expect("blocked readiness");
    assert_eq!(blocked.status, crate::core::models::TodoStatus::Blocked);
    let production = blocked.production.expect("native state");
    assert!(production.pending_snapshot.is_none() && production.review_snapshot.is_none());
    let pending: i64 = store
        .connection
        .query_row(
            "SELECT count(*) FROM review_snapshots WHERE state='pending'",
            [],
            |r| r.get(0),
        )
        .expect("no published pending snapshot");
    assert_eq!(pending, 0);
    let initial: i64 = store
        .connection
        .query_row(
            "SELECT count(*) FROM review_snapshots WHERE state='initial'",
            [],
            |r| r.get(0),
        )
        .expect("retained initial");
    assert_eq!(initial, 1);
    assert_eq!(
        store
            .connection
            .query_row("SELECT count(*) FROM workspace_reservations", [], |r| r
                .get::<_, i64>(0))
            .expect("retained owner"),
        1
    );
}

#[test]
fn deleting_queued_native_task_prevents_any_invocation_and_retains_initial_evidence() {
    let (root, mut store, repo, task) = fixture();
    start(&mut store, &task).expect("authorized queued native task");
    let task = todo(&store.connection, &task.id).expect("queued");
    let initial = task
        .production
        .as_ref()
        .expect("production")
        .initial_snapshot
        .clone();
    store
        .handle(&request(
            "delete",
            Operation::DeleteTodo {
                id: task.id.clone(),
                expected_revision: task.revision,
            },
        ))
        .expect("delete queued owner");
    drop(store);
    let mut store =
        Store::open(&root.path().join("menda.db")).expect("restart skips deleted native queue");
    assert!(todo(&store.connection, &task.id).is_err());
    assert!(matches!(
        store.dispatch().expect("no tombstone dispatch"),
        crate::core::execution::Dispatch::Idle
    ));
    let executions: i64 = store
        .connection
        .query_row("SELECT count(*) FROM executions", [], |r| r.get(0))
        .expect("no launches");
    assert_eq!(executions, 0);
    assert!(super::super::snapshots::load(&store.connection, &task.id, &initial).is_ok());
    assert_eq!(
        fs::read(repo.join("user.txt")).expect("original source"),
        b"original dirty bytes"
    );
}

#[test]
fn deleting_stopped_native_review_retains_real_snapshots_logs_and_outcomes() {
    let (root, mut store, repo, task) = fixture();
    start(&mut store, &task).expect("authorized explicit native fixture");
    for _ in 0..4 {
        complete(&mut store);
    }
    let task = todo(&store.connection, &task.id).expect("ready for review");
    assert_eq!(task.status, crate::core::models::TodoStatus::NeedsReview);
    let pending = task
        .production
        .as_ref()
        .expect("production")
        .pending_snapshot
        .as_ref()
        .expect("pending")
        .clone();
    let snapshot = super::super::snapshots::load(&store.connection, &task.id, &pending)
        .expect("retained review");
    let executions = super::super::execution::history(&store.connection, &task.id)
        .expect("actual stopped fixture outcomes");
    assert_eq!(executions.len(), 4);
    store
        .handle(&request(
            "delete",
            Operation::DeleteTodo {
                id: task.id.clone(),
                expected_revision: task.revision,
            },
        ))
        .expect("delete stopped native review");
    drop(store);
    let mut store =
        Store::open(&root.path().join("menda.db")).expect("restart skips deleted native review");
    assert!(todo(&store.connection, &task.id).is_err());
    crate::snapshots::verify(&snapshot).expect("retained immutable review");
    for execution in executions {
        assert!(execution.spec.artifacts.join("stdout.log").exists());
        assert!(execution.native_result.is_some());
    }
    let state: String = store
        .connection
        .query_row(
            "SELECT state FROM review_snapshots WHERE id=?1",
            [&pending],
            |r| r.get(0),
        )
        .expect("invalidated approval");
    assert_eq!(state, "invalidated");
    assert_eq!(
        fs::read(repo.join("user.txt")).expect("original bytes"),
        b"original dirty bytes"
    );
    assert!(
        store
            .dispatch()
            .is_ok_and(|next| matches!(next, crate::core::execution::Dispatch::Idle))
    );
}

#[test]
fn deleting_stopped_blocked_native_task_survives_restart_without_a_replacement() {
    let (root, mut store, repo, task) = fixture();
    fs::create_dir(root.path().join("artifacts")).expect("test scenario directory");
    fs::set_permissions(
        root.path().join("artifacts"),
        fs::Permissions::from_mode(0o700),
    )
    .expect("private test artifacts");
    fs::write(root.path().join("artifacts/native-scenario"), "fail_plan")
        .expect("explicit failing native-envelope scenario");
    start(&mut store, &task).expect("authorized explicit native fixture");
    let execution = store
        .execution_job(None, Update::Inspect)
        .expect("dispatch")
        .expect("invocation");
    let id = execution.id.clone();
    let artifacts = execution.spec.artifacts.clone();
    let outcome = crate::runner::run(execution, Default::default(), |update| {
        store
            .execution_job(Some(&id), update)
            .map_err(|e| e.message)?
            .ok_or_else(|| "execution missing".into())
    });
    assert!(!outcome.success && outcome.stopped, "{outcome:?}");
    store
        .execution_job(
            Some(&id),
            Update::Finished {
                success: outcome.success,
                stopped: outcome.stopped,
                reason: outcome.reason,
                exit_code: outcome.exit_code,
            },
        )
        .expect("persist stopped failure");
    let task = todo(&store.connection, &task.id).expect("blocked native task");
    assert_eq!(task.status, crate::core::models::TodoStatus::Blocked);
    store
        .handle(&request(
            "delete",
            Operation::DeleteTodo {
                id: task.id.clone(),
                expected_revision: task.revision,
            },
        ))
        .expect("delete stopped blocked native task");
    drop(store);
    let mut store = Store::open(&root.path().join("menda.db"))
        .expect("native tombstone does not break startup");
    assert!(todo(&store.connection, &task.id).is_err());
    assert!(matches!(
        store.dispatch().expect("no replacement"),
        crate::core::execution::Dispatch::Idle
    ));
    let retained =
        super::super::execution::history(&store.connection, &task.id).expect("retained audit");
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].id, id);
    assert!(matches!(
        retained[0].phase,
        crate::core::execution::Phase::Finished { stopped: true, .. }
    ));
    assert!(artifacts.join("stdout.log").exists());
    assert_eq!(
        fs::read(repo.join("user.txt")).expect("original source"),
        b"original dirty bytes"
    );
}
