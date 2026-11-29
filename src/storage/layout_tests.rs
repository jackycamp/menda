use super::tests::{draft, request};
use super::*;
use crate::core::layout::Target;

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
            "ALTER TABLE map_positions DROP COLUMN r;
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

#[test]
fn schema_twelve_preserves_tasks_positions_and_main_session_links() {
    let directory = tempfile::tempdir().expect("private app");
    let path = directory.path().join("db");
    drop(crate::paths::private_file(&path).expect("private fixture database"));
    let connection = Connection::open(&path).expect("schema twelve fixture");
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
    let repo_path = draft(directory.path()).repo_path;
    connection
        .execute(
            "INSERT INTO projects (id,name,repo_path,created_at) VALUES('project','Repo',?1,1)",
            [&repo_path],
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
    assert!(
        connection
            .execute("UPDATE todos SET objective='' WHERE id='z-task'", [])
            .is_err(),
        "the old schema requires an objective"
    );
    let workspace = crate::worktrees::identity(Path::new(&repo_path)).expect("fixture checkout");
    let session = "01900000-0000-7000-8000-000000000001";
    connection
        .execute(
            "INSERT INTO main_sessions (task_id,session_id,workspace) VALUES('z-task',?1,?2)",
            params![
                session,
                serde_json::to_string(&workspace).expect("workspace")
            ],
        )
        .expect("link the main session");
    let old_tasks = todos(&connection).expect("old tasks");
    let old_placements = layout::list(&connection).expect("old placements");
    drop(connection);

    let mut store = Store::open(&path).expect("upgrade schema twelve");
    assert_eq!(
        store
            .connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .expect("current schema version"),
        13
    );
    assert_eq!(todos(&store.connection).expect("saved tasks"), old_tasks);
    assert_eq!(
        layout::list(&store.connection).expect("saved positions"),
        old_placements
    );
    let ResponseBody::MainSession {
        id,
        revision,
        workspace: saved_workspace,
        session_id,
        ..
    } = store
        .handle(&request(
            "session",
            Operation::GetMainSession {
                id: "z-task".into(),
            },
        ))
        .expect("open the saved session")
    else {
        panic!("main session metadata");
    };
    assert_eq!(id, "z-task");
    assert_eq!(revision, 2);
    assert_eq!(saved_workspace, workspace);
    assert_eq!(session_id.as_deref(), Some(session));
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
