use super::store::{Store, created_task, draft, request};
use crate::core::task::ManualStatus;
use crate::ipc::{Operation, ResponseBody, Task};

fn set(store: &mut Store, task: &Task, revision: i64, status: Option<ManualStatus>) -> Task {
    let ResponseBody::Mutation { change, .. } = store
        .handle(&request(
            &format!("set-{status:?}"),
            Operation::SetTaskStatus {
                id: task.id.clone(),
                expected_revision: revision,
                status,
            },
        ))
        .expect("set the status")
    else {
        panic!("expected a mutation");
    };
    change.todo
}

fn read(store: &mut Store, task: &Task) -> Task {
    let ResponseBody::Task { todo } = store
        .handle(&request(
            "get",
            Operation::GetTodo {
                id: task.id.clone(),
            },
        ))
        .expect("read the task")
    else {
        panic!("expected a task");
    };
    *todo
}

#[test]
fn every_manual_status_and_automatic_are_saved_and_read_back() {
    let directory = tempfile::tempdir().expect("temporary data");
    let mut store = Store::open(&directory.path().join("db")).expect("open database");
    let mut task = created_task(&mut store, "create", draft(directory.path()));
    for status in [
        Some(ManualStatus::Idle),
        Some(ManualStatus::Running),
        Some(ManualStatus::Waiting),
        Some(ManualStatus::Blocked),
        Some(ManualStatus::Failed),
        Some(ManualStatus::Completed),
        Some(ManualStatus::Stopped),
        None,
    ] {
        let changed = set(&mut store, &task, task.revision, status);
        task = read(&mut store, &task);
        assert_eq!(task.manual_status, status);
        assert_eq!(task, changed);
    }
}

#[test]
fn a_stale_status_choice_changes_nothing() {
    let directory = tempfile::tempdir().expect("temporary data");
    let mut store = Store::open(&directory.path().join("db")).expect("open database");
    let task = created_task(&mut store, "create", draft(directory.path()));
    let saved = set(
        &mut store,
        &task,
        task.revision,
        Some(ManualStatus::Completed),
    );
    let stale = store
        .handle(&request(
            "stale",
            Operation::SetTaskStatus {
                id: task.id.clone(),
                expected_revision: task.revision,
                status: Some(ManualStatus::Blocked),
            },
        ))
        .expect_err("stale revision");
    assert_eq!(stale.code, "stale_revision");
    assert_eq!(read(&mut store, &task), saved);
}
