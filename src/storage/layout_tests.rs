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
