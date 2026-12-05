use std::path::PathBuf;

use rusqlite::params;

use super::support::{counts, draft, request};
use crate::db::store::Store;
use crate::ipc::protocol::EVENT_BATCH;
use crate::ipc::{Cursor, Operation, ResponseBody, TaskDraft};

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
    assert_eq!(output.path(), workspace.join("reported.txt"));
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
