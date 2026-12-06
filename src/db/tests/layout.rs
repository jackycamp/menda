use super::support::{draft, request};
use crate::core::geom::Target;
use crate::db::layout;
use crate::db::project::projects;
use crate::db::store::Store;
use crate::db::task::todos;
use crate::ipc::{Operation, ResponseBody};

#[test]
fn new_tasks_get_distinct_hex_positions_without_cartesian_allocation() {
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
    let unique: std::collections::HashSet<_> =
        tasks.iter().map(|p| p.hex.expect("hex position")).collect();
    assert!(tasks.iter().all(|p| (p.x, p.y) == (0, 0)));
    assert_eq!(tasks.len(), 5);
    assert_eq!(unique.len(), 5);
    let projects: Vec<_> = placements
        .iter()
        .filter(|p| matches!(p.target, Target::Project { .. }))
        .collect();
    assert_eq!(projects.len(), 1);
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
