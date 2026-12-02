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
fn create_request(repo: &std::path::Path) -> Request {
    request(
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
    )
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
    let ResponseBody::Mutation { change, .. } = store.handle(&create_request(&repo)).expect("save")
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
        lead: None,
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
fn stopped_tasks_keep_execution_artifacts_and_leave_retired_review_rows_intact() {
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
        assert_eq!(count(&store, "approval_decisions"), 0);
        assert_eq!(
            store
                .connection
                .query_row("SELECT state FROM review_snapshots", [], |r| r
                    .get::<_, String>(0))
                .expect("decision"),
            "pending"
        );
    }
}

#[test]
fn event_and_receipt_failures_roll_back_tombstone_and_reservation() {
    for table in ["events", "requests"] {
        let (_root, mut store, task) = fixture();
        let task = prepare(&mut store, &task);
        let before = count(&store, "events");
        store.connection.execute_batch(&format!("CREATE TRIGGER fail_delete BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT,'injected deletion failure'); END;")).expect("failure");
        assert!(store.handle(&delete(&task)).is_err());
        assert!(todo(&store.connection, &task.id).is_ok());
        assert_eq!(count(&store, "workspace_reservations"), 1);
        assert_eq!(count(&store, "events"), before);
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
fn retired_workflow_data_stays_inert_and_does_not_block_a_new_run() {
    let (root, store, task) = fixture();
    let workflow = r#"{"phase":{"state":"running"},"retired":"opaque metadata"}"#;
    store
        .connection
        .execute(
            "UPDATE tasks SET status='running',workflow=?1,production=?2 WHERE id=?3",
            params![workflow, r#"{"retired":"opaque role data"}"#, task.id],
        )
        .expect("old workflow");
    store.connection.execute(
        "INSERT INTO attempts(id,workstream_id,step,pass,attempt_number,session_id,started_at,artifact_path) VALUES('old-attempt',?1,?2,1,1,'legacy-lead',1,'legacy-artifact')",
        params![task.id, r#""plan""#],
    ).expect("old attempt");
    let artifact = root.path().join("legacy-artifact");
    fs::write(&artifact, b"old exchange").expect("old artifact");
    let before = count(&store, "events");
    drop(store);

    let mut store = Store::open(&root.path().join("db")).expect("reopen with retired data");
    assert_eq!(
        count(&store, "events"),
        before,
        "startup must not archive the workflow"
    );
    let saved = todo(&store.connection, &task.id).expect("task remains readable");
    assert_eq!(saved.status, TodoStatus::Running, "keep the saved status");
    assert_eq!(
        store
            .handle(&delete(&saved))
            .expect_err("unproven attempt")
            .code,
        "delete_active"
    );
    store.config.codex.command = "/bin/sh".into();
    store
        .handle(&request(
            "new-run",
            Operation::Run {
                id: task.id.clone(),
                expected_revision: saved.revision,
                prompt: "A new run is independent of the retired workflow".into(),
            },
        ))
        .expect("accept a new intent");
    let actual: (String, String) = store
        .connection
        .query_row(
            "SELECT workflow,production FROM tasks WHERE id=?1",
            [&task.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("retained task record");
    assert_eq!(actual.0, workflow);
    assert_eq!(actual.1, r#"{"retired":"opaque role data"}"#);
    let attempt: (Option<i64>, Option<String>) = store
        .connection
        .query_row(
            "SELECT finished_at,result FROM attempts WHERE id='old-attempt'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("saved attempt");
    assert_eq!(attempt, (None, None));
    assert_eq!(
        fs::read(&artifact).expect("retained artifact"),
        b"old exchange"
    );
}

#[test]
fn an_opaque_retired_workflow_cannot_release_a_task_or_checkout_reservation() {
    for (checkout, workflow) in [
        (false, r#"{"opaque":"saved workflow"}"#),
        (
            true,
            r#"{"phase":{"state":"unknown"},"simulated":"unknown"}"#,
        ),
    ] {
        let (_root, mut store, task) = fixture();
        let task = if checkout {
            prepare(&mut store, &task)
        } else {
            task
        };
        store
            .connection
            .execute(
                "UPDATE tasks SET workflow=?1 WHERE id=?2",
                params![workflow, task.id],
            )
            .expect("save an opaque retired workflow");
        assert_eq!(count(&store, "attempts"), 0);
        let events = count(&store, "events");
        assert_eq!(
            store
                .handle(&delete(&task))
                .expect_err("unproven stop")
                .code,
            "delete_uncertain",
        );
        let retained: (String, Option<i64>) = store
            .connection
            .query_row(
                "SELECT workflow,deleted_at FROM tasks WHERE id=?1",
                [&task.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("retained task row");
        assert_eq!(retained, (workflow.to_owned(), None));
        assert_eq!(count(&store, "workspace_reservations"), i64::from(checkout));
        assert_eq!(count(&store, "events"), events);
    }
}

fn purge(task: &Todo) -> Request {
    request(
        "purge",
        Operation::PurgeTodo {
            id: task.id.clone(),
            expected_revision: task.revision,
        },
    )
}

fn artifacts(root: &std::path::Path, id: &str) -> PathBuf {
    let files = root.join("artifacts");
    if !files.exists() {
        std::os::unix::fs::DirBuilderExt::mode(&mut fs::DirBuilder::new(), 0o700)
            .create(&files)
            .expect("private artifacts");
    }
    let path = files.join(id);
    fs::create_dir_all(&path).expect("task artifact directory");
    fs::write(path.join("stdout.log"), "task log").expect("task artifact");
    path
}

#[test]
fn hide_sets_is_deleted_and_keeps_history_and_artifacts_after_reopen() {
    let (root, mut store, task) = fixture();
    let path = artifacts(root.path(), &task.id);
    let history = count(&store, "events");

    store.handle(&delete(&task)).expect("hide task");
    drop(store);

    let mut store = Store::open(&root.path().join("db")).expect("reopen");
    let is_deleted: bool = store
        .connection
        .query_row(
            "SELECT is_deleted FROM tasks WHERE id=?1",
            [&task.id],
            |r| r.get(0),
        )
        .expect("hidden task record");
    assert!(is_deleted);
    assert_eq!(count(&store, "events"), history + 1);
    assert!(path.join("stdout.log").is_file());
    let ResponseBody::Snapshot {
        todos, placements, ..
    } = store
        .handle(&request("snapshot", Operation::Snapshot))
        .expect("visible map")
    else {
        panic!("map snapshot");
    };
    assert!(todos.is_empty());
    assert!(placements.iter().all(|item| item.target.id() != task.id));
}

#[test]
fn purge_removes_task_data_and_preserves_other_tasks_and_subscriptions() {
    let (root, mut store, task) = fixture();
    let task = prepare(&mut store, &task);
    let path = artifacts(root.path(), &task.id);
    let unrelated = artifacts(root.path(), "other");
    let run = execution(&task, "finished-run", finished(), root.path().into());
    insert_execution(&store, &run, false);
    for sql in [
        "INSERT INTO attempts VALUES('attempt',?1,'step',0,1,'session',1,2,'done',NULL)",
        "INSERT INTO provisioning_requests VALUES('provision','{}',?1)",
        "INSERT INTO review_snapshots VALUES('snapshot',?1,'{}','approved',1)",
        "INSERT INTO approval_decisions VALUES('approval',?1,'snapshot','approved',1)",
        "INSERT INTO main_sessions VALUES(?1,'manual-session','workspace')",
        "INSERT INTO task_outputs VALUES(1,?1,'finished-run',1,'{}')",
        "INSERT INTO task_workflows VALUES(1,?1,'finished-run',1,'{}')",
    ] {
        store.connection.execute(sql, [&task.id]).expect(sql);
    }
    let move_request = request(
        "move",
        Operation::MoveLayout {
            target: crate::core::layout::Target::Task {
                id: task.id.clone(),
            },
            expected_revision: 1,
            x: 40,
            y: 30,
        },
    );
    assert!(matches!(
        store.handle(&move_request).expect("move task"),
        ResponseBody::Layout { .. }
    ));
    let ResponseBody::Mutation {
        change,
        cursor: before,
    } = store
        .handle(&request(
            "save-other",
            Operation::CreateTodo {
                draft: TodoDraft {
                    repo_path: root.path().join("repo").to_string_lossy().into(),
                    base_branch: None,
                    title: "Other task".into(),
                    // An exact UUID in free text must not identify the task.
                    objective: task.id.clone(),
                    acceptance: String::new(),
                },
            },
        ))
        .expect("save another task")
    else {
        panic!("another task");
    };
    let another = change.todo.id;

    let command = purge(&task);
    let response = store.handle(&command).expect("purge");
    drop(store);

    let mut store = Store::open(&root.path().join("db")).expect("reopen");
    for table in [
        "attempts",
        "executions",
        "provisioning_requests",
        "review_snapshots",
        "approval_decisions",
        "main_sessions",
        "task_outputs",
        "task_workflows",
        "workspace_reservations",
    ] {
        assert_eq!(count(&store, table), 0, "{table}");
    }
    assert_eq!(count(&store, "tasks"), 1);
    assert_eq!(
        count(&store, "requests"),
        2,
        "only unrelated request and deletion receipt"
    );
    for old_request in [create_request(&root.path().join("repo")), move_request] {
        assert_eq!(
            store
                .handle(&old_request)
                .expect_err("retired request")
                .code,
            "request_retired"
        );
    }
    assert_eq!(
        store
            .start_managed(&request(
                "provision",
                Operation::PrepareLegacyFixture {
                    id: task.id.clone(),
                    expected_revision: task.revision,
                },
            ))
            .expect_err("retired provisioning request")
            .code,
        "request_retired"
    );
    assert_eq!(
        count(&store, "tasks"),
        1,
        "old create retry never restores the task"
    );
    assert!(todo(&store.connection, &another).is_ok());
    assert!(todo(&store.connection, &task.id).is_err());
    let residue: bool = store
        .connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM map_positions WHERE kind='task' AND entity_id=?1)
             OR EXISTS(SELECT 1 FROM events WHERE workstream_id=?1
                 OR json_extract(payload,'$.placement.target.id')=?1)",
            [&task.id],
            |r| r.get(0),
        )
        .expect("no relational history");
    assert!(!residue);
    assert!(!path.exists());
    assert!(unrelated.exists());
    assert_eq!(
        fs::read(root.path().join("repo/user.txt")).expect("source"),
        b"original dirty bytes"
    );
    assert_eq!(store.handle(&command).expect("purge receipt"), response);
    let ResponseBody::Events {
        events,
        cursor: after,
        more,
    } = store
        .handle(&request(
            "subscribe",
            Operation::Subscribe {
                after: Some(before.clone()),
            },
        ))
        .expect("event replay")
    else {
        panic!("events after purge");
    };
    assert!(after.sequence > before.sequence);
    assert!(!more);
    assert_eq!(events.len(), 1);
    assert!(
        matches!(&events[0].payload, crate::ipc::protocol::EventPayload::Deleted { deleted_todo_id } if deleted_todo_id == &task.id)
    );
}

#[test]
fn purge_with_stale_revision_keeps_data() {
    let (root, mut store, task) = fixture();
    let path = artifacts(root.path(), &task.id);
    let mut stale = task.clone();
    stale.revision -= 1;
    assert_eq!(
        store.handle(&purge(&stale)).expect_err("stale purge").code,
        "stale_revision"
    );
    assert!(todo(&store.connection, &task.id).is_ok());
    assert!(path.exists());
}

#[test]
fn failed_artifact_cleanup_keeps_a_committed_removal_and_retries() {
    for restart in [false, true] {
        let (root, mut store, task) = fixture();
        let path = artifacts(root.path(), &task.id);
        let artifacts = path.parent().expect("artifact root");
        let staged = root.path().join("staged-artifacts");
        fs::rename(artifacts, &staged).expect("stage real artifacts");
        std::os::unix::fs::symlink(&staged, artifacts).expect("obstruct artifact cleanup");

        let command = purge(&task);
        let error = store.handle(&command).expect_err("cleanup is blocked");
        assert_eq!(error.code, "delete_artifacts_pending");
        assert!(error.message.contains("The task was deleted"));
        assert!(todo(&store.connection, &task.id).is_err());
        assert_eq!(count(&store, "pending_task_artifact_removals"), 1);
        assert!(path.join("stdout.log").exists());

        fs::remove_file(artifacts).expect("remove obstruction");
        fs::rename(&staged, artifacts).expect("restore private artifact directory");
        if restart {
            drop(store);
            store = Store::open(&root.path().join("db")).expect("resume cleanup on startup");
            assert_eq!(count(&store, "pending_task_artifact_removals"), 0);
        }
        assert!(matches!(
            store.handle(&command).expect("replay purge"),
            ResponseBody::Deleted { .. }
        ));
        assert_eq!(count(&store, "pending_task_artifact_removals"), 0);
        assert!(!path.exists());
    }
}

#[test]
fn legacy_hidden_tasks_keep_their_deletion_state_after_migration() {
    let (root, mut store, task) = fixture();
    store.handle(&delete(&task)).expect("legacy hide");
    store
        .connection
        .execute_batch(
            "ALTER TABLE tasks DROP COLUMN is_deleted;
         DROP TABLE retired_requests;
         DROP TABLE pending_task_artifact_removals;
         PRAGMA user_version=17;",
        )
        .expect("restore version 17 schema");
    drop(store);

    let store = Store::open(&root.path().join("db")).expect("upgrade legacy schema");
    assert!(
        store
            .connection
            .query_row(
                "SELECT is_deleted FROM tasks WHERE id=?1",
                [&task.id],
                |row| row.get::<_, bool>(0),
            )
            .expect("retained legacy task")
    );
    assert!(todo(&store.connection, &task.id).is_err());
}

#[test]
fn failed_purge_transaction_leaves_files_and_request_replay_intact() {
    let (root, mut store, task) = fixture();
    let path = artifacts(root.path(), &task.id);
    store
        .connection
        .execute_batch(
            "CREATE TRIGGER fail_purge_receipt BEFORE INSERT ON requests
         WHEN new.request_id='purge'
         BEGIN SELECT raise(ABORT, 'test receipt failure'); END;",
        )
        .expect("force the purge transaction to fail");

    assert_eq!(
        store
            .handle(&purge(&task))
            .expect_err("purge must fail")
            .code,
        "storage_error"
    );
    assert!(path.join("stdout.log").exists());
    assert!(todo(&store.connection, &task.id).is_ok());
    assert_eq!(count(&store, "pending_task_artifact_removals"), 0);
    assert!(matches!(
        store.handle(&create_request(&root.path().join("repo"))).expect("replay original create"),
        ResponseBody::Mutation { change, .. } if change.todo.id == task.id
    ));
}
