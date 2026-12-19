use std::path::Path;

use rusqlite::{Connection, params};

use super::store::{Store, counts, created_task, draft, request};
use crate::core::exec::{Execution, Phase, Spec, WorkspaceIdentity};
use crate::core::geom::{MapView, Placement, Target, WindowState};
use crate::db::layout;
use crate::db::migrations::SCHEMA_VERSION;
use crate::db::task::todo;
use crate::ipc::{Operation, ResponseBody};

#[test]
fn schema_one_upgrade_preserves_records_events_and_deduplication() {
    let directory = tempfile::tempdir().expect("fixture data");
    let path = directory.path().join("db");
    drop(crate::app_data::private_file(&path).expect("private fixture database"));
    let connection = Connection::open(&path).expect("schema one fixture");
    connection
        .execute_batch(include_str!("../../db/migrations/001_initial_schema.sql"))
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
        .connection
        .execute(
            "UPDATE map_positions SET x=-100,y=55,revision=2 WHERE kind='task' AND entity_id=?1",
            [&change.todo.id],
        )
        .expect("previous text position");
    store
        .connection
        .execute_batch(
            "DROP INDEX one_execution_slot; DROP VIEW task_session_status; ALTER TABLE executions DROP COLUMN attention_observed_at; DROP INDEX execution_session_order; ALTER TABLE executions DROP COLUMN attention; ALTER TABLE executions DROP COLUMN owner_pid; ALTER TABLE executions DROP COLUMN kind; ALTER TABLE executions DROP COLUMN parent_execution_id; CREATE UNIQUE INDEX one_execution_slot ON executions(active) WHERE active=1; DROP TABLE task_step_events; DROP TABLE task_workflows;
         DROP TABLE task_outputs;
         DROP TABLE map_view;
         DROP TABLE window_state;
         DROP TABLE task_menu_state;
         DROP TABLE task_links;
         ALTER TABLE tasks DROP COLUMN manual_status;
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

fn populated_schema_twelve(path: &Path, repo_path: &str) -> (Connection, WorkspaceIdentity) {
    drop(crate::app_data::private_file(path).expect("private fixture database"));
    let connection = Connection::open(path).expect("schema twelve fixture");
    connection
        .pragma_update(None, "foreign_keys", "OFF")
        .expect("allow historical table replacements");
    for sql in [
        include_str!("../../db/migrations/001_initial_schema.sql"),
        include_str!("../../db/migrations/002_registration_planning_and_events.sql"),
        include_str!("../../db/migrations/003_task_soft_deletion.sql"),
        include_str!("../../db/migrations/004_workflow_and_attempts.sql"),
        include_str!("../../db/migrations/005_managed_workspaces.sql"),
        include_str!("../../db/migrations/006_executions_and_cancellation.sql"),
        include_str!("../../db/migrations/007_checkout_identity.sql"),
        include_str!("../../db/migrations/008_review_snapshots.sql"),
        include_str!("../../db/migrations/009_execution_history.sql"),
        include_str!("../../db/migrations/010_map_positions.sql"),
        include_str!("../../db/migrations/011_main_sessions.sql"),
        include_str!("../../db/migrations/012_hex_coordinates.sql"),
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
    let workspace = WorkspaceIdentity::read(Path::new(repo_path)).expect("fixture checkout");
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
        SCHEMA_VERSION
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

fn assert_legacy_snapshot(
    store: &mut Store,
    workspace: WorkspaceIdentity,
    latest: Option<&Execution>,
) {
    let ResponseBody::Snapshot {
        todos, placements, ..
    } = store
        .handle(&request("snapshot", Operation::Snapshot))
        .expect("read migrated snapshot")
    else {
        panic!("expected snapshot with migrated tasks and placements");
    };
    // Snapshots omit the saved run record. The explicit task read keeps it.
    let first = serde_json::json!({
        "id": "z-task", "project_id": "project", "title": "First task",
        "objective": "First objective", "acceptance": "First proof", "status": "todo",
        "revision": 2, "created_at": 1, "updated_at": 2
    });
    let ResponseBody::Task { todo } = store
        .handle(&request(
            "get-task",
            Operation::GetTodo {
                id: "z-task".into(),
            },
        ))
        .expect("read migrated task")
    else {
        panic!("expected one task");
    };
    assert_eq!(
        todo.execution.as_ref(),
        latest,
        "the saved run record survives"
    );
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
        serde_json::from_str::<WorkspaceIdentity>(&saved_workspace).expect("recorded workspace"),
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
            "../../db/migrations/013_allow_blank_task_objectives.sql"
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
                task_id: "z-task".into(),
                launch_token: Some(format!("{id}-token")),
                fixture: Some(true),
                kind: Default::default(),
                parent_execution_id: None,
                provider_session: None,
                spec: Spec {
                    executable: "/unused/fixture".into(),
                    arguments: Some(Vec::new()),
                    directory: workspace.path.clone(),
                    prompt: Some("Saved execution prompt".into()),
                    timeout_seconds: Some(20),
                    output_limit: Some(4096),
                    artifacts: Some(directory.path().join(id)),
                    permission: Some("read-only".into()),
                },
                phase: Phase::Finished {
                    success,
                    stopped: true,
                    reason: "Fixture finished".into(),
                    exit_code: Some(i32::from(!success)),
                },
                process: None,
                cancellation_requested: Some(false),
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
                    record.task_id,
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
        ResponseBody::Task {
            todo: Box::new(change.todo)
        }
    );
}

fn published_schema_nineteen(path: &Path, repo_path: &str) -> Connection {
    let (connection, workspace) = populated_schema_twelve(path, repo_path);
    connection
        .pragma_update(None, "foreign_keys", "OFF")
        .unwrap();
    for migration in [
        include_str!("../../db/migrations/013_allow_blank_task_objectives.sql"),
        include_str!("../../db/migrations/014_rename_todos_to_tasks.sql"),
        include_str!("../../db/migrations/015_task_status_report.sql"),
        include_str!("../../db/migrations/016_task_outputs.sql"),
        include_str!("../../db/migrations/017_task_workflows.sql"),
        include_str!("../../db/migrations/018_interactive_sessions.sql"),
        include_str!("../../db/migrations/019_session_attention.sql"),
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
fn schema_twenty_keeps_saved_plan_session_and_clock_with_or_without_the_old_repair() {
    for clock in [None, Some(921)] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("db");
        let old = published_schema_nineteen(&path, &draft(directory.path()).repo_path);
        old.execute_batch(include_str!("../../db/migrations/020_task_step_events.sql"))
            .unwrap();
        if let Some(clock) = clock {
            // The previous release could create this column and view without
            // changing user_version. Keep that already repaired layout valid too.
            old.execute_batch(
                "ALTER TABLE executions ADD COLUMN attention_observed_at INTEGER NOT NULL DEFAULT 0;
                 CREATE VIEW task_session_status AS
                    SELECT workstream_id,rowid AS ordinal,active,
                        json_object(
                            'id',id, 'kind',kind, 'provider',json_extract(record,'$.lead.provider'),
                            'attention',attention, 'active',json(CASE active WHEN 1 THEN 'true' ELSE 'false' END),
                            'resumable',json(CASE WHEN json_type(record,'$.lead.session_id')='text' THEN 'true' ELSE 'false' END)
                        ) AS summary
                    FROM executions WHERE json_type(record,'$.lead')='object';"
            ).expect("old unnumbered repair");
            old.execute(
                "UPDATE executions SET attention_observed_at=?1 WHERE id='old-run'",
                [clock],
            )
            .expect("saved session observation");
        }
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
        assert_eq!(
            old.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
                .unwrap(),
            20
        );
        drop(old);

        for _ in 0..2 {
            let mut store = Store::open(&path).expect("upgrade or reopen database");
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
                crate::core::task::plan::StepState::Done
            );
            let task = todo(&store.connection, "z-task").unwrap();
            assert_eq!(task.latest_step_event_id, Some(44));
            assert_eq!(task.sessions[0].id, "old-run");
            assert_eq!(
                task.sessions[0].attention,
                crate::core::exec::Attention::Finished
            );
            let saved_clock: i64 = store
                .connection
                .query_row(
                    "SELECT attention_observed_at FROM executions WHERE id='old-run'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(saved_clock, clock.unwrap_or_default());
            assert_eq!(
                store
                    .connection
                    .pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
                    .unwrap(),
                SCHEMA_VERSION
            );
        }
    }
}

#[test]
fn schema_twenty_one_gets_an_empty_map_view_that_refuses_invalid_rows() {
    let directory = tempfile::tempdir().expect("private app");
    let path = directory.path().join("db");
    let mut store = Store::open(&path).expect("create current schema");
    let task = created_task(&mut store, "create", draft(directory.path()));
    store
        .connection
        .execute_batch(
            "DROP TABLE map_view; DROP TABLE window_state; DROP TABLE task_menu_state;
             DROP TABLE task_links; ALTER TABLE tasks DROP COLUMN manual_status;
             PRAGMA user_version=21;",
        )
        .expect("schema twenty-one");
    drop(store);

    let mut store = Store::open(&path).expect("upgrade schema twenty-one");
    assert_eq!(
        store
            .connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .expect("schema version"),
        SCHEMA_VERSION
    );
    assert_eq!(
        store
            .handle(&request("get-view", Operation::GetMapView))
            .expect("read the map view"),
        ResponseBody::MapView {
            view: None,
            window: None,
            task_menu: None,
        }
    );
    assert_eq!(
        todo(&store.connection, &task.id).expect("preserved task"),
        task
    );
    let insert = |values: &str| {
        store.connection.execute(
            &format!(
                "INSERT INTO map_view(id,center_x,center_y,scale,cursor_q,cursor_r,cursor_shown) VALUES({values})"
            ),
            [],
        )
    };
    for values in [
        "2,0,0,60,0,0,0",
        "1,1e999,0,60,0,0,0",
        "1,0,2000001,60,0,0,0",
        "1,0,0,1e300,0,0,0",
        "1,0,0,NULL,0,0,0",
        "1,0,0,0,0,0,0",
        "1,0,0,60,1000001,0,0",
        "1,0,0,60,0,0,2",
    ] {
        assert!(insert(values).is_err(), "the database accepted ({values})");
    }
    insert("1,0,0,60,0,0,0").expect("a valid row");
    assert!(insert("1,0,0,60,0,0,0").is_err(), "a second row");
}

#[test]
fn schema_twenty_two_gets_an_empty_window_state_that_refuses_invalid_rows() {
    let directory = tempfile::tempdir().expect("private app");
    let path = directory.path().join("db");
    let mut store = Store::open(&path).expect("create current schema");
    let view = MapView {
        center: (12.5, -3.25),
        scale: 75.0,
        cursor: (3, -2),
        cursor_shown: true,
    };
    store
        .handle(&request(
            "save-view",
            Operation::SaveMapView {
                view: Some(view),
                window: None,
                task_menu: None,
            },
        ))
        .expect("save the map view");
    store
        .connection
        .execute_batch(
            "DROP TABLE window_state; DROP TABLE task_menu_state; DROP TABLE task_links;
             ALTER TABLE tasks DROP COLUMN manual_status; PRAGMA user_version=22;",
        )
        .expect("schema twenty-two");
    drop(store);

    let mut store = Store::open(&path).expect("upgrade schema twenty-two");
    assert_eq!(
        store
            .connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .expect("schema version"),
        SCHEMA_VERSION
    );
    let get = |store: &mut Store| {
        store
            .handle(&request("get-view", Operation::GetMapView))
            .expect("read the map view")
    };
    assert_eq!(
        get(&mut store),
        ResponseBody::MapView {
            view: Some(view),
            window: None,
            task_menu: None,
        }
    );
    let insert = |store: &Store, values: &str| {
        store.connection.execute(
            &format!("INSERT INTO window_state(id,width,height,x,y,maximized) VALUES({values})"),
            [],
        )
    };
    for values in [
        "2,1280,825,NULL,NULL,0",
        "1,1e999,825,NULL,NULL,0",
        "1,1280,100001,NULL,NULL,0",
        "1,1280,0,NULL,NULL,0",
        "1,NULL,825,NULL,NULL,0",
        "1,1280,825,10,NULL,0",
        "1,1280,825,NULL,10,0",
        "1,1280,825,-100001,10,0",
        "1,1280,825,NULL,NULL,2",
    ] {
        assert!(
            insert(&store, values).is_err(),
            "the database accepted ({values})"
        );
    }
    insert(&store, "1,1280,825,NULL,NULL,0").expect("a valid row without a position");
    assert!(
        insert(&store, "1,1280,825,NULL,NULL,0").is_err(),
        "a second row"
    );
    store
        .connection
        .execute("DELETE FROM window_state", [])
        .expect("remove the row");
    insert(&store, "1,1280,825,-1440,25,1").expect("a valid row with a position");
    assert_eq!(
        get(&mut store),
        ResponseBody::MapView {
            view: Some(view),
            window: Some(WindowState {
                size: (1280.0, 825.0),
                position: Some((-1440.0, 25.0)),
                maximized: true,
            }),
            task_menu: None,
        }
    );
}

#[test]
fn schema_twenty_three_gets_an_empty_task_menu_state_that_refuses_invalid_rows() {
    let directory = tempfile::tempdir().expect("private app");
    let path = directory.path().join("db");
    let mut store = Store::open(&path).expect("create current schema");
    let view = MapView {
        center: (12.5, -3.25),
        scale: 75.0,
        cursor: (3, -2),
        cursor_shown: true,
    };
    let window = WindowState {
        size: (1280.0, 825.0),
        position: Some((-1440.0, 25.0)),
        maximized: false,
    };
    store
        .handle(&request(
            "save-view",
            Operation::SaveMapView {
                view: Some(view),
                window: Some(window),
                task_menu: None,
            },
        ))
        .expect("save the map view and the window");
    store
        .connection
        .execute_batch(
            "DROP TABLE task_menu_state; DROP TABLE task_links;
             ALTER TABLE tasks DROP COLUMN manual_status; PRAGMA user_version=23;",
        )
        .expect("schema twenty-three");
    drop(store);

    let mut store = Store::open(&path).expect("upgrade schema twenty-three");
    assert_eq!(
        store
            .connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .expect("schema version"),
        SCHEMA_VERSION
    );
    let get = |store: &mut Store| {
        store
            .handle(&request("get-view", Operation::GetMapView))
            .expect("read the map view")
    };
    assert_eq!(
        get(&mut store),
        ResponseBody::MapView {
            view: Some(view),
            window: Some(window),
            task_menu: None,
        }
    );
    let insert = |store: &Store, values: &str| {
        store.connection.execute(
            &format!(
                "INSERT INTO task_menu_state(id,x,y,width,height,menu_width,menu_height,terminal_width,terminal_height)
                 VALUES({values})"
            ),
            [],
        )
    };
    for values in [
        "2,0,0,450,342,NULL,NULL,NULL,NULL",
        "1,0,0,450,342,450,NULL,NULL,NULL",
        "1,0,0,450,342,NULL,NULL,100001,342",
    ] {
        assert!(
            insert(&store, values).is_err(),
            "the database accepted ({values})"
        );
    }
}

#[test]
fn schema_twenty_five_gives_every_task_the_automatic_status() {
    let directory = tempfile::tempdir().expect("private app");
    let path = directory.path().join("db");
    let mut store = Store::open(&path).expect("create current schema");
    let task = created_task(&mut store, "create", draft(directory.path()));
    store
        .connection
        .execute_batch("ALTER TABLE tasks DROP COLUMN manual_status; PRAGMA user_version=25;")
        .expect("schema twenty-five");
    drop(store);

    let store = Store::open(&path).expect("upgrade schema twenty-five");
    assert_eq!(
        store
            .connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .expect("schema version"),
        SCHEMA_VERSION
    );
    let upgraded = todo(&store.connection, &task.id).expect("preserved task");
    assert_eq!(upgraded, task);
    assert_eq!(upgraded.manual_status, None);
    let set = |value: &str| {
        store.connection.execute(
            "UPDATE tasks SET manual_status=?1 WHERE id=?2",
            [value, &task.id],
        )
    };
    for value in ["queued", "Completed", ""] {
        assert!(set(value).is_err(), "the database accepted {value:?}");
    }
    set("completed").expect("a valid status");
    assert_eq!(
        todo(&store.connection, &task.id)
            .expect("task with a manual status")
            .manual_status,
        Some(crate::core::task::ManualStatus::Completed)
    );
}
