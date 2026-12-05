use super::*;
use crate::ipc::Cursor;
use crate::ipc::VERSION;
use crate::ipc::protocol::EVENT_BATCH;

pub(super) fn draft(directory: &std::path::Path) -> TaskDraft {
    let repo = directory.join("repo");
    if !repo.exists() {
        std::fs::create_dir_all(&repo).expect("fixture repo");
        for args in [
            vec!["init", "--quiet", "--initial-branch=main"],
            vec![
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
            ],
        ] {
            assert!(
                std::process::Command::new("git")
                    .arg("-C")
                    .arg(&repo)
                    .args(args)
                    .status()
                    .expect("fixture Git")
                    .success()
            );
        }
    }

    TaskDraft {
        repo_path: repo.to_string_lossy().into_owned(),
        base_branch: None,
        title: "Greeting".into(),
        objective: "Add a greeting".into(),
        acceptance: "Test passes".into(),
    }
}

pub(super) fn request(id: &str, operation: Operation) -> Request {
    Request {
        version: VERSION,
        request_id: id.into(),
        operation,
    }
}

fn counts(store: &Store) -> (i64, i64, i64, i64) {
    store.connection.query_row("SELECT (SELECT count(*) FROM projects), (SELECT count(*) FROM tasks), (SELECT count(*) FROM events), (SELECT count(*) FROM requests)", [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).expect("count fixture rows")
}

#[test]
fn archived_ownership_is_opaque_in_snapshots_reads_replays_and_receipts() {
    use crate::ipc::protocol::EventPayload;

    let directory = tempfile::tempdir().expect("isolated database");
    let path = directory.path().join("db");
    let mut store = Store::open(&path).expect("store");
    let create = request(
        "save",
        Operation::CreateTodo {
            draft: draft(directory.path()),
        },
    );
    let ResponseBody::Mutation { change, cursor } = store.handle(&create).expect("new task") else {
        panic!("expected save receipt");
    };
    let id = &change.todo.id;
    assert_eq!(
        store
            .connection
            .query_row(
                "SELECT managed,checkout FROM tasks WHERE id=?1",
                [id],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                }
            )
            .expect("inspect new task"),
        (None, None)
    );
    let managed = serde_json::json!({"archive": [1, "old"]});
    let checkout = serde_json::json!({"unknown checkout kind": {"path": "/old/path"}});
    store
        .connection
        .execute(
            "UPDATE tasks SET managed=?1,checkout=?2 WHERE id=?3",
            params![managed.to_string(), checkout.to_string(), id],
        )
        .expect("archived database fields");
    store.connection.execute(
        "UPDATE events SET payload=json_set(payload,'$.todo.managed',json(?1),'$.todo.checkout',json(?2)) WHERE workstream_id=?3",
        params![managed.to_string(), checkout.to_string(), id],
    ).expect("historical event");
    store.connection.execute(
        "UPDATE requests SET response=json_set(response,'$.change.todo.managed',json(?1),'$.change.todo.checkout',json(?2)) WHERE request_id='save'",
        params![managed.to_string(), checkout.to_string()],
    ).expect("historical receipt");

    drop(store);
    let mut store = Store::open(&path).expect("reopen old task");
    let ResponseBody::Snapshot { todos, .. } = store
        .handle(&request("map", Operation::Snapshot))
        .expect("snapshot")
    else {
        panic!("expected snapshot");
    };
    let ResponseBody::Task { todo } = store
        .handle(&request("task", Operation::GetTodo { id: id.clone() }))
        .expect("task")
    else {
        panic!("expected task");
    };
    let ResponseBody::Mutation { change, .. } = store.handle(&create).expect("retry save") else {
        panic!("expected mutation");
    };
    let ResponseBody::Events { events, .. } = store
        .handle(&request(
            "watch",
            Operation::Subscribe {
                after: Some(Cursor {
                    sequence: 0,
                    ..cursor
                }),
            },
        ))
        .expect("replay events")
    else {
        panic!("expected events");
    };
    let EventPayload::Task(event) = &events[0].payload else {
        panic!("expected task event");
    };
    for record in [&todos[0], &todo, &change.todo, &event.todo] {
        let value = serde_json::to_value(record).expect("reply");
        assert_eq!(value["managed"], managed);
        assert_eq!(value["checkout"], checkout);
    }
}

#[test]
fn fresh_sessions_ignore_retired_ownership_and_use_the_registered_worktree() {
    use crate::core::{settings::Provider, task_output::FileOutput};

    let directory = tempfile::tempdir().expect("temporary data");
    let mut task_draft = draft(directory.path());
    let repository = PathBuf::from(&task_draft.repo_path);
    let linked = directory.path().join("linked");
    let git = |args: &[&str]| {
        let result = std::process::Command::new("git")
            .arg("-C")
            .arg(&repository)
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(args)
            .output()
            .expect("fixture Git operation");
        assert!(result.status.success(), "{args:?}: {:?}", result.stderr);
        result.stdout
    };
    git(&[
        "worktree",
        "add",
        "--quiet",
        "--detach",
        linked.to_str().expect("path"),
    ]);
    let original = linked.join("reported.txt");
    std::fs::write(&original, "local changes").expect("fixture file");
    let refs = git(&["show-ref"]);
    let worktrees = git(&["worktree", "list", "--porcelain"]);
    task_draft.repo_path = linked.to_string_lossy().into_owned();
    let path = directory.path().join("db");

    let mut store = Store::open(&path).expect("open database");
    let create = request("save", Operation::CreateTodo { draft: task_draft });
    let created = store
        .handle(&create)
        .expect("register linked worktree and save task");
    let ResponseBody::Mutation { change, .. } = &created else {
        panic!("expected saved task");
    };
    let id = &change.todo.id;
    let archived = serde_json::json!({"owner": "retired", "path": repository}).to_string();
    store
        .connection
        .execute(
            "UPDATE tasks SET managed=?1,checkout=?1 WHERE id=?2",
            params![archived, id],
        )
        .expect("record retired workspace metadata");
    store.connection.execute(
        "INSERT INTO provisioning_requests(request_id,operation,workstream_id) VALUES('start','{}',?1)",
        [id],
    ).expect("record retired request ID");
    drop(store);

    let mut store =
        Store::open(&path).expect("open database without reconciling retired workspace");
    assert_eq!(
        store.handle(&create).expect("replay the task save"),
        created
    );
    let ResponseBody::InteractiveLaunch {
        directory: workspace,
        ..
    } = store
        .handle(&request(
            "start",
            Operation::StartInteractive {
                parent_execution_id: None,
                owner_pid: std::process::id(),
                id: id.clone(),
                provider: Provider::Codex,
            },
        ))
        .expect("start in registered workspace")
    else {
        panic!("expected interactive launch");
    };
    assert_eq!(
        workspace,
        linked.canonicalize().expect("canonical worktree")
    );
    assert_eq!(
        store
            .connection
            .query_row("SELECT checkout FROM tasks WHERE id=?1", [id], |row| row
                .get::<_, String>(
                0
            ),)
            .expect("retained ownership metadata"),
        archived
    );
    let output = FileOutput::discover(&original, None).expect("file output in a linked worktree");
    output.verify().expect("resolve the recorded file output");
    assert_eq!(output.worktree.path, workspace);
    assert_eq!(output.path, Path::new("reported.txt"));
    assert_eq!(
        std::fs::read_to_string(original).expect("retained source"),
        "local changes"
    );
    assert_eq!(git(&["show-ref"]), refs);
    assert_eq!(git(&["worktree", "list", "--porcelain"]), worktrees);
}

#[test]
fn reopen_replays_original_mutation_without_duplicate_events() {
    let directory = tempfile::tempdir().expect("temporary data");
    let path = directory.path().join("db");
    let create = request(
        "create-1",
        Operation::CreateTodo {
            draft: draft(directory.path()),
        },
    );
    let mut store = Store::open(&path).expect("open database");
    let first = store.handle(&create).expect("create Todo");
    assert_eq!(counts(&store), (1, 1, 1, 1));
    drop(store);
    let mut store = Store::open(&path).expect("reopen database");
    assert_eq!(store.handle(&create).expect("replay create"), first);
    assert_eq!(counts(&store), (1, 1, 1, 1));
    let conflict = request(
        "create-1",
        Operation::CreateTodo {
            draft: TaskDraft {
                title: "Changed".into(),
                ..draft(directory.path())
            },
        },
    );
    assert_eq!(
        store.handle(&conflict).expect_err("ID reused").code,
        "request_id_conflict"
    );
    assert_eq!(counts(&store), (1, 1, 1, 1));
    let wal: String = store
        .connection
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .expect("journal mode");
    assert_eq!(wal, "wal");
    assert_eq!(
        store
            .connection
            .pragma_query_value(None, "foreign_keys", |row| row.get::<_, u32>(0))
            .expect("foreign keys"),
        1
    );
}

#[test]
fn event_or_request_failure_rolls_back_all_state() {
    let directory = tempfile::tempdir().expect("temporary data");
    let mut store = Store::open(&directory.path().join("db")).expect("open database");
    for table in ["events", "requests"] {
        store.connection.execute_batch(&format!("CREATE TRIGGER fail_write BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;")).expect("inject write failure");
        let error = store
            .handle(&request(
                "create",
                Operation::CreateTodo {
                    draft: draft(directory.path()),
                },
            ))
            .expect_err("transaction fails");
        assert_eq!(error.code, "storage_error");
        assert_eq!(
            counts(&store),
            (0, 0, 0, 0),
            "failure in {table} must roll back project, Task, event and request"
        );
        store
            .connection
            .execute_batch("DROP TRIGGER fail_write")
            .expect("remove failure");
    }
    store
        .handle(&request(
            "create",
            Operation::CreateTodo {
                draft: draft(directory.path()),
            },
        ))
        .expect("same ID can be retried after rollback");
    assert_eq!(counts(&store), (1, 1, 1, 1));
}

#[test]
fn stale_update_changes_neither_todo_nor_project_and_success_can_be_retried() {
    let directory = tempfile::tempdir().expect("temporary data");
    let mut store = Store::open(&directory.path().join("db")).expect("open database");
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
    let edited = TaskDraft {
        repo_path: draft(&directory.path().join("other")).repo_path,
        title: "Edited".into(),
        ..draft(directory.path())
    };
    let update = request(
        "edit",
        Operation::UpdateTodo {
            id: change.todo.id.clone(),
            expected_revision: 1,
            draft: edited.clone(),
        },
    );
    let updated = store.handle(&update).expect("update");
    assert_eq!(store.handle(&update).expect("retry"), updated);
    let stale = request(
        "stale",
        Operation::UpdateTodo {
            id: change.todo.id,
            expected_revision: 1,
            draft: TaskDraft {
                repo_path: "/must/not/be/created".into(),
                ..edited
            },
        },
    );
    assert_eq!(
        store.handle(&stale).expect_err("stale update").code,
        "stale_revision"
    );
    assert_eq!(counts(&store), (2, 1, 3, 2));
    let ResponseBody::Snapshot {
        todos,
        cursor,
        placements,
        ..
    } = store
        .handle(&request("snapshot", Operation::Snapshot))
        .expect("snapshot")
    else {
        panic!("expected snapshot")
    };
    assert_eq!(cursor.sequence, 3);
    let position = |target: crate::core::layout::Target| {
        placements
            .iter()
            .find(|p| p.target == target)
            .expect("saved position")
            .hex
    };
    assert_eq!(
        position(crate::core::layout::Target::Task {
            id: todos[0].id.clone()
        }),
        position(crate::core::layout::Target::Project {
            id: todos[0].project_id.clone()
        })
    );
    assert_eq!(todos[0].title, "Edited");
    assert_eq!(todos[0].revision, 2);
}

#[test]
fn snapshot_and_cursor_replay_produce_the_same_state_and_reset_unknown_cursors() {
    let directory = tempfile::tempdir().expect("temporary data");
    let mut store = Store::open(&directory.path().join("db")).expect("open database");
    let ResponseBody::Snapshot {
        cursor: initial, ..
    } = store
        .handle(&request("snapshot", Operation::Snapshot))
        .expect("snapshot")
    else {
        panic!("expected snapshot")
    };
    for i in 0..70 {
        store
            .handle(&request(
                &format!("create-{i}"),
                Operation::CreateTodo {
                    draft: draft(directory.path()),
                },
            ))
            .expect("create");
    }
    let ResponseBody::Events {
        events,
        cursor,
        more,
    } = store
        .handle(&request(
            "subscribe",
            Operation::Subscribe {
                after: Some(initial),
            },
        ))
        .expect("replay")
    else {
        panic!("expected events")
    };
    assert!(more);
    assert_eq!(events.len(), EVENT_BATCH);
    assert_eq!(cursor.sequence, EVENT_BATCH as i64);
    let ResponseBody::Events {
        events: tail,
        cursor,
        more,
    } = store
        .handle(&request(
            "subscribe",
            Operation::Subscribe {
                after: Some(cursor),
            },
        ))
        .expect("next page")
    else {
        panic!("expected events")
    };
    assert!(!more);
    assert_eq!(cursor.sequence, 70);
    let ResponseBody::Snapshot {
        todos,
        cursor: high,
        ..
    } = store
        .handle(&request("snapshot", Operation::Snapshot))
        .expect("snapshot")
    else {
        panic!("expected snapshot")
    };
    let replayed: Vec<_> = events
        .into_iter()
        .chain(tail)
        .map(|event| match event.payload {
            crate::ipc::protocol::EventPayload::Task(change) => change.todo,
            _ => panic!("expected Todo event"),
        })
        .collect();
    assert_eq!(replayed, todos);
    assert_eq!(cursor, high);
    for after in [
        Cursor {
            database_id: "foreign".into(),
            sequence: 0,
        },
        Cursor {
            sequence: 71,
            ..high
        },
    ] {
        assert!(matches!(
            store.handle(&request(
                "reset",
                Operation::Subscribe { after: Some(after) }
            )),
            Ok(ResponseBody::Snapshot { .. })
        ));
    }
}

#[test]
fn future_schema_is_rejected_without_migration() {
    let directory = tempfile::tempdir().expect("temporary data");
    let path = directory.path().join("db");
    let store = Store::open(&path).expect("database");
    store
        .connection
        .pragma_update(None, "user_version", 1000)
        .expect("future schema");
    drop(store);
    assert!(
        Store::open(&path)
            .err()
            .expect("must reject future schema")
            .to_string()
            .contains("unsupported database schema")
    );
    let connection = Connection::open(path).expect("inspect schema");
    assert_eq!(
        connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .expect("schema version"),
        1000
    );
}

#[test]
fn schema_one_upgrade_preserves_records_events_and_deduplication() {
    let directory = tempfile::tempdir().expect("fixture data");
    let path = directory.path().join("db");
    drop(crate::paths::private_file(&path).expect("private fixture database"));
    let connection = Connection::open(&path).expect("schema one fixture");
    connection
        .execute_batch(include_str!("../migrations/001_initial_schema.sql"))
        .expect("old schema");
    connection
        .execute(
            "INSERT INTO metadata VALUES('database_id','original-database')",
            [],
        )
        .expect("identity");
    let draft = draft(directory.path());
    let operation = Operation::CreateTodo {
        draft: draft.clone(),
    };
    let change = serde_json::json!({"project":{"id":"project","name":"repo","repo_path":draft.repo_path,"created_at":1},"todo":{"id":"todo","project_id":"project","title":draft.title,"objective":draft.objective,"acceptance":draft.acceptance,"status":"todo","revision":1,"created_at":1,"updated_at":1}});
    let original = serde_json::json!({"kind":"mutation","change":change,"cursor":{"database_id":"original-database","sequence":7}});
    connection
        .execute(
            "INSERT INTO projects VALUES('project','repo',?1,1)",
            [&draft.repo_path],
        )
        .expect("legacy project");
    connection
        .execute(
            "INSERT INTO todos VALUES('todo','project',?1,?2,?3,'todo',1,1,1)",
            params![draft.title, draft.objective, draft.acceptance],
        )
        .expect("legacy Todo");
    connection
        .execute(
            "INSERT INTO events VALUES(7,'event','todo','WorkstreamCreated',1,?1)",
            [change.to_string()],
        )
        .expect("legacy event");
    connection
        .execute(
            "INSERT INTO requests VALUES('legacy-create',?1,?2)",
            params![
                serde_json::to_string(&operation).expect("operation"),
                original.to_string()
            ],
        )
        .expect("legacy request");
    drop(connection);
    let mut store = Store::open(&path).expect("upgrade");
    let replay = store
        .handle(&request("legacy-create", operation))
        .expect("replay legacy request");
    assert_eq!(serde_json::to_value(replay).expect("legacy JSON"), original);
    let ResponseBody::Snapshot { todos, cursor, .. } = store
        .handle(&request("snapshot", Operation::Snapshot))
        .expect("snapshot")
    else {
        panic!("expected snapshot")
    };
    assert_eq!(cursor.sequence, 7);
    assert_eq!(todos[0].id, "todo");
    assert!(todos[0].planned.is_none());
    let ResponseBody::Mutation { cursor, .. } = store
        .handle(&request("new-create", Operation::CreateTodo { draft }))
        .expect("post-migration save")
    else {
        panic!("expected mutation")
    };
    assert_eq!(
        cursor.sequence, 8,
        "event sequence must continue across migration"
    );
    assert_eq!(counts(&store), (1, 2, 2, 2));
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
        matches!(&events[0].payload,crate::ipc::protocol::EventPayload::Deleted {deleted_todo_id} if deleted_todo_id==&id)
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
