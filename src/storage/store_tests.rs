use super::*;
use crate::ipc::VERSION;

pub(super) fn draft(directory: &std::path::Path) -> TodoDraft {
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

    TodoDraft {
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
            draft: TodoDraft {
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
            "failure in {table} must roll back project, Todo, event and request"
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
    let edited = TodoDraft {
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
            draft: TodoDraft {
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
            crate::ipc::protocol::EventPayload::Todo(change) => change.todo,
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
        .execute_batch(include_str!("migrations/001_initial_schema.sql"))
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
    assert_eq!(events[0].workstream_id.as_deref(), Some(id.as_str()));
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

/// Creates `apps/web` and `apps/api` in the fixture repository and returns its path.
fn monorepo(directory: &Path) -> PathBuf {
    let repo = PathBuf::from(draft(directory).repo_path);
    for subdirectory in ["apps/web/src", "apps/api", "apps/webapp", "docs", "tools"] {
        std::fs::create_dir_all(repo.join(subdirectory)).expect("fixture subdirectory");
    }
    repo
}

fn register(
    store: &mut Store,
    path: &Path,
    name: Option<&str>,
    hex: Option<crate::core::layout::HexCell>,
) -> Result<Project, Fault> {
    let operation = Operation::RegisterProject {
        repo_path: path.to_string_lossy().into_owned(),
        name: name.map(str::to_owned),
        hex,
    };
    match store.handle(&request(&Uuid::new_v4().to_string(), operation))? {
        ResponseBody::Project { project, .. } => Ok(*project),
        other => panic!("expected a project, got {other:?}"),
    }
}

fn saved_change(store: &mut Store, operation: Operation) -> Change {
    match store
        .handle(&request(&Uuid::new_v4().to_string(), operation))
        .expect("save the task")
    {
        ResponseBody::Mutation { change, .. } => *change,
        other => panic!("expected a mutation, got {other:?}"),
    }
}

fn create_at(store: &mut Store, directory: &Path, path: &Path) -> Change {
    let mut draft = draft(directory);
    draft.repo_path = path.to_string_lossy().into_owned();
    saved_change(store, Operation::CreateTodo { draft })
}

#[test]
fn root_and_subdirectory_projects_share_one_repository() {
    let directory = tempfile::tempdir().expect("temporary data");
    let repo = monorepo(directory.path());
    let mut store = Store::open(&directory.path().join("db")).expect("open database");

    let web = register(&mut store, &repo.join("apps/web"), None, None).expect("web");
    let api = register(&mut store, &repo.join("apps/api"), None, None).expect("api");
    let whole = register(&mut store, &repo, None, None).expect("whole repository");
    let apps = register(&mut store, &repo.join("apps"), None, None).expect("parent");

    let root = repo.canonicalize().expect("canonical root");
    for (project, subdirectory, name) in [
        (&web, "apps/web", "web"),
        (&api, "apps/api", "api"),
        (&whole, "", "repo"),
        (&apps, "apps", "apps"),
    ] {
        assert_eq!(Path::new(&project.repo_path), root);
        assert_eq!(
            (project.subdirectory.as_str(), project.name.as_str()),
            (subdirectory, name)
        );
    }
    let ids: std::collections::BTreeSet<_> = projects(&store.connection)
        .expect("projects")
        .into_iter()
        .map(|project| project.id)
        .collect();
    assert_eq!(ids.len(), 4, "each subdirectory has its own project");
    assert_eq!(
        serde_json::to_value(&whole).expect("project JSON")["subdirectory"],
        serde_json::Value::Null,
        "a whole-repository project keeps its earlier JSON form"
    );
}

#[test]
fn registering_a_subdirectory_again_keeps_one_project() {
    let directory = tempfile::tempdir().expect("temporary data");
    let repo = monorepo(directory.path());
    let mut store = Store::open(&directory.path().join("db")).expect("open database");
    let web = register(&mut store, &repo.join("apps/web"), Some("Web"), None).expect("web");

    let renamed = register(&mut store, &repo.join("apps/web"), Some("Other"), None)
        .expect_err("a different name is a second project");
    assert_eq!(renamed.code, "project_exists");
    assert_eq!(renamed.message, "That repository already belongs to Web.");
    let placed = register(&mut store, &repo.join("apps/web/"), None, Some((9, 9)))
        .expect_err("a new hex is a second project");
    assert_eq!(placed.code, "project_exists");
    assert_eq!(
        register(&mut store, &repo.join("apps/web"), None, None).expect("retry"),
        web
    );
    assert_eq!(
        register(&mut store, &repo.join("apps/web"), Some("Web"), None).expect("same name"),
        web
    );
    assert_eq!(projects(&store.connection).expect("projects").len(), 1);
}

#[test]
fn task_paths_use_the_project_with_the_longest_matching_subdirectory() {
    let directory = tempfile::tempdir().expect("temporary data");
    let repo = monorepo(directory.path());
    let mut store = Store::open(&directory.path().join("db")).expect("open database");
    let web = register(&mut store, &repo.join("apps/web"), None, None).expect("web");

    let inside = create_at(&mut store, directory.path(), &repo.join("apps/web/src"));
    assert_eq!(inside.project, web);
    assert_eq!(inside.todo.project_id, web.id);

    let sibling = create_at(&mut store, directory.path(), &repo.join("apps/webapp"));
    assert_eq!(sibling.project.subdirectory, "apps/webapp");
    assert_eq!(sibling.project.name, "webapp");

    let whole = register(&mut store, &repo, None, None).expect("whole repository");
    let outside = create_at(&mut store, directory.path(), &repo.join("tools"));
    assert_eq!(outside.project, whole);

    let mut moved = draft(directory.path());
    moved.repo_path = repo.join("apps/web").to_string_lossy().into_owned();
    let updated = saved_change(
        &mut store,
        Operation::UpdateTodo {
            id: outside.todo.id.clone(),
            expected_revision: outside.todo.revision,
            draft: moved,
        },
    );
    assert_eq!(updated.todo.project_id, web.id);
    assert_eq!(projects(&store.connection).expect("projects").len(), 3);
}

#[test]
fn territory_task_in_a_subdirectory_project_stays_in_that_project() {
    let directory = tempfile::tempdir().expect("temporary data");
    let repo = monorepo(directory.path());
    let mut store = Store::open(&directory.path().join("db")).expect("open database");
    let whole = register(&mut store, &repo, None, None).expect("whole repository");
    let web = register(&mut store, &repo.join("apps/web"), None, None).expect("web");

    for project in [&web, &whole] {
        let change = saved_change(
            &mut store,
            Operation::CreateTerritoryTask {
                project_id: project.id.clone(),
                title: String::new(),
                objective: String::new(),
                hex: None,
            },
        );
        assert_eq!(&change.project, project);
        assert_eq!(change.todo.project_id, project.id);
    }
}

/// Saves project `legacy` the way older databases held it: at a raw subdirectory path,
/// with no subdirectory. Returns that raw path.
fn legacy_project(store: &mut Store, repo: &Path) -> PathBuf {
    let raw = repo.join("apps/web/../web");
    let transaction = store.connection.transaction().expect("fixture transaction");
    transaction
        .execute(
            "INSERT INTO projects(id,name,repo_path,created_at) VALUES('legacy','Web',?1,1)",
            [raw.to_string_lossy()],
        )
        .expect("legacy project");
    layout::initialize_project(&transaction, "legacy").expect("legacy position");
    hex_layout::project(&transaction, "legacy", None).expect("legacy hex");
    transaction.commit().expect("save the legacy project");
    raw
}

#[test]
fn a_legacy_project_saved_at_a_subdirectory_path_is_adopted_once() {
    let directory = tempfile::tempdir().expect("temporary data");
    let repo = monorepo(directory.path());
    let mut store = Store::open(&directory.path().join("db")).expect("open database");
    let raw = legacy_project(&mut store, &repo);

    let adopted = register(&mut store, &raw, None, None).expect("register the saved path");
    assert_eq!(adopted.id, "legacy");
    assert_eq!(adopted.subdirectory, "apps/web");
    assert_eq!(
        Path::new(&adopted.repo_path),
        repo.canonicalize().expect("canonical root")
    );
    let task = create_at(&mut store, directory.path(), &repo.join("apps/web/src"));
    assert_eq!(task.project.id, "legacy");
    assert_eq!(
        register(&mut store, &repo.join("apps/web"), Some("Web"), None).expect("same project"),
        adopted
    );
    assert_eq!(projects(&store.connection).expect("projects").len(), 1);
}

#[test]
fn a_legacy_territory_task_does_not_take_a_current_subdirectory_project() {
    let directory = tempfile::tempdir().expect("temporary data");
    let repo = monorepo(directory.path());
    let mut store = Store::open(&directory.path().join("db")).expect("open database");
    let web = register(&mut store, &repo.join("apps/web"), None, None).expect("web");
    let raw = legacy_project(&mut store, &repo);

    let fault = store
        .handle(&request(
            "legacy-task",
            Operation::CreateTerritoryTask {
                project_id: "legacy".into(),
                title: String::new(),
                objective: String::new(),
                hex: None,
            },
        ))
        .expect_err("the raw path now belongs to the current project");
    assert_eq!(fault.code, "repository");
    let legacy = project_by_id(&store.connection, "legacy").expect("legacy row");
    assert_eq!(
        (legacy.repo_path.as_str(), legacy.subdirectory.as_str()),
        (raw.to_string_lossy().as_ref(), "")
    );
    assert_eq!(
        project_by_id(&store.connection, &web.id).expect("web row"),
        web
    );
}

#[test]
fn a_deeper_project_wins_over_an_older_whole_repository_project() {
    let directory = tempfile::tempdir().expect("temporary data");
    let repo = monorepo(directory.path());
    let mut store = Store::open(&directory.path().join("db")).expect("open database");
    let whole = register(&mut store, &repo, None, None).expect("whole repository");
    let web = register(&mut store, &repo.join("apps/web"), None, None).expect("web");

    let inside = create_at(&mut store, directory.path(), &repo.join("apps/web/src"));
    assert_eq!(inside.todo.project_id, web.id);
    let outside = create_at(&mut store, directory.path(), &repo.join("apps/api"));
    assert_eq!(outside.todo.project_id, whole.id);
}
