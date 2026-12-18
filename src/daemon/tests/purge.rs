use std::fs;
use std::path::{Path, PathBuf};

use super::store::{
    Store, count, created_task, deletable_task, delete, draft, execution, finished, git_state,
    insert_execution, request, seed_retired_ownership,
};
use crate::core::exec::Phase;
use crate::ipc::{Operation, Request, ResponseBody, Task, TaskDraft};

fn purge(task: &Task) -> Request {
    request(
        "purge",
        Operation::PurgeTodo {
            id: task.id.clone(),
            expected_revision: task.revision,
        },
    )
}

type Rows = Vec<Vec<rusqlite::types::Value>>;

fn task_columns(store: &Store) -> Vec<(String, String)> {
    let mut columns: Vec<(String, String)> = store
        .connection
        .prepare(
            "SELECT m.name,f.\"from\" FROM sqlite_master m JOIN pragma_foreign_key_list(m.name) f
             WHERE m.type='table' AND f.\"table\" IN ('tasks','todos') ORDER BY m.name",
        )
        .expect("schema")
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .expect("references")
        .collect::<Result<_, _>>()
        .expect("reference rows");
    columns.push(("map_positions".into(), "entity_id".into()));
    columns.push(("tasks".into(), "id".into()));
    columns
}

fn rows(store: &Store, table: &str, column: &str, id: &str) -> Rows {
    let mut statement = store
        .connection
        .prepare(&format!(
            "SELECT * FROM {table} WHERE {column}=?1 ORDER BY rowid"
        ))
        .expect("select rows");
    let width = statement.column_count();
    statement
        .query_map([id], |row| (0..width).map(|i| row.get(i)).collect())
        .expect("query rows")
        .collect::<Result<_, _>>()
        .expect("read rows")
}

fn task_rows(store: &Store, id: &str) -> Vec<(String, Rows)> {
    task_columns(store)
        .into_iter()
        .map(|(table, column)| {
            let saved = rows(store, &table, &column, id);
            (table, saved)
        })
        .filter(|(_, saved)| !saved.is_empty())
        .collect()
}

fn placement_events(store: &Store, id: &str) -> i64 {
    store
        .connection
        .query_row(
            "SELECT count(*) FROM events WHERE workstream_id IS NULL
             AND json_extract(payload,'$.placement.target.id')=?1",
            [id],
            |r| r.get(0),
        )
        .expect("placement events")
}

fn saved_requests(store: &Store, id: &str) -> Vec<String> {
    store
        .connection
        .prepare(
            "SELECT request_id FROM requests WHERE instr(operation,?1)>0 OR instr(response,?1)>0",
        )
        .expect("requests")
        .query_map([id], |r| r.get(0))
        .expect("query requests")
        .collect::<Result<_, _>>()
        .expect("request IDs")
}

fn record_history(store: &Store, task: &Task) -> PathBuf {
    let artifacts = store.root.join("artifacts").join(&task.id);
    let run_id = format!("{}-run", task.id);
    let mut run = execution(task, &run_id, finished(), store.root.clone());
    let run_artifacts = artifacts.join("executions").join(&run_id);
    fs::create_dir_all(&run_artifacts).expect("artifacts");
    fs::write(run_artifacts.join("stdout.log"), "private output").expect("log");
    run.spec.artifacts = Some(run_artifacts);
    insert_execution(store, &run, false);
    for (sql, label) in [
        (
            "INSERT INTO task_outputs(task_id,run_id,reported_at,output) VALUES(?1,?1||'-run',1,'{}')",
            "output",
        ),
        (
            "INSERT INTO task_workflows(task_id,run_id,reported_at,plan) VALUES(?1,?1||'-run',1,'{}')",
            "workflow",
        ),
        (
            "INSERT INTO task_step_events(task_id,run_id,step_id,state,reported_at) VALUES(?1,?1||'-run','plan','done',1)",
            "step",
        ),
        (
            "INSERT INTO attempts(id,workstream_id,step,pass,attempt_number,session_id,started_at,finished_at,result) VALUES(?1||'-attempt',?1,'\"plan\"',1,1,'lead',1,2,'{}')",
            "attempt",
        ),
        (
            "INSERT INTO main_sessions(task_id,session_id,workspace) VALUES(?1,?1||'-session','/workspace')",
            "main session",
        ),
        (
            "INSERT INTO review_snapshots(id,workstream_id,record,state,created_at) VALUES(?1||'-snapshot',?1,'{}','approved',1)",
            "snapshot",
        ),
        (
            "INSERT INTO approval_decisions(id,workstream_id,snapshot_id,decision,created_at) VALUES(?1||'-decision',?1,?1||'-snapshot','approved',1)",
            "decision",
        ),
        (
            "INSERT INTO provisioning_requests(request_id,operation,workstream_id) VALUES(?1||'-provision','{}',?1)",
            "provisioning",
        ),
        (
            "INSERT OR REPLACE INTO map_positions(kind,entity_id,x,y,revision) VALUES('task',?1,4,5,1)",
            "position",
        ),
        (
            "INSERT INTO events(id,workstream_id,event_type,timestamp,payload) VALUES(?1||'-moved',NULL,'MapPositionChanged',1,json_object('placement',json_object('target',json_object('kind','task','id',?1),'x',4,'y',5,'revision',1)))",
            "layout event",
        ),
    ] {
        store
            .connection
            .execute(sql, [&task.id])
            .unwrap_or_else(|error| panic!("save {label}: {error}"));
    }
    artifacts
}

fn other_task(store: &mut Store, root: &Path) -> Task {
    let draft = TaskDraft {
        title: "Keep task".into(),
        objective: "Stay on the map".into(),
        acceptance: "Still readable".into(),
        ..draft(root)
    };
    created_task(store, "save-other", draft)
}

struct Locked(PathBuf);

impl Locked {
    fn new(path: PathBuf) -> Option<Self> {
        use std::os::unix::fs::PermissionsExt;
        if rustix::process::geteuid().is_root() {
            return None;
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o500)).expect("lock directory");
        Some(Self(path))
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
    }
}

#[test]
fn soft_delete_keeps_every_task_record_and_artifact() {
    let (_root, mut store, task) = deletable_task();
    seed_retired_ownership(&store, &task);
    let artifacts = record_history(&store, &task);
    let mut before = task_rows(&store, &task.id);
    let events = count(&store, "events");
    store.handle(&delete(&task)).expect("soft delete");

    let mut after = task_rows(&store, &task.id);
    let deleted_at = |saved: &mut Vec<(String, Rows)>| {
        let tasks = saved
            .iter_mut()
            .find(|(table, _)| table == "tasks")
            .expect("task row");
        let column = store
            .connection
            .prepare("SELECT * FROM tasks")
            .expect("columns")
            .column_index("deleted_at")
            .expect("deleted_at column");
        std::mem::replace(&mut tasks.1[0][column], rusqlite::types::Value::Null)
    };
    assert_eq!(deleted_at(&mut before), rusqlite::types::Value::Null);
    assert!(matches!(
        deleted_at(&mut after),
        rusqlite::types::Value::Integer(_)
    ));
    let event_rows = |saved: &mut Vec<(String, Rows)>| {
        let index = saved
            .iter()
            .position(|(table, _)| table == "events")
            .expect("events");
        saved.remove(index).1
    };
    let (old_events, new_events) = (event_rows(&mut before), event_rows(&mut after));
    assert_eq!(new_events[..old_events.len()], old_events[..]);
    assert_eq!(new_events.len(), old_events.len() + 1);
    assert_eq!(count(&store, "events"), events + 1);
    let event_type: String = store
        .connection
        .query_row(
            "SELECT event_type FROM events ORDER BY sequence DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .expect("latest event");
    assert_eq!(event_type, "WorkstreamDeleted");
    assert_eq!(after, before, "soft delete keeps even retired records");
    assert_eq!(placement_events(&store, &task.id), 1);
    assert!(
        artifacts
            .join(format!("executions/{}-run/stdout.log", task.id))
            .exists()
    );
}

#[test]
fn purge_removes_every_task_record_and_artifact_but_keeps_source_and_other_tasks() {
    let (root, mut store, task) = deletable_task();
    let other = other_task(&mut store, root.path());
    let other_artifacts = record_history(&store, &other);
    let other_rows = task_rows(&store, &other.id);
    seed_retired_ownership(&store, &task);
    let source = root.path().join("repo");
    let git_before = git_state(&source);
    let artifacts = record_history(&store, &task);
    let linked = created_task(&mut store, "save-linked", draft(root.path()));
    store
        .connection
        .execute(
            "INSERT INTO task_links(from_task_id,to_task_id) VALUES(?1,?2),(?3,?1)",
            [&task.id, &linked.id, &other.id],
        )
        .expect("links from and to the task");
    store
        .handle(&request(
            "rename-linked",
            Operation::RenameTodo {
                id: linked.id.clone(),
                expected_revision: linked.revision,
                title: "Linked task".into(),
            },
        ))
        .expect("rename the linked task");
    let covered: Vec<String> = task_rows(&store, &task.id)
        .into_iter()
        .map(|(table, _)| table)
        .collect();
    for (table, _) in task_columns(&store) {
        assert!(covered.contains(&table), "the history covers {table}");
    }
    assert_eq!(placement_events(&store, &task.id), 1);

    let command = purge(&task);
    let purged = store.handle(&command).expect("purge stopped task");
    assert!(
        matches!(&purged, ResponseBody::Deleted { deleted_todo_id, .. } if deleted_todo_id == &task.id)
    );
    assert_eq!(task_rows(&store, &task.id), vec![]);
    assert_eq!(placement_events(&store, &task.id), 0);
    assert!(!artifacts.exists(), "task artifacts are removed");
    let mentions: i64 = store
        .connection
        .query_row(
            "SELECT count(*) FROM events WHERE instr(payload,?1)>0 AND event_type<>'WorkstreamPurged'",
            [&task.id],
            |r| r.get(0),
        )
        .expect("count mentions");
    assert_eq!(mentions, 0, "no saved event keeps the task");
    let linked_from: String = store
        .connection
        .query_row(
            "SELECT json_extract(payload,'$.todo.linked_from') FROM events
             WHERE workstream_id=?1 AND event_type='WorkstreamUpdated'",
            [&linked.id],
            |r| r.get(0),
        )
        .expect("the linked task's rename event");
    assert_eq!(linked_from, "[]");
    assert_eq!(
        saved_requests(&store, &task.id),
        vec!["purge"],
        "only the purge receipt remains"
    );
    let (workstream, payload): (Option<String>, String) = store
        .connection
        .query_row(
            "SELECT workstream_id,payload FROM events WHERE event_type='WorkstreamPurged'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("purge event");
    assert_eq!(workstream, None);
    assert_eq!(
        serde_json::from_str::<crate::ipc::EventPayload>(&payload).expect("payload"),
        crate::ipc::EventPayload::Deleted {
            deleted_todo_id: task.id.clone()
        }
    );

    assert_eq!(
        fs::read(root.path().join("repo/user.txt")).expect("source retained"),
        b"original dirty bytes"
    );
    assert_eq!(git_state(&source), git_before);
    assert_eq!(task_rows(&store, &other.id), other_rows);
    assert!(
        other_artifacts
            .join(format!("executions/{}-run/stdout.log", other.id))
            .exists()
    );
    assert_eq!(count(&store, "projects"), 1);

    assert_eq!(store.handle(&command).expect("dedup"), purged);
    drop(store);
    let mut store = Store::open(&root.path().join("db")).expect("reopen");
    assert_eq!(store.handle(&command).expect("durable dedup"), purged);
    assert_eq!(
        store
            .handle(&request("purge-again", command.operation))
            .expect_err("purged task is gone")
            .code,
        "not_found"
    );
}

#[test]
fn purge_removes_the_move_events_and_receipts_of_a_moved_task() {
    let (_root, mut store, task) = deletable_task();
    store
        .handle(&request(
            "move",
            Operation::MoveTask {
                id: task.id.clone(),
                from: (0, 0),
                to: (0, 1),
            },
        ))
        .expect("move the task off the anchor");
    assert_eq!(placement_events(&store, &task.id), 1);
    assert_eq!(saved_requests(&store, &task.id), ["save", "move"]);

    store.handle(&purge(&task)).expect("purge the moved task");
    assert_eq!(placement_events(&store, &task.id), 0);
    assert_eq!(saved_requests(&store, &task.id), ["purge"]);
}

#[test]
fn purge_refuses_a_running_task_and_keeps_its_records_and_artifacts() {
    let (_root, mut store, task) = deletable_task();
    let artifacts = record_history(&store, &task);
    let mut running = execution(&task, "running", Phase::Running, store.root.clone());
    running.finished_at = None;
    insert_execution(&store, &running, true);
    let before = task_rows(&store, &task.id);
    assert_eq!(
        store.handle(&purge(&task)).expect_err("running task").code,
        "delete_active"
    );
    assert_eq!(task_rows(&store, &task.id), before);
    assert!(artifacts.exists());
}

#[test]
fn purge_keeps_the_task_when_its_artifacts_cannot_move() {
    let (_root, mut store, task) = deletable_task();
    let artifacts = record_history(&store, &task);
    let before = task_rows(&store, &task.id);
    let Some(_locked) = Locked::new(store.root.join("artifacts")) else {
        return;
    };
    let fault = store
        .handle(&purge(&task))
        .expect_err("artifacts cannot move");
    assert_eq!(fault.code, "purge_files");
    assert!(fault.message.contains(&artifacts.display().to_string()));
    assert_eq!(task_rows(&store, &task.id), before);
    assert!(artifacts.exists());
}

#[test]
fn a_failed_commit_puts_purged_artifacts_back() {
    let (_root, mut store, task) = deletable_task();
    let artifacts = record_history(&store, &task);
    let before = task_rows(&store, &task.id);
    store
        .connection
        .execute_batch("CREATE TRIGGER fail_receipt BEFORE INSERT ON requests BEGIN SELECT RAISE(ABORT,'injected receipt failure'); END;")
        .expect("inject failure");
    assert!(store.handle(&purge(&task)).is_err());
    assert_eq!(task_rows(&store, &task.id), before);
    assert!(
        artifacts
            .join(format!("executions/{}-run/stdout.log", task.id))
            .exists()
    );
    let leftovers = fs::read_dir(store.root.join("artifacts"))
        .expect("artifacts")
        .filter(|entry| {
            entry
                .as_ref()
                .is_ok_and(|entry| entry.file_name().to_string_lossy().starts_with(".purged-"))
        })
        .count();
    assert_eq!(leftovers, 0);
}

fn tombstones(store: &Store) -> usize {
    fs::read_dir(store.root.join("artifacts"))
        .expect("artifacts")
        .filter(|entry| {
            entry
                .as_ref()
                .is_ok_and(|entry| entry.file_name().to_string_lossy().starts_with(".purged-"))
        })
        .count()
}

#[test]
fn a_purge_that_fails_at_commit_puts_artifacts_back_and_saves_no_receipt() {
    let (_root, mut store, task) = deletable_task();
    let artifacts = record_history(&store, &task);
    let before = task_rows(&store, &task.id);
    let receipts = count(&store, "requests");
    // Every statement passes; the deferred foreign key fails only when COMMIT checks it.
    store
        .connection
        .execute_batch(
            "CREATE TABLE commit_parent(id INTEGER PRIMARY KEY);
             CREATE TABLE commit_child(
                 parent INTEGER REFERENCES commit_parent(id) DEFERRABLE INITIALLY DEFERRED);
             CREATE TRIGGER fail_at_commit AFTER INSERT ON requests
             BEGIN INSERT INTO commit_child(parent) VALUES(1); END;",
        )
        .expect("inject commit failure");
    let fault = store.handle(&purge(&task)).expect_err("commit must fail");
    assert_eq!(fault.code, "storage_error");
    assert_eq!(fault.message, "FOREIGN KEY constraint failed");
    assert_eq!(task_rows(&store, &task.id), before);
    assert!(
        artifacts
            .join(format!("executions/{}-run/stdout.log", task.id))
            .exists()
    );
    assert_eq!(tombstones(&store), 0);
    assert_eq!(count(&store, "requests"), receipts);
    assert_eq!(
        store
            .connection
            .query_row(
                "SELECT count(*) FROM requests WHERE request_id='purge'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .expect("purge receipt"),
        0
    );
}

#[test]
fn purge_succeeds_when_removal_fails_and_startup_removes_the_tombstone() {
    let (root, mut store, task) = deletable_task();
    let artifacts = record_history(&store, &task);
    let tombstones = |root: &std::path::Path| -> Vec<PathBuf> {
        fs::read_dir(root.join("artifacts"))
            .expect("artifacts")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(".purged-"))
            })
            .collect()
    };
    let Some(locked) = Locked::new(artifacts.join("executions")) else {
        return;
    };
    assert!(matches!(
        store.handle(&purge(&task)).expect("committed purge"),
        ResponseBody::Deleted { .. }
    ));
    assert_eq!(task_rows(&store, &task.id), vec![]);
    assert!(!artifacts.exists());
    let [tombstone] = tombstones(root.path()).try_into().expect("one tombstone");
    drop(Locked(tombstone.join("executions")));
    drop(locked);
    drop(store);
    Store::open(&root.path().join("db")).expect("reopen");
    assert_eq!(tombstones(root.path()), Vec::<PathBuf>::new());
}

#[test]
fn startup_restores_the_tombstone_of_a_task_that_still_exists() {
    let (root, store, task) = deletable_task();
    let artifacts = record_history(&store, &task);
    let log = format!("executions/{}-run/stdout.log", task.id);
    let tombstone =
        root.path()
            .join("artifacts")
            .join(format!(".purged-{}-{}", task.id, uuid::Uuid::new_v4()));
    fs::rename(&artifacts, &tombstone).expect("tombstone");
    drop(store);

    let store = Store::open(&root.path().join("db")).expect("reopen");
    assert!(!tombstone.exists());
    assert_eq!(
        fs::read_to_string(artifacts.join(&log)).expect("restored log"),
        "private output"
    );

    fs::create_dir(&tombstone).expect("second copy");
    drop(store);
    Store::open(&root.path().join("db")).expect("reopen again");
    assert!(tombstone.exists() && artifacts.join(&log).exists());
}
