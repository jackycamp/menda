use super::store::{Store, counts, created_task, draft, request};
use crate::core::task::{ManualStatus, TaskStatus};
use crate::ipc::{Operation, ResponseBody};

#[test]
fn a_task_status_request_keeps_its_wire_json() {
    for (status, json) in [
        (
            Some(ManualStatus::Completed),
            r#"{"kind":"set_task_status","id":"task","expected_revision":3,"status":"completed"}"#,
        ),
        (
            None,
            r#"{"kind":"set_task_status","id":"task","expected_revision":3,"status":null}"#,
        ),
    ] {
        let operation = Operation::SetTaskStatus {
            id: "task".into(),
            expected_revision: 3,
            status,
        };
        assert_eq!(
            serde_json::to_string(&operation).expect("request JSON"),
            json
        );
        assert_eq!(
            serde_json::from_str::<Operation>(json).expect("parse request JSON"),
            operation
        );
    }
}

#[test]
fn a_manual_status_is_saved_replayed_refused_when_stale_and_cleared() {
    let directory = tempfile::tempdir().expect("temporary data");
    let path = directory.path().join("db");
    let mut store = Store::open(&path).expect("open database");
    let task = created_task(&mut store, "create", draft(directory.path()));
    let set = |id: &str, revision, status| {
        request(
            id,
            Operation::SetTaskStatus {
                id: task.id.clone(),
                expected_revision: revision,
                status,
            },
        )
    };
    let completed = set("complete", task.revision, Some(ManualStatus::Completed));
    let reply = store.handle(&completed).expect("set the status");
    let ResponseBody::Mutation { change, .. } = &reply else {
        panic!("expected a mutation");
    };
    assert_eq!(change.todo.manual_status, Some(ManualStatus::Completed));
    assert_eq!(change.todo.revision, task.revision + 1);
    assert_eq!(change.todo.status, TaskStatus::Todo);
    assert_eq!(counts(&store), (1, 1, 2, 2));
    assert_eq!(store.handle(&completed).expect("replay"), reply);
    assert_eq!(counts(&store), (1, 1, 2, 2), "a replay saves no event");

    drop(store);
    let mut store = Store::open(&path).expect("reopen database");
    let ResponseBody::Snapshot { todos, .. } = store
        .handle(&request("snapshot", Operation::Snapshot))
        .expect("snapshot")
    else {
        panic!("expected a snapshot");
    };
    assert_eq!(todos[0].manual_status, Some(ManualStatus::Completed));
    let read = |store: &mut Store| {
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
    };
    let saved = read(&mut store);
    assert_eq!(saved.manual_status, Some(ManualStatus::Completed));

    let stale = store
        .handle(&set("stale", task.revision, Some(ManualStatus::Blocked)))
        .expect_err("stale revision");
    assert_eq!(
        (stale.code.as_str(), stale.message.as_str()),
        (
            "stale_revision",
            "The task changed. Choose its status again."
        )
    );
    assert_eq!(read(&mut store), saved, "a stale request changes nothing");
    assert_eq!(counts(&store), (1, 1, 2, 2));

    let ResponseBody::Mutation { change, .. } = store
        .handle(&set("automatic", saved.revision, None))
        .expect("clear the status")
    else {
        panic!("expected a mutation");
    };
    assert_eq!(change.todo.manual_status, None);
    assert_eq!(change.todo.revision, saved.revision + 1);
    assert_eq!(read(&mut store), change.todo);
    let column: Option<String> = store
        .connection
        .query_row(
            "SELECT manual_status FROM tasks WHERE id=?1",
            [&task.id],
            |row| row.get(0),
        )
        .expect("saved column");
    assert_eq!(column, None);
}

#[test]
fn every_manual_status_is_saved_and_read_back() {
    let directory = tempfile::tempdir().expect("temporary data");
    let mut store = Store::open(&directory.path().join("db")).expect("open database");
    let mut task = created_task(&mut store, "create", draft(directory.path()));
    for status in [
        ManualStatus::Idle,
        ManualStatus::Running,
        ManualStatus::Waiting,
        ManualStatus::Blocked,
        ManualStatus::Failed,
        ManualStatus::Completed,
        ManualStatus::Stopped,
    ] {
        let ResponseBody::Mutation { change, .. } = store
            .handle(&request(
                &format!("set-{status:?}"),
                Operation::SetTaskStatus {
                    id: task.id.clone(),
                    expected_revision: task.revision,
                    status: Some(status),
                },
            ))
            .expect("set the status")
        else {
            panic!("expected a mutation");
        };
        let ResponseBody::Task { todo } = store
            .handle(&request(
                &format!("get-{status:?}"),
                Operation::GetTodo {
                    id: task.id.clone(),
                },
            ))
            .expect("read the task")
        else {
            panic!("expected a task");
        };
        assert_eq!(todo.manual_status, Some(status));
        assert_eq!(*todo, change.todo);
        task = *todo;
    }
}
