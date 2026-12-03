use super::tests::{draft, request};
use super::*;
use crate::core::{
    execution::{Execution, Phase, Spec},
    layout::{Placement, Target},
    workspace::Identity,
};

#[test]
fn placements_persist_without_mutating_tasks_and_reject_stale_deleted_or_invalid_targets() {
    let directory = tempfile::tempdir().expect("private app");
    let path = directory.path().join("db");
    let mut store = Store::open(&path).expect("store");
    let ResponseBody::Mutation { change, .. } = store
        .handle(&request(
            "create",
            Operation::CreateTodo {
                draft: draft(directory.path()),
            },
        ))
        .expect("create")
    else {
        panic!("task mutation");
    };
    let original = change.todo;
    let target = Target::Task {
        id: original.id.clone(),
    };
    let move_request = request(
        "move",
        Operation::MoveLayout {
            target: target.clone(),
            expected_revision: 1,
            x: 120,
            y: -50,
        },
    );
    let moved = store.handle(&move_request).expect("move");
    assert_eq!(store.handle(&move_request).expect("retry"), moved);
    assert_eq!(
        todo(&store.connection, &original.id).expect("task"),
        original,
        "moving a tile must not alter execution, source requirements, or approval revisions"
    );
    assert!(
        matches!(store.handle(&request("stale",Operation::MoveLayout {target:target.clone(),expected_revision:1,x:0,y:0})),Err(Fault {code,..}) if code=="stale_layout")
    );
    assert!(
        store
            .handle(&request(
                "invalid",
                Operation::MoveLayout {
                    target: target.clone(),
                    expected_revision: 2,
                    x: i32::MIN,
                    y: 0
                }
            ))
            .is_err()
    );
    drop(store);
    let mut store = Store::open(&path).expect("reopen");
    let ResponseBody::Placements { placements } = store
        .handle(&request("list", Operation::GetLayout))
        .expect("layout")
    else {
        panic!("layout list");
    };
    let saved = placements
        .iter()
        .find(|p| p.target == target)
        .expect("saved target");
    assert_eq!((saved.x, saved.y, saved.revision), (120, -50, 2));
    store
        .handle(&request(
            "delete",
            Operation::DeleteTodo {
                id: original.id.clone(),
                expected_revision: 1,
            },
        ))
        .expect("delete");
    assert!(
        matches!(store.handle(&request("after-delete",Operation::MoveLayout {target,expected_revision:2,x:0,y:0})),Err(Fault {code,..}) if code=="not_found")
    );
}

#[test]
fn new_tasks_get_distinct_stable_project_local_positions() {
    let directory = tempfile::tempdir().expect("private app");
    let mut store = Store::open(&directory.path().join("db")).expect("store");
    for number in 0..5 {
        store
            .handle(&request(
                &format!("create-{number}"),
                Operation::CreateTodo {
                    draft: draft(directory.path()),
                },
            ))
            .expect("create");
    }
    let placements = layout::list(&store.connection).expect("positions");
    let tasks: Vec<_> = placements
        .iter()
        .filter(|p| matches!(p.target, Target::Task { .. }))
        .collect();
    let unique: std::collections::HashSet<_> = tasks.iter().map(|p| (p.x, p.y)).collect();
    assert_eq!(tasks.len(), 5);
    assert_eq!(unique.len(), 5);
    let projects: Vec<_> = placements
        .iter()
        .filter(|p| matches!(p.target, Target::Project { .. }))
        .collect();
    assert_eq!(projects.len(), 1);
}

#[test]
fn a_new_task_does_not_land_on_a_manually_moved_task() {
    let directory = tempfile::tempdir().expect("private app");
    let mut store = Store::open(&directory.path().join("db")).expect("store");
    let ResponseBody::Mutation { change, .. } = store
        .handle(&request(
            "first",
            Operation::CreateTodo {
                draft: draft(directory.path()),
            },
        ))
        .expect("create")
    else {
        panic!("task mutation");
    };
    store
        .handle(&request(
            "move",
            Operation::MoveLayout {
                target: Target::Task {
                    id: change.todo.id.clone(),
                },
                expected_revision: 1,
                x: 110,
                y: 0,
            },
        ))
        .expect("manual move");
    store
        .handle(&request(
            "next",
            Operation::CreateTodo {
                draft: draft(directory.path()),
            },
        ))
        .expect("create next");
    let positions = layout::list(&store.connection).expect("placements");
    let tasks: Vec<_> = positions
        .iter()
        .filter(|p| matches!(p.target, Target::Task { .. }))
        .collect();
    assert_eq!(tasks.len(), 2);
    assert_ne!((tasks[0].x, tasks[0].y), (tasks[1].x, tasks[1].y));
}

#[test]
fn schema_eleven_keeps_existing_tasks_and_text_placements_when_backfilling_hexes() {
    let temp = tempfile::tempdir().expect("private app");
    let path = temp.path().join("db");
    let mut store = Store::open(&path).expect("create fixture");
    let draft = draft(temp.path());
    let ResponseBody::Mutation { change, .. } = store
        .handle(&request("create", Operation::CreateTodo { draft }))
        .expect("save")
    else {
        panic!("task saved");
    };
    let target = Target::Task {
        id: change.todo.id.clone(),
    };
    store
        .handle(&request(
            "move",
            Operation::MoveLayout {
                target: target.clone(),
                expected_revision: 1,
                x: -100,
                y: 55,
            },
        ))
        .expect("previous text position");
    store
        .connection
        .execute_batch(
            "DROP INDEX one_execution_slot; DROP VIEW task_session_status; ALTER TABLE executions DROP COLUMN attention_observed_at; DROP INDEX execution_session_order; ALTER TABLE executions DROP COLUMN attention; ALTER TABLE executions DROP COLUMN owner_pid; ALTER TABLE executions DROP COLUMN kind; ALTER TABLE executions DROP COLUMN parent_execution_id; CREATE UNIQUE INDEX one_execution_slot ON executions(active) WHERE active=1; DROP TABLE task_step_events; DROP TABLE task_workflows;
         DROP TABLE task_outputs;
         ALTER TABLE tasks RENAME TO todos;
         ALTER TABLE todos DROP COLUMN task_report;
         ALTER TABLE map_positions DROP COLUMN r;
         ALTER TABLE map_positions DROP COLUMN q;
         PRAGMA user_version=11;",
        )
        .expect("schema eleven");
    drop(store);

    let store = Store::open(&path).expect("upgraded database");
    assert_eq!(
        todo(&store.connection, &change.todo.id).expect("preserved task"),
        change.todo
    );
    let fresh = layout::list(&store.connection).expect("preserved layout");
    let task = fresh
        .iter()
        .find(|p| p.target == target)
        .expect("task position");
    let project = fresh
        .iter()
        .find(|p| matches!(p.target, Target::Project { .. }))
        .expect("project position");
    assert_eq!((task.x, task.y, task.revision), (-100, 55, 2));
    assert!(task.hex.is_some() && task.hex == project.hex);
}

fn populated_schema_twelve(path: &Path, repo_path: &str) -> (Connection, Identity) {
    drop(crate::paths::private_file(path).expect("private fixture database"));
    let connection = Connection::open(path).expect("schema twelve fixture");
    connection
        .pragma_update(None, "foreign_keys", "OFF")
        .expect("allow historical table replacements");
    for sql in [
        include_str!("migrations/001_initial_schema.sql"),
        include_str!("migrations/002_registration_planning_and_events.sql"),
        include_str!("migrations/003_task_soft_deletion.sql"),
        include_str!("migrations/004_workflow_and_attempts.sql"),
        include_str!("migrations/005_managed_workspaces.sql"),
        include_str!("migrations/006_executions_and_cancellation.sql"),
        include_str!("migrations/007_checkout_identity.sql"),
        include_str!("migrations/008_review_snapshots.sql"),
        include_str!("migrations/009_execution_history.sql"),
        include_str!("migrations/010_map_positions.sql"),
        include_str!("migrations/011_main_sessions.sql"),
        include_str!("migrations/012_hex_coordinates.sql"),
    ] {
        connection.execute_batch(sql).expect("historical schema");
    }
    connection
        .pragma_update(None, "foreign_keys", "ON")
        .expect("enforce fixture relationships");
    connection
        .execute(
            "INSERT INTO projects (id,name,repo_path,created_at) VALUES('project','Repo',?1,1)",
            [repo_path],
        )
        .expect("old project");
    connection
        .execute_batch(
            "INSERT INTO metadata VALUES('database_id','existing-db');
             INSERT INTO todos (rowid,id,project_id,title,objective,acceptance,revision,created_at,updated_at)
             VALUES (7,'z-task','project','First task','First objective','First proof',2,1,2),
                    (11,'a-task','project','Second task','Second objective','Second proof',4,1,4);
             INSERT INTO map_positions (kind,entity_id,x,y,revision,q,r)
             VALUES ('project','project',120,-200,6,7,-3),
                    ('task','z-task',-40,30,5,7,-3),
                    ('task','a-task',60,150,2,8,-4);",
        )
        .expect("old tasks and positions");
    let workspace = crate::worktrees::identity(Path::new(repo_path)).expect("fixture checkout");
    connection
        .execute(
            "INSERT INTO main_sessions (task_id,session_id,workspace) VALUES('z-task',?1,?2)",
            params![
                LEGACY_SESSION,
                serde_json::to_string(&workspace).expect("workspace")
            ],
        )
        .expect("link the main session");
    (connection, workspace)
}

const LEGACY_SESSION: &str = "01900000-0000-7000-8000-000000000001";

fn assert_current_task_schema(connection: &Connection) {
    assert_eq!(
        connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .expect("current schema version"),
        super::SCHEMA_VERSION
    );
    let mut tables = connection
        .prepare("SELECT name FROM sqlite_schema WHERE type='table' AND name IN ('todos','tasks')")
        .expect("inspect task table");
    assert_eq!(
        tables
            .query_map([], |row| row.get::<_, String>(0))
            .expect("read table names")
            .collect::<Result<Vec<_>, _>>()
            .expect("table names"),
        ["tasks"]
    );
    assert!(
        !connection
            .prepare("PRAGMA foreign_key_check")
            .expect("prepare foreign key check")
            .exists([])
            .expect("check foreign keys"),
        "task data must not have dangling references"
    );
    for (table, column) in [
        ("executions", "workstream_id"),
        ("main_sessions", "task_id"),
        ("task_outputs", "task_id"),
        ("task_workflows", "task_id"),
    ] {
        assert!(
            connection
                .query_row(
                    r#"SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_list(?1)
                       WHERE "table"='tasks' AND "from"=?2 AND "to"='id')"#,
                    [table, column],
                    |row| row.get::<_, bool>(0)
                )
                .expect("inspect reference to task table"),
            "{table}.{column} must reference tasks.id"
        );
    }
}

fn assert_legacy_snapshot(store: &mut Store, workspace: Identity, latest: Option<&Execution>) {
    let ResponseBody::Snapshot {
        todos, placements, ..
    } = store
        .handle(&request("snapshot", Operation::Snapshot))
        .expect("read migrated snapshot")
    else {
        panic!("expected snapshot with migrated tasks and placements");
    };
    let mut first = serde_json::json!({
        "id": "z-task", "project_id": "project", "title": "First task",
        "objective": "First objective", "acceptance": "First proof", "status": "todo",
        "revision": 2, "created_at": 1, "updated_at": 2
    });
    if let Some(execution) = latest {
        first["execution"] = serde_json::to_value(execution).expect("saved execution");
    }
    assert_eq!(
        serde_json::to_value(todos).expect("task records"),
        serde_json::json!([first, {
            "id": "a-task", "project_id": "project", "title": "Second task",
            "objective": "Second objective", "acceptance": "Second proof", "status": "todo",
            "revision": 4, "created_at": 1, "updated_at": 4
        }]),
        "task data and insertion order must survive migration"
    );
    assert_eq!(
        placements,
        [
            Placement {
                target: Target::Project {
                    id: "project".into()
                },
                x: 120,
                y: -200,
                revision: 6,
                hex: Some((7, -3)),
            },
            Placement {
                target: Target::Task {
                    id: "a-task".into()
                },
                x: 60,
                y: 150,
                revision: 2,
                hex: Some((8, -4)),
            },
            Placement {
                target: Target::Task {
                    id: "z-task".into()
                },
                x: -40,
                y: 30,
                revision: 5,
                hex: Some((7, -3)),
            },
        ],
        "text positions, hex positions, and their revisions must survive migration"
    );
    let (session, saved_workspace): (String, String) = store
        .connection
        .query_row(
            "SELECT session_id,workspace FROM main_sessions WHERE task_id='z-task'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("migrated session row remains stored");
    assert_eq!(session, LEGACY_SESSION);
    assert_eq!(
        serde_json::from_str::<Identity>(&saved_workspace).expect("recorded workspace"),
        workspace
    );
}

#[test]
fn schema_twelve_preserves_tasks_positions_and_main_session_links() {
    let directory = tempfile::tempdir().expect("private app");
    let path = directory.path().join("db");
    let repo_path = draft(directory.path()).repo_path;
    let (connection, workspace) = populated_schema_twelve(&path, &repo_path);
    assert!(
        connection
            .execute("UPDATE todos SET objective='' WHERE id='z-task'", [])
            .is_err(),
        "schema twelve requires an objective"
    );
    drop(connection);

    let mut store = Store::open(&path).expect("upgrade schema twelve");
    assert_current_task_schema(&store.connection);
    assert_legacy_snapshot(&mut store, workspace, None);
}

#[test]
fn schema_thirteen_upgrade_preserves_tasks_positions_executions_and_main_session_links() {
    let directory = tempfile::tempdir().expect("private app");
    let path = directory.path().join("db");
    let repo_path = draft(directory.path()).repo_path;
    let (mut connection, workspace) = populated_schema_twelve(&path, &repo_path);
    connection
        .pragma_update(None, "foreign_keys", "OFF")
        .expect("allow schema thirteen table replacement");
    let migration = connection
        .transaction()
        .expect("schema thirteen transaction");
    migration
        .execute_batch(include_str!(
            "migrations/013_allow_blank_task_objectives.sql"
        ))
        .expect("build populated schema thirteen");
    migration.commit().expect("commit schema thirteen");
    connection
        .pragma_update(None, "foreign_keys", "ON")
        .expect("enforce fixture relationships");
    assert_eq!(
        connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .expect("fixture schema version"),
        13
    );

    let history =
        [("first-run", 1, false), ("second-run", 4, true)].map(|(id, started, success)| {
            Execution {
                id: id.into(),
                workstream_id: "z-task".into(),
                launch_token: format!("{id}-token"),
                fixture: true,
                kind: Default::default(),
                parent_execution_id: None,
                scenario: None,
                lead: None,
                spec: Spec {
                    executable: "/unused/fixture".into(),
                    arguments: Vec::new(),
                    directory: workspace.path.clone(),
                    prompt: "Saved execution prompt".into(),
                    timeout_seconds: 20,
                    output_limit: 4096,
                    artifacts: directory.path().join(id),
                    permission: "read-only".into(),
                },
                phase: Phase::Finished {
                    success,
                    stopped: true,
                    reason: "Fixture finished".into(),
                    exit_code: Some(i32::from(!success)),
                },
                process: None,
                cancellation_requested: false,
                intended_at: started,
                finished_at: Some(started + 1),
            }
        });
    for record in &history {
        connection
            .execute(
                "INSERT INTO executions (id,workstream_id,record,active) VALUES (?1,?2,?3,0)",
                params![
                    record.id,
                    record.workstream_id,
                    serde_json::to_string(record).expect("historical execution")
                ],
            )
            .expect("historical execution row");
    }
    drop(connection);

    let mut store = Store::open(&path).expect("upgrade schema thirteen");
    assert_current_task_schema(&store.connection);
    assert_legacy_snapshot(&mut store, workspace, history.last());
    assert_eq!(
        store
            .handle(&request(
                "executions",
                Operation::GetExecutions {
                    id: "z-task".into(),
                    after: None,
                }
            ))
            .expect("read migrated execution history"),
        ResponseBody::Executions {
            id: "z-task".into(),
            executions: history.into(),
            next: None,
        }
    );
}

#[test]
fn fresh_database_uses_tasks_and_reads_saved_task_after_reopen() {
    let directory = tempfile::tempdir().expect("private app");
    let path = directory.path().join("db");
    let mut store = Store::open(&path).expect("create current schema");
    assert_current_task_schema(&store.connection);
    let ResponseBody::Mutation { change, .. } = store
        .handle(&request(
            "create",
            Operation::CreateTodo {
                draft: draft(directory.path()),
            },
        ))
        .expect("write a task on a fresh database")
    else {
        panic!("expected the saved task");
    };
    drop(store);

    let mut store = Store::open(&path).expect("reopen current schema");
    assert_eq!(
        store
            .handle(&request(
                "read",
                Operation::GetTodo {
                    id: change.todo.id.clone()
                }
            ))
            .expect("read the saved task"),
        ResponseBody::Todo {
            todo: Box::new(change.todo)
        }
    );
}

#[test]
fn named_project_comes_before_its_tasks_and_creation_uses_the_project_id() {
    let temp = tempfile::tempdir().expect("private app");
    let path = temp.path().join("db");
    let mut store = Store::open(&path).expect("store");
    let repo_path = draft(temp.path()).repo_path;
    let registration = request(
        "register",
        Operation::RegisterProject {
            hex: None,
            name: Some("Night market".into()),
            repo_path: repo_path.clone(),
        },
    );
    let response = store.handle(&registration).expect("save empty project");
    assert_eq!(store.handle(&registration).expect("retry"), response);
    let ResponseBody::Project { project, .. } = response else {
        panic!("registered project");
    };
    assert_eq!(project.name, "Night market");
    assert!(todos(&store.connection).expect("tasks").is_empty());
    let duplicate = request(
        "duplicate",
        Operation::RegisterProject {
            hex: None,
            name: Some("Different name".into()),
            repo_path,
        },
    );
    assert_eq!(
        store
            .handle(&duplicate)
            .expect_err("one territory per repository")
            .code,
        "project_exists"
    );
    let task = |project_id| Operation::CreateTerritoryTask {
        project_id,
        title: "A defined task".into(),
        objective: "Read the file".into(),
        hex: None,
    };
    assert_eq!(
        store
            .handle(&request("missing", task("missing".into())))
            .expect_err("unknown project")
            .code,
        "not_found"
    );
    let ResponseBody::Mutation { change, .. } = store
        .handle(&request("task", task(project.id.clone())))
        .expect("add first task")
    else {
        panic!("task created");
    };
    assert_eq!(change.todo.project_id, project.id);
    assert_eq!(&change.project, project.as_ref());
}

#[test]
fn registration_uses_the_requested_hex_and_rejects_occupied_hexes_atomically() {
    let temp = tempfile::tempdir().expect("private app");
    let path = temp.path().join("db");
    let mut store = Store::open(&path).expect("store");
    let first = draft(temp.path()).repo_path;
    let second = draft(&temp.path().join("neighbor")).repo_path;
    let place = |repo_path: String, cell| Operation::RegisterProject {
        repo_path,
        name: None,
        hex: Some(cell),
    };
    let ResponseBody::Project { project, .. } = store
        .handle(&request("first", place(first, (2, -1))))
        .expect("first territory")
    else {
        panic!("project registration");
    };
    let first_id = project.id.clone();
    let original = layout::list(&store.connection).expect("first placement");
    assert_eq!(original[0].hex, Some((2, -1)));
    assert_eq!(
        store
            .handle(&request("occupied", place(second.clone(), (2, -1))))
            .expect_err("occupied hex")
            .code,
        "hex_occupied"
    );
    assert_eq!(
        projects(&store.connection).expect("registered projects"),
        [*project]
    );
    assert_eq!(
        layout::list(&store.connection).expect("unchanged map"),
        original
    );
    assert_eq!(
        store
            .handle(&request("reserved", place(second.clone(), (1, -1))))
            .expect_err("neighbor is reserved")
            .code,
        "hex_reserved"
    );
    let ResponseBody::Project {
        project: second_project,
        ..
    } = store
        .handle(&request("free", place(second, (0, -1))))
        .expect("unreserved hex")
    else {
        panic!("second territory registration");
    };
    let task = |project_id, cell| Operation::CreateTerritoryTask {
        project_id,
        title: "Title only".into(),
        objective: String::new(),
        hex: Some(cell),
    };
    for (id, operation) in [
        ("foreign", task(second_project.id, (2, 0))),
        ("shared", task(first_id.clone(), (1, -1))),
    ] {
        assert_eq!(
            store.handle(&request(id, operation)).expect_err(id).code,
            "hex_not_available"
        );
    }
    assert!(
        todos(&store.connection)
            .expect("no partial writes")
            .is_empty()
    );
    store
        .handle(&request("own", task(first_id, (2, 0))))
        .expect("add title-only task on an owned reserve");
    drop(store);
    let store = Store::open(&path).expect("reopened map");
    let saved = layout::list(&store.connection).expect("saved hexes");
    assert!(saved.contains(&original[0]));
    assert!(saved.iter().any(|placement| placement.hex == Some((0, -1))));
    assert!(saved.iter().any(|placement| placement.hex == Some((2, 0))));
}

fn published_schema_nineteen(path: &Path, repo_path: &str) -> Connection {
    let (connection, workspace) = populated_schema_twelve(path, repo_path);
    connection
        .pragma_update(None, "foreign_keys", "OFF")
        .unwrap();
    for migration in [
        include_str!("migrations/013_allow_blank_task_objectives.sql"),
        include_str!("migrations/014_rename_todos_to_tasks.sql"),
        include_str!("migrations/015_task_status_report.sql"),
        include_str!("migrations/016_task_outputs.sql"),
        include_str!("migrations/017_task_workflows.sql"),
        include_str!("migrations/018_interactive_sessions.sql"),
        include_str!("migrations/019_session_attention.sql"),
    ] {
        connection.execute_batch(migration).unwrap();
    }
    connection
        .pragma_update(None, "foreign_keys", "ON")
        .unwrap();
    let run = serde_json::json!({
        "id":"old-run", "workstream_id":"z-task", "launch_token":"old-token",
        "fixture":false, "kind":"interactive", "lead":{
            "provider":"codex","workspace":workspace,"session_id":LEGACY_SESSION
        },
        "spec":{"executable":"codex","arguments":[],"directory":repo_path,"prompt":"",
                "timeout_seconds":10,"output_limit":1024,"artifacts":repo_path,"permission":"read-only"},
        "phase":{"phase":"finished","success":true,"stopped":false,"reason":"complete","exit_code":0},
        "cancellation_requested":false,"intended_at":1,"finished_at":2
    });
    connection
        .execute(
            "INSERT INTO executions(id,workstream_id,record,active,kind,attention)
         VALUES('old-run','z-task',?1,0,'interactive','finished')",
            [run.to_string()],
        )
        .unwrap();
    connection
}

#[test]
fn published_attention_schema_upgrades_without_resetting_saved_sessions_or_observation_times() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("db");
    let old = published_schema_nineteen(&path, &draft(directory.path()).repo_path);
    assert!(
        old.prepare("SELECT attention_observed_at FROM executions")
            .is_err()
    );
    drop(old);

    for expected_time in [0, 921] {
        let mut store =
            Store::open(&path).expect("open the published or already upgraded database");
        let ResponseBody::Snapshot { todos, .. } =
            store.handle(&request("read", Operation::Snapshot)).unwrap()
        else {
            panic!("expected snapshot");
        };
        let task = todos.iter().find(|task| task.id == "z-task").unwrap();
        assert_eq!(task.sessions.first().unwrap().id, "old-run");
        let saved: (String, i64) = store
            .connection
            .query_row(
                "SELECT attention,attention_observed_at FROM executions WHERE id='old-run'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(saved, ("finished".into(), expected_time));
        store
            .connection
            .execute(
                "UPDATE executions SET attention_observed_at=921 WHERE id='old-run'",
                [],
            )
            .unwrap();
    }
}

#[test]
fn published_schema_twenty_keeps_plan_step_progress_when_session_status_is_added() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("db");
    let old = published_schema_nineteen(&path, &draft(directory.path()).repo_path);
    old.execute_batch(include_str!("migrations/020_task_step_events.sql"))
        .unwrap();
    old.execute(
        "INSERT INTO task_workflows(task_id,run_id,reported_at,plan) VALUES('z-task','old-run',3,?1)",
        [r#"{"steps":[{"id":"build","name":"Build"}]}"#],
    ).unwrap();
    old.execute(
        "INSERT INTO task_step_events(id,task_id,run_id,step_id,state,reported_at)
         VALUES(44,'z-task','old-run','build','done',4)",
        [],
    )
    .unwrap();
    drop(old);

    for _ in 0..2 {
        let mut store = Store::open(&path).unwrap();
        let ResponseBody::TaskPlan { graph: Some(graph) } = store
            .handle(&request(
                "get-plan",
                Operation::GetTaskPlan {
                    id: "z-task".into(),
                },
            ))
            .unwrap()
        else {
            panic!("expected the published plan");
        };
        assert_eq!(graph.workflow.run_id, "old-run");
        assert_eq!(
            graph.states["build"],
            crate::core::task_plan::StepState::Done
        );
        let task = todo(&store.connection, "z-task").unwrap();
        assert_eq!(task.latest_step_event_id, Some(44));
        assert_eq!(task.sessions[0].id, "old-run");
    }
}

#[test]
fn published_schema_twenty_projects_upgrade_to_the_whole_repository() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("db");
    let repo_path = draft(directory.path()).repo_path;
    let old = published_schema_nineteen(&path, &repo_path);
    old.execute_batch(include_str!("migrations/020_task_step_events.sql"))
        .unwrap();
    let registration =
        r#"{"base_branch_choice":"current","default_base_branch":"main","base_branch_issue":null}"#;
    old.execute(
        "UPDATE projects SET registration=?1 WHERE id='project'",
        [registration],
    )
    .unwrap();
    let before: i64 = old
        .query_row("SELECT rowid FROM projects WHERE id='project'", [], |row| {
            row.get(0)
        })
        .unwrap();
    drop(old);

    for _ in 0..2 {
        let store = Store::open(&path).expect("open the schema twenty database");
        assert_current_task_schema(&store.connection);
        let saved: (i64, String, String, String) = store
            .connection
            .query_row(
                "SELECT rowid,name,repo_path,subdirectory FROM projects WHERE id='project'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            saved,
            (before, "Repo".into(), repo_path.clone(), String::new())
        );
        let project = project_by_id(&store.connection, "project").unwrap();
        assert_eq!(project.created_at, 1);
        assert_eq!(
            serde_json::to_value(project.registration).unwrap(),
            serde_json::from_str::<serde_json::Value>(registration).unwrap()
        );
        let linked: Vec<String> = store
            .connection
            .prepare("SELECT id FROM tasks WHERE project_id='project' ORDER BY rowid")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(linked, ["z-task", "a-task"]);
        let position: (i64, i64) = store
            .connection
            .query_row(
                "SELECT q,r FROM map_positions WHERE kind='project' AND entity_id='project'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(position, (7, -3));
    }

    let connection = Connection::open(&path).unwrap();
    connection
        .execute(
            "INSERT INTO projects(id,name,repo_path,created_at,subdirectory)
             VALUES('web','web',?1,2,'apps/web')",
            [&repo_path],
        )
        .expect("a subdirectory project shares the repository");
    assert!(
        connection
            .execute(
                "INSERT INTO projects(id,name,repo_path,created_at,subdirectory)
                 VALUES('copy','copy',?1,3,'')",
                [&repo_path],
            )
            .is_err(),
        "one repository path and subdirectory hold one project"
    );
}
