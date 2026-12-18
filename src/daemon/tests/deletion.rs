use std::fs;

use rusqlite::params;

use super::store::{
    Store, count, counts, deletable_task, delete, draft, execution, finished, git_state,
    insert_execution, request,
};
use crate::core::exec::Phase;
use crate::core::task::{ManualStatus, TaskStatus};
use crate::db::task::todo;
use crate::ipc::{Operation, ResponseBody};

#[test]
fn blocked_deletion_keeps_dirty_files_git_state_and_audit() {
    let (root, mut store, task) = deletable_task();
    store
        .connection
        .execute("UPDATE tasks SET status='blocked' WHERE id=?1", [&task.id])
        .expect("blocked task");
    let task = todo(&store.connection, &task.id).expect("task");
    let source = root.path().join("repo");
    let git_before = git_state(&source);
    let command = delete(&task);
    let deleted = store
        .handle(&command)
        .expect("delete blocked task directly");
    assert!(matches!(deleted, ResponseBody::Deleted { .. }));
    assert_eq!(
        fs::read(root.path().join("repo/user.txt")).expect("source retained"),
        b"original dirty bytes"
    );
    assert_eq!(git_state(&source), git_before);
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
        let (root, mut store, task) = deletable_task();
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
        assert_eq!(count(&store, "executions"), 2);
    }
    let (_root, mut store, task) = deletable_task();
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
        let (root, mut store, task) = deletable_task();
        store
            .connection
            .execute(
                "UPDATE tasks SET status=?1 WHERE id=?2",
                params![status, task.id],
            )
            .expect("stopped state");
        let task = todo(&store.connection, &task.id).expect("task");
        let execution = execution(&task, "stopped", finished(), root.path().into());
        let artifacts = execution
            .spec
            .artifacts
            .as_ref()
            .expect("retired run artifacts");
        fs::create_dir_all(artifacts).expect("artifacts");
        fs::write(artifacts.join("stdout.log"), "retained output").expect("log");
        insert_execution(&store, &execution, false);
        store.connection.execute("INSERT INTO review_snapshots(id,workstream_id,record,state,created_at) VALUES('pending',?1,'{}','pending',1)",[&task.id]).expect("pending approval");
        store.handle(&delete(&task)).expect("stopped task deletion");
        assert_eq!(count(&store, "executions"), 1);
        assert_eq!(
            fs::read_to_string(artifacts.join("stdout.log")).expect("retained log"),
            "retained output"
        );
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
fn event_and_receipt_failures_roll_back_task_deletion() {
    for table in ["events", "requests"] {
        let (_root, mut store, task) = deletable_task();
        let before = count(&store, "events");
        store.connection.execute_batch(&format!("CREATE TRIGGER fail_delete BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT,'injected deletion failure'); END;")).expect("failure");
        assert!(store.handle(&delete(&task)).is_err());
        assert!(todo(&store.connection, &task.id).is_ok());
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
fn retired_workflow_data_stays_inert_and_does_not_block_a_new_session() {
    let (root, store, task) = deletable_task();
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
    assert_eq!(saved.status, TaskStatus::Running, "keep the saved status");
    assert_eq!(
        store
            .handle(&delete(&saved))
            .expect_err("unproven attempt")
            .code,
        "delete_active"
    );
    let launch = store
        .handle(&request(
            "new-session",
            Operation::StartInteractive {
                parent_execution_id: None,
                owner_pid: std::process::id(),
                id: task.id.clone(),
                provider: crate::core::agent::Provider::Codex,
            },
        ))
        .expect("a new session is independent of the retired workflow");
    assert!(matches!(launch, ResponseBody::InteractiveLaunch { .. }));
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
fn an_opaque_retired_workflow_cannot_prove_a_task_stopped() {
    for workflow in [
        r#"{"opaque":"saved workflow"}"#,
        r#"{"phase":{"state":"unknown"},"simulated":"unknown"}"#,
    ] {
        let (_root, mut store, task) = deletable_task();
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
        assert_eq!(count(&store, "events"), events);
    }
}

#[test]
fn deletion_survives_restart_and_retry_without_removing_history_or_project() {
    let directory = tempfile::tempdir().expect("fixture data");
    let path = directory.path().join("db");
    let mut store = Store::open(&path).expect("database");
    let create = request(
        "create",
        Operation::CreateTodo {
            draft: draft(directory.path()),
        },
    );
    let ResponseBody::Mutation {
        change,
        cursor: before,
    } = store.handle(&create).expect("create")
    else {
        panic!("expected mutation")
    };
    let id = change.todo.id.clone();
    let delete_request = request(
        "delete",
        Operation::DeleteTodo {
            id: id.clone(),
            expected_revision: 1,
        },
    );
    let deleted = store.handle(&delete_request).expect("delete");
    assert_eq!(
        counts(&store),
        (1, 1, 2, 2),
        "history and foreign-key row remain"
    );
    assert_eq!(
        store
            .handle(&request("get", Operation::GetTodo { id: id.clone() }))
            .expect_err("deleted task cannot be read")
            .code,
        "not_found"
    );
    let ResponseBody::Snapshot {
        projects, todos, ..
    } = store
        .handle(&request("snapshot", Operation::Snapshot))
        .expect("snapshot")
    else {
        panic!("expected snapshot")
    };
    assert!(todos.is_empty());
    assert_eq!(projects.len(), 1);
    let ResponseBody::Events { events, .. } = store
        .handle(&request(
            "replay",
            Operation::Subscribe {
                after: Some(before),
            },
        ))
        .expect("replay")
    else {
        panic!("expected events")
    };
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event_type, "WorkstreamDeleted");
    assert_eq!(events[0].task_id.as_deref(), Some(id.as_str()));
    assert!(
        matches!(&events[0].payload,crate::ipc::EventPayload::Deleted {deleted_todo_id} if deleted_todo_id==&id)
    );
    drop(store);
    let mut store = Store::open(&path).expect("reopen");
    assert_eq!(
        store.handle(&delete_request).expect("idempotent retry"),
        deleted
    );
    assert_eq!(
        store
            .handle(&request("delete-again", delete_request.operation))
            .expect_err("new delete of removed task")
            .code,
        "not_found"
    );
    assert_eq!(
        store
            .handle(&request(
                "edit",
                Operation::UpdateTodo {
                    id,
                    expected_revision: 1,
                    draft: draft(directory.path())
                }
            ))
            .expect_err("deleted task cannot be edited")
            .code,
        "not_found"
    );
    assert_eq!(counts(&store), (1, 1, 2, 2));
}

#[test]
fn stale_or_unproven_tasks_cannot_be_deleted_and_write_failure_is_atomic() {
    let directory = tempfile::tempdir().expect("fixture data");
    let mut store = Store::open(&directory.path().join("db")).expect("database");
    let ResponseBody::Mutation { change, .. } = store
        .handle(&request(
            "create",
            Operation::CreateTodo {
                draft: draft(directory.path()),
            },
        ))
        .expect("create")
    else {
        panic!("expected mutation")
    };
    let id = change.todo.id;
    let stale = request(
        "stale-delete",
        Operation::DeleteTodo {
            id: id.clone(),
            expected_revision: 0,
        },
    );
    assert_eq!(
        store.handle(&stale).expect_err("stale confirmation").code,
        "stale_revision"
    );
    let delete_request = request(
        "delete",
        Operation::DeleteTodo {
            id: id.clone(),
            expected_revision: 1,
        },
    );
    for table in ["events", "requests"] {
        store.connection.execute_batch(&format!("CREATE TRIGGER fail_delete BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT,'fixture failure'); END;")).expect("inject failure");
        assert_eq!(
            store
                .handle(&delete_request)
                .expect_err("atomic rollback")
                .code,
            "storage_error"
        );
        assert!(
            store
                .handle(&request("get", Operation::GetTodo { id: id.clone() }))
                .is_ok()
        );
        assert_eq!(counts(&store), (1, 1, 1, 1));
        store
            .connection
            .execute_batch("DROP TRIGGER fail_delete")
            .expect("remove failure");
    }
    store
        .connection
        .execute_batch("PRAGMA ignore_check_constraints=ON")
        .expect("future status fixture");
    store
        .connection
        .execute("UPDATE tasks SET status='running' WHERE id=?1", [&id])
        .expect("started fixture");
    assert_eq!(
        store
            .handle(&delete_request)
            .expect_err("started task")
            .code,
        "delete_uncertain"
    );
    store
        .connection
        .execute("UPDATE tasks SET status='todo' WHERE id=?1", [&id])
        .expect("historical fixture");
    store.connection.execute("INSERT INTO events(id,workstream_id,event_type,timestamp,payload) VALUES('started',?1,'StepStarted',1,'{}')",[&id]).expect("execution history fixture");
    assert_eq!(
        store
            .handle(&delete_request)
            .expect_err("historically started Todo")
            .code,
        "delete_uncertain"
    );
    assert_eq!(
        store
            .connection
            .query_row("SELECT deleted_at FROM tasks WHERE id=?1", [&id], |row| row
                .get::<_, Option<i64>>(0))
            .expect("retained task"),
        None
    );
}

#[test]
fn a_manual_status_does_not_change_which_tasks_can_be_deleted() {
    let (_root, mut store, task) = deletable_task();
    let set_status = |store: &mut Store, request_id: &str, status| {
        let task = todo(&store.connection, &task.id).expect("task");
        store
            .handle(&request(
                request_id,
                Operation::SetTaskStatus {
                    id: task.id,
                    expected_revision: task.revision,
                    status: Some(status),
                },
            ))
            .expect(request_id);
    };
    let ResponseBody::InteractiveLaunch { execution_id, .. } = store
        .handle(&request(
            "open",
            Operation::StartInteractive {
                parent_execution_id: None,
                owner_pid: std::process::id(),
                id: task.id.clone(),
                provider: crate::core::agent::Provider::Claude,
            },
        ))
        .expect("open a session")
    else {
        panic!("expected an interactive launch");
    };
    set_status(&mut store, "completed", ManualStatus::Completed);
    let active = todo(&store.connection, &task.id).expect("task with a session");
    assert_eq!(
        store
            .handle(&delete(&active))
            .expect_err("an open session")
            .code,
        "delete_active"
    );

    for (request_id, operation) in [
        (
            "started",
            Operation::InteractiveStarted {
                execution_id: execution_id.clone(),
                pid: std::process::id(),
            },
        ),
        (
            "exited",
            Operation::InteractiveExited {
                execution_id,
                exit_code: Some(0),
            },
        ),
    ] {
        store
            .handle(&request(request_id, operation))
            .expect(request_id);
    }
    set_status(&mut store, "running", ManualStatus::Running);
    let stopped = todo(&store.connection, &task.id).expect("stopped task");
    assert!(matches!(
        store.handle(&delete(&stopped)),
        Ok(ResponseBody::Deleted { .. })
    ));
}
