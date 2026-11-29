use super::super::*;
use crate::core::checkout::Choice;
use crate::core::execution::{Execution, Phase, Spec};
use std::fs;
use std::path::PathBuf;

fn request(id: &str, operation: Operation) -> Request {
    Request {
        version: crate::ipc::VERSION,
        request_id: id.into(),
        operation,
    }
}
fn fixture() -> (tempfile::TempDir, Store, Todo) {
    let root = tempfile::tempdir().expect("isolated application and repository");
    let repo = root.path().join("repo");
    fs::create_dir(&repo).expect("repo");
    for args in [
        vec!["init", "--quiet", "--initial-branch=main"],
        vec![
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
    ] {
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .status()
                .expect("Git fixture")
                .success()
        );
    }
    fs::write(repo.join("user.txt"), b"original dirty bytes").expect("dirty content");
    let mut store = Store::open(&root.path().join("db")).expect("database");
    let ResponseBody::Mutation { change, .. } = store
        .handle(&request(
            "save",
            Operation::CreateTodo {
                draft: TodoDraft {
                    repo_path: repo.to_string_lossy().into_owned(),
                    base_branch: None,
                    title: "Delete task".into(),
                    objective: "Keep source".into(),
                    acceptance: "Dirty bytes preserved".into(),
                },
            },
        ))
        .expect("save")
    else {
        panic!("saved task")
    };
    (root, store, change.todo)
}
fn prepare(store: &mut Store, task: &Todo) -> Todo {
    let repo = store.root.join("repo");
    let observed =
        crate::checkout::inspect(repo.to_str().expect("fixture path")).expect("workspace identity");
    let baseline_dir = store.root.join("legacy-baseline");
    fs::create_dir(&baseline_dir).expect("retained baseline");
    let checkout = crate::core::checkout::Checkout {
        owner: task.id.clone(),
        token: "legacy-token".into(),
        repository: observed.repository,
        workspace: observed.workspace,
        git_directory: observed.git_directory,
        original_branch: observed.branch.clone(),
        branch: observed.branch,
        starting_commit: observed.commit,
        choice: Choice::Current,
        effective: task.planned.clone().expect("legacy settings"),
        baseline: crate::core::checkout::Baseline {
            directory: baseline_dir,
            initial_changes: crate::core::checkout::InitialChanges {
                staged: false,
                unstaged: false,
                untracked: 1,
            },
            hash_algorithm: "test fixture".into(),
        },
        state: crate::core::checkout::State::Ready,
        preparation_completed_at: Some(1),
    };
    store
        .connection
        .execute(
            "UPDATE tasks SET status='blocked',checkout=?1 WHERE id=?2",
            params![
                serde_json::to_string(&checkout).expect("legacy checkout"),
                task.id
            ],
        )
        .expect("save legacy checkout");
    store.connection.execute(
        "INSERT INTO workspace_reservations(workstream_id,repository,branch,path,token) VALUES(?1,?2,?3,?4,?5)",
        params![task.id, serde_json::to_string(&checkout.repository).expect("legacy repository"), checkout.branch, checkout.workspace.path.to_str(), checkout.token],
    ).expect("legacy reservation");
    todo(&store.connection, &task.id).expect("legacy task")
}
fn delete(task: &Todo) -> Request {
    request(
        "delete",
        Operation::DeleteTodo {
            id: task.id.clone(),
            expected_revision: task.revision,
        },
    )
}
fn count(store: &Store, table: &str) -> i64 {
    store
        .connection
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .expect("count")
}
fn execution(task: &Todo, id: &str, phase: Phase, root: PathBuf) -> Execution {
    Execution {
        id: id.into(),
        workstream_id: task.id.clone(),
        launch_token: format!("token-{id}"),
        fixture: true,
        scenario: None,
        legacy_contract: None,
        lead: None,
        native_result: None,
        spec: Spec {
            executable: "/never-spawn".into(),
            arguments: vec![],
            directory: root.clone(),
            prompt: String::new(),
            timeout_seconds: 1,
            output_limit: 1024,
            artifacts: root.join("artifacts"),
            permission: "test record only".into(),
        },
        phase,
        process: None,
        cancellation_requested: false,
        intended_at: 1,
        finished_at: Some(2),
    }
}
fn insert_execution(store: &Store, execution: &Execution, active: bool) {
    store
        .connection
        .execute(
            "INSERT INTO executions(id,workstream_id,record,active) VALUES(?1,?2,?3,?4)",
            params![
                execution.id,
                execution.workstream_id,
                serde_json::to_string(execution).expect("execution"),
                active
            ],
        )
        .expect("retained execution");
}
fn finished() -> Phase {
    Phase::Finished {
        success: true,
        stopped: true,
        reason: "Confirmed stopped".into(),
        exit_code: Some(0),
    }
}

#[test]
fn prepared_blocked_deletion_is_one_action_and_keeps_dirty_files_branch_and_audit() {
    let (root, mut store, task) = fixture();
    let task = prepare(&mut store, &task);
    assert_eq!(task.status, TodoStatus::Blocked);
    let checkout = task.checkout.as_ref().expect("checkout");
    let branch = checkout.branch.clone();
    let command = delete(&task);
    let deleted = store
        .handle(&command)
        .expect("delete prepared blocked directly");
    assert!(matches!(deleted, ResponseBody::Deleted { .. }));
    assert_eq!(count(&store, "workspace_reservations"), 0);
    assert_eq!(
        fs::read(root.path().join("repo/user.txt")).expect("source retained"),
        b"original dirty bytes"
    );
    assert_eq!(
        crate::checkout::inspect(checkout.workspace.path.to_str().expect("path"))
            .expect("untouched checkout")
            .branch,
        branch
    );
    assert!(checkout.baseline.directory.exists());
    assert_eq!(count(&store, "tasks"), 1);
    assert_eq!(count(&store, "projects"), 1);
    assert_eq!(store.handle(&command).expect("dedup"), deleted);
    drop(store);
    let mut store = Store::open(&root.path().join("db")).expect("reopen");
    assert_eq!(store.handle(&command).expect("durable dedup"), deleted);
    assert!(todo(&store.connection, &task.id).is_err());
}

#[test]
fn all_execution_history_must_prove_stopped_even_when_inactive_and_latest_is_safe() {
    for phase in [
        Phase::LaunchIntended,
        Phase::Running,
        Phase::Cancelling,
        Phase::Interrupted {
            reason: "restart".into(),
            stopped: false,
        },
        Phase::Finished {
            stopped: false,
            success: false,
            reason: "uncertain descendants".into(),
            exit_code: None,
        },
    ] {
        let (root, mut store, task) = fixture();
        let task = prepare(&mut store, &task);
        insert_execution(
            &store,
            &execution(&task, "old-uncertain", phase, root.path().into()),
            false,
        );
        insert_execution(
            &store,
            &execution(&task, "latest-safe", finished(), root.path().into()),
            false,
        );
        assert!(store.handle(&delete(&task)).is_err());
        assert!(todo(&store.connection, &task.id).is_ok());
        assert_eq!(count(&store, "workspace_reservations"), 1);
    }
    let (_root, mut store, task) = fixture();
    store
        .connection
        .execute(
            "INSERT INTO executions(id,workstream_id,record,active) VALUES('malformed',?1,'{}',0)",
            [&task.id],
        )
        .expect("malformed inactive record");
    assert!(store.handle(&delete(&task)).is_err());
}

#[test]
fn stopped_terminal_tasks_keep_execution_artifacts_and_invalidate_pending_decisions() {
    for status in ["blocked", "needs_review", "completed", "cancelled"] {
        let (root, mut store, task) = fixture();
        let mut task = prepare(&mut store, &task);
        store
            .connection
            .execute(
                "UPDATE tasks SET status=?1 WHERE id=?2",
                params![status, task.id],
            )
            .expect("stopped state");
        task = todo(&store.connection, &task.id).expect("task");
        let execution = execution(&task, "stopped", finished(), root.path().into());
        fs::create_dir_all(&execution.spec.artifacts).expect("artifacts");
        fs::write(
            execution.spec.artifacts.join("stdout.log"),
            "retained output",
        )
        .expect("log");
        insert_execution(&store, &execution, false);
        store.connection.execute("INSERT INTO review_snapshots(id,workstream_id,record,state,created_at) VALUES('pending',?1,'{}','pending',1)",[&task.id]).expect("pending approval");
        store.handle(&delete(&task)).expect("stopped task deletion");
        assert_eq!(count(&store, "executions"), 1);
        assert_eq!(
            fs::read_to_string(execution.spec.artifacts.join("stdout.log")).expect("retained log"),
            "retained output"
        );
        assert_eq!(count(&store, "workspace_reservations"), 0);
        assert_eq!(count(&store, "approval_decisions"), 1);
        assert_eq!(
            store
                .connection
                .query_row("SELECT state FROM review_snapshots", [], |r| r
                    .get::<_, String>(0))
                .expect("decision"),
            "invalidated"
        );
    }
}

#[test]
fn event_and_receipt_failures_roll_back_tombstone_reservation_and_pending_decision() {
    for table in ["events", "requests"] {
        let (_root, mut store, task) = fixture();
        let task = prepare(&mut store, &task);
        store.connection.execute("INSERT INTO review_snapshots(id,workstream_id,record,state,created_at) VALUES('pending',?1,'{}','pending',1)",[&task.id]).expect("pending");
        let before = count(&store, "events");
        store.connection.execute_batch(&format!("CREATE TRIGGER fail_delete BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT,'injected deletion failure'); END;")).expect("failure");
        assert!(store.handle(&delete(&task)).is_err());
        assert!(todo(&store.connection, &task.id).is_ok());
        assert_eq!(count(&store, "workspace_reservations"), 1);
        assert_eq!(count(&store, "approval_decisions"), 0);
        assert_eq!(count(&store, "events"), before);
        assert_eq!(
            store
                .connection
                .query_row("SELECT state FROM review_snapshots", [], |r| r
                    .get::<_, String>(0))
                .expect("pending"),
            "pending"
        );
        store
            .connection
            .execute_batch("DROP TRIGGER fail_delete")
            .expect("remove fault");
        store
            .handle(&delete(&task))
            .expect("failed request did not reserve ID");
    }
}

#[test]
fn incomplete_preparation_and_mismatched_owner_are_never_released() {
    for variant in 0..4 {
        let (_root, mut store, task) = fixture();
        let mut task = prepare(&mut store, &task);
        let checkout = task.checkout.as_mut().expect("checkout");
        match variant {
            0 => checkout.preparation_completed_at = None,
            1 => checkout.owner = "another-owner".into(),
            2 => checkout.state = crate::core::checkout::State::Intent,
            _ => checkout.token = "wrong-token".into(),
        }
        store
            .connection
            .execute(
                "UPDATE tasks SET checkout=?1 WHERE id=?2",
                params![
                    serde_json::to_string(&task.checkout).expect("checkout"),
                    task.id
                ],
            )
            .expect("uncertain saved state");
        assert!(store.handle(&delete(&task)).is_err());
        assert_eq!(count(&store, "workspace_reservations"), 1);
    }
}

#[test]
fn unfinished_legacy_attempt_is_archived_and_its_history_remains_readable() {
    let (root, store, task) = fixture();
    let workflow = serde_json::json!({
        "started_at": 1,
        "identifier": "implement-review",
        "version": 1,
        "simulated": true,
        "phase": {"state":"running","step":"plan","attempt_id":"old-attempt"},
        "scenario": "happy",
        "effective": task.planned,
        "revision_round": 0,
        "process_retries_used": 0,
        "invocation_count": 1,
        "clarified": false,
        "lead_session_id": "legacy-lead",
        "implementation_session_id": "legacy-implementation",
        "feedback_history": [],
        "clarification_history": []
    });
    store
        .connection
        .execute(
            "UPDATE metadata SET value=?1 WHERE key='execution_mode'",
            [r#""simulation""#],
        )
        .expect("archived mode");
    store
        .connection
        .execute(
            "UPDATE tasks SET status='running',workflow=?1 WHERE id=?2",
            params![workflow.to_string(), task.id],
        )
        .expect("old workflow");
    store.connection.execute(
        "INSERT INTO attempts(id,workstream_id,step,pass,attempt_number,session_id,started_at,artifact_path) VALUES('old-attempt',?1,?2,1,1,'legacy-lead',1,'legacy-artifact')",
        params![task.id, r#""plan""#],
    ).expect("old attempt");
    fs::write(root.path().join("legacy-artifact"), b"old exchange").expect("old artifact");
    assert_eq!(
        store
            .connection
            .query_row("SELECT result FROM attempts", [], |r| r
                .get::<_, Option<String>>(0))
            .expect("saved attempt"),
        None
    );
    drop(store);

    let mut store = Store::open(&root.path().join("db")).expect("reopen archived mode");
    let archived = todo(&store.connection, &task.id).expect("archived task");
    assert_eq!(archived.status, TodoStatus::Blocked);
    let ResponseBody::History { attempts, .. } = store
        .handle(&request(
            "legacy-history",
            Operation::GetHistory { id: task.id },
        ))
        .expect("legacy history")
    else {
        panic!("expected legacy history")
    };
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].id, "old-attempt");
    assert!(matches!(
        attempts[0].result,
        Some(crate::core::models::AttemptResult::Interrupted)
    ));
    store
        .handle(&delete(&archived))
        .expect("archived task can be deleted");
    assert_eq!(
        fs::read(root.path().join("legacy-artifact")).expect("retained artifact"),
        b"old exchange"
    );
    assert_eq!(count(&store, "attempts"), 1);
}
