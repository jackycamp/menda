use super::super::*;
use crate::core::checkout::Choice;
use crate::core::execution::{Execution, Phase, Spec};
use std::fs;
use std::path::PathBuf;

fn request(id: &str, operation: Operation) -> Request {
    Request {
        version: crate::ipc::VERSION,
        request_id: id.into(),
        operation,
    }
}
fn fixture() -> (tempfile::TempDir, Store, Todo) {
    let root = tempfile::tempdir().expect("isolated application and repository");
    let repo = root.path().join("repo");
    fs::create_dir(&repo).expect("repo");
    for args in [
        vec!["init", "--quiet", "--initial-branch=main"],
        vec![
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "base",
        ],
    ] {
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .status()
                .expect("Git fixture")
                .success()
        );
    }
    fs::write(repo.join("user.txt"), b"original dirty bytes").expect("dirty content");
    let mut store = Store::open(&root.path().join("db")).expect("database");
    let ResponseBody::Mutation { change, .. } = store
        .handle(&request(
            "save",
            Operation::CreateTodo {
                draft: TodoDraft {
                    repo_path: repo.to_string_lossy().into_owned(),
                    base_branch: None,
                    title: "Delete task".into(),
                    objective: "Keep source".into(),
                    acceptance: "Dirty bytes preserved".into(),
                },
            },
        ))
        .expect("save")
    else {
        panic!("saved task")
    };
    (root, store, change.todo)
}
fn prepare(store: &mut Store, task: &Todo) -> Todo {
    let repo = store.root.join("repo");
    let observed =
        crate::checkout::inspect(repo.to_str().expect("fixture path")).expect("workspace identity");
    let baseline_dir = store.root.join("legacy-baseline");
    fs::create_dir(&baseline_dir).expect("retained baseline");
    let checkout = crate::core::checkout::Checkout {
        owner: task.id.clone(),
        token: "legacy-token".into(),
        repository: observed.repository,
        workspace: observed.workspace,
        git_directory: observed.git_directory,
        original_branch: observed.branch.clone(),
        branch: observed.branch,
        starting_commit: observed.commit,
        choice: Choice::Current,
        effective: task.planned.clone().expect("legacy settings"),
        baseline: crate::core::checkout::Baseline {
            directory: baseline_dir,
            initial_changes: crate::core::checkout::InitialChanges {
                staged: false,
                unstaged: false,
                untracked: 1,
            },
            hash_algorithm: "test fixture".into(),
        },
        state: crate::core::checkout::State::Ready,
        preparation_completed_at: Some(1),
    };
    store
        .connection
        .execute(
            "UPDATE tasks SET status='blocked',checkout=?1 WHERE id=?2",
            params![
                serde_json::to_string(&checkout).expect("legacy checkout"),
                task.id
            ],
        )
        .expect("save legacy checkout");
    store.connection.execute(
        "INSERT INTO workspace_reservations(workstream_id,repository,branch,path,token) VALUES(?1,?2,?3,?4,?5)",
        params![task.id, serde_json::to_string(&checkout.repository).expect("legacy repository"), checkout.branch, checkout.workspace.path.to_str(), checkout.token],
    ).expect("legacy reservation");
    todo(&store.connection, &task.id).expect("legacy task")
}
fn delete(task: &Todo) -> Request {
    request(
        "delete",
        Operation::DeleteTodo {
            id: task.id.clone(),
            expected_revision: task.revision,
        },
    )
}
fn count(store: &Store, table: &str) -> i64 {
    store
        .connection
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .expect("count")
}
fn execution(task: &Todo, id: &str, phase: Phase, root: PathBuf) -> Execution {
    Execution {
        id: id.into(),
        workstream_id: task.id.clone(),
        launch_token: format!("token-{id}"),
        fixture: true,
        kind: Default::default(),
        parent_execution_id: None,
        scenario: None,
        lead: None,
        spec: Spec {
            executable: "/never-spawn".into(),
            arguments: vec![],
            directory: root.clone(),
            prompt: String::new(),
            timeout_seconds: 1,
            output_limit: 1024,
            artifacts: root.join("artifacts"),
            permission: "test record only".into(),
        },
        phase,
        process: None,
        cancellation_requested: false,
        intended_at: 1,
        finished_at: Some(2),
    }
}
fn insert_execution(store: &Store, execution: &Execution, active: bool) {
    store
        .connection
        .execute(
            "INSERT INTO executions(id,workstream_id,record,active) VALUES(?1,?2,?3,?4)",
            params![
                execution.id,
                execution.workstream_id,
                serde_json::to_string(execution).expect("execution"),
                active
            ],
        )
        .expect("retained execution");
}
fn finished() -> Phase {
    Phase::Finished {
        success: true,
        stopped: true,
        reason: "Confirmed stopped".into(),
        exit_code: Some(0),
    }
}

#[test]
fn prepared_blocked_deletion_is_one_action_and_keeps_dirty_files_branch_and_audit() {
    let (root, mut store, task) = fixture();
    let task = prepare(&mut store, &task);
    assert_eq!(task.status, TodoStatus::Blocked);
    let checkout = task.checkout.as_ref().expect("checkout");
    let branch = checkout.branch.clone();
    let command = delete(&task);
    let deleted = store
        .handle(&command)
        .expect("delete prepared blocked directly");
    assert!(matches!(deleted, ResponseBody::Deleted { .. }));
    assert_eq!(count(&store, "workspace_reservations"), 0);
    assert_eq!(
        fs::read(root.path().join("repo/user.txt")).expect("source retained"),
        b"original dirty bytes"
    );
    assert_eq!(
        crate::checkout::inspect(checkout.workspace.path.to_str().expect("path"))
            .expect("untouched checkout")
            .branch,
        branch
    );
    assert!(checkout.baseline.directory.exists());
    assert_eq!(count(&store, "tasks"), 1);
    assert_eq!(count(&store, "projects"), 1);
    assert_eq!(store.handle(&command).expect("dedup"), deleted);
    drop(store);
    let mut store = Store::open(&root.path().join("db")).expect("reopen");
    assert_eq!(store.handle(&command).expect("durable dedup"), deleted);
    assert!(todo(&store.connection, &task.id).is_err());
}

#[test]
fn all_execution_history_must_prove_stopped_even_when_inactive_and_latest_is_safe() {
    for phase in [
        Phase::LaunchIntended,
        Phase::Running,
        Phase::Cancelling,
        Phase::Interrupted {
            reason: "restart".into(),
            stopped: false,
        },
        Phase::Finished {
            stopped: false,
            success: false,
            reason: "uncertain descendants".into(),
            exit_code: None,
        },
    ] {
        let (root, mut store, task) = fixture();
        let task = prepare(&mut store, &task);
        insert_execution(
            &store,
            &execution(&task, "old-uncertain", phase, root.path().into()),
            false,
        );
        insert_execution(
            &store,
            &execution(&task, "latest-safe", finished(), root.path().into()),
            false,
        );
        assert!(store.handle(&delete(&task)).is_err());
        assert!(todo(&store.connection, &task.id).is_ok());
        assert_eq!(count(&store, "workspace_reservations"), 1);
    }
    let (_root, mut store, task) = fixture();
    store
        .connection
        .execute(
            "INSERT INTO executions(id,workstream_id,record,active) VALUES('malformed',?1,'{}',0)",
            [&task.id],
        )
        .expect("malformed inactive record");
    assert!(store.handle(&delete(&task)).is_err());
}

#[test]
fn stopped_tasks_keep_execution_artifacts_and_leave_retired_review_rows_intact() {
    for status in ["blocked", "needs_review", "completed", "cancelled"] {
        let (root, mut store, task) = fixture();
        let mut task = prepare(&mut store, &task);
        store
            .connection
            .execute(
                "UPDATE tasks SET status=?1 WHERE id=?2",
                params![status, task.id],
            )
            .expect("stopped state");
        task = todo(&store.connection, &task.id).expect("task");
        let execution = execution(&task, "stopped", finished(), root.path().into());
        fs::create_dir_all(&execution.spec.artifacts).expect("artifacts");
        fs::write(
            execution.spec.artifacts.join("stdout.log"),
            "retained output",
        )
        .expect("log");
        insert_execution(&store, &execution, false);
        store.connection.execute("INSERT INTO review_snapshots(id,workstream_id,record,state,created_at) VALUES('pending',?1,'{}','pending',1)",[&task.id]).expect("pending approval");
        store.handle(&delete(&task)).expect("stopped task deletion");
        assert_eq!(count(&store, "executions"), 1);
        assert_eq!(
            fs::read_to_string(execution.spec.artifacts.join("stdout.log")).expect("retained log"),
            "retained output"
        );
        assert_eq!(count(&store, "workspace_reservations"), 0);
        assert_eq!(count(&store, "approval_decisions"), 0);
        assert_eq!(
            store
                .connection
                .query_row("SELECT state FROM review_snapshots", [], |r| r
                    .get::<_, String>(0))
                .expect("decision"),
            "pending"
        );
    }
}

#[test]
fn event_and_receipt_failures_roll_back_tombstone_and_reservation() {
    for table in ["events", "requests"] {
        let (_root, mut store, task) = fixture();
        let task = prepare(&mut store, &task);
        let before = count(&store, "events");
        store.connection.execute_batch(&format!("CREATE TRIGGER fail_delete BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT,'injected deletion failure'); END;")).expect("failure");
        assert!(store.handle(&delete(&task)).is_err());
        assert!(todo(&store.connection, &task.id).is_ok());
        assert_eq!(count(&store, "workspace_reservations"), 1);
        assert_eq!(count(&store, "events"), before);
        store
            .connection
            .execute_batch("DROP TRIGGER fail_delete")
            .expect("remove fault");
        store
            .handle(&delete(&task))
            .expect("failed request did not reserve ID");
    }
}

#[test]
fn incomplete_preparation_and_mismatched_owner_are_never_released() {
    for variant in 0..4 {
        let (_root, mut store, task) = fixture();
        let mut task = prepare(&mut store, &task);
        let checkout = task.checkout.as_mut().expect("checkout");
        match variant {
            0 => checkout.preparation_completed_at = None,
            1 => checkout.owner = "another-owner".into(),
            2 => checkout.state = crate::core::checkout::State::Intent,
            _ => checkout.token = "wrong-token".into(),
        }
        store
            .connection
            .execute(
                "UPDATE tasks SET checkout=?1 WHERE id=?2",
                params![
                    serde_json::to_string(&task.checkout).expect("checkout"),
                    task.id
                ],
            )
            .expect("uncertain saved state");
        assert!(store.handle(&delete(&task)).is_err());
        assert_eq!(count(&store, "workspace_reservations"), 1);
    }
}

#[test]
fn retired_workflow_data_stays_inert_and_does_not_block_a_new_run() {
    let (root, store, task) = fixture();
    let workflow = r#"{"phase":{"state":"running"},"retired":"opaque metadata"}"#;
    store
        .connection
        .execute(
            "UPDATE tasks SET status='running',workflow=?1,production=?2 WHERE id=?3",
            params![workflow, r#"{"retired":"opaque role data"}"#, task.id],
        )
        .expect("old workflow");
    store.connection.execute(
        "INSERT INTO attempts(id,workstream_id,step,pass,attempt_number,session_id,started_at,artifact_path) VALUES('old-attempt',?1,?2,1,1,'legacy-lead',1,'legacy-artifact')",
        params![task.id, r#""plan""#],
    ).expect("old attempt");
    let artifact = root.path().join("legacy-artifact");
    fs::write(&artifact, b"old exchange").expect("old artifact");
    let before = count(&store, "events");
    drop(store);

    let mut store = Store::open(&root.path().join("db")).expect("reopen with retired data");
    assert_eq!(
        count(&store, "events"),
        before,
        "startup must not archive the workflow"
    );
    let saved = todo(&store.connection, &task.id).expect("task remains readable");
    assert_eq!(saved.status, TodoStatus::Running, "keep the saved status");
    assert_eq!(
        store
            .handle(&delete(&saved))
            .expect_err("unproven attempt")
            .code,
        "delete_active"
    );
    store.config.codex.command = "/bin/sh".into();
    store
        .handle(&request(
            "new-run",
            Operation::Run {
                id: task.id.clone(),
                expected_revision: saved.revision,
                prompt: "A new run is independent of the retired workflow".into(),
            },
        ))
        .expect("accept a new intent");
    let actual: (String, String) = store
        .connection
        .query_row(
            "SELECT workflow,production FROM tasks WHERE id=?1",
            [&task.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("retained task record");
    assert_eq!(actual.0, workflow);
    assert_eq!(actual.1, r#"{"retired":"opaque role data"}"#);
    let attempt: (Option<i64>, Option<String>) = store
        .connection
        .query_row(
            "SELECT finished_at,result FROM attempts WHERE id='old-attempt'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("saved attempt");
    assert_eq!(attempt, (None, None));
    assert_eq!(
        fs::read(&artifact).expect("retained artifact"),
        b"old exchange"
    );
}

#[test]
fn an_opaque_retired_workflow_cannot_release_a_task_or_checkout_reservation() {
    for (checkout, workflow) in [
        (false, r#"{"opaque":"saved workflow"}"#),
        (
            true,
            r#"{"phase":{"state":"unknown"},"simulated":"unknown"}"#,
        ),
    ] {
        let (_root, mut store, task) = fixture();
        let task = if checkout {
            prepare(&mut store, &task)
        } else {
            task
        };
        store
            .connection
            .execute(
                "UPDATE tasks SET workflow=?1 WHERE id=?2",
                params![workflow, task.id],
            )
            .expect("save an opaque retired workflow");
        assert_eq!(count(&store, "attempts"), 0);
        let events = count(&store, "events");
        assert_eq!(
            store
                .handle(&delete(&task))
                .expect_err("unproven stop")
                .code,
            "delete_uncertain",
        );
        let retained: (String, Option<i64>) = store
            .connection
            .query_row(
                "SELECT workflow,deleted_at FROM tasks WHERE id=?1",
                [&task.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("retained task row");
        assert_eq!(retained, (workflow.to_owned(), None));
        assert_eq!(count(&store, "workspace_reservations"), i64::from(checkout));
        assert_eq!(count(&store, "events"), events);
    }
}

fn purge(task: &Todo) -> Request {
    request(
        "purge",
        Operation::PurgeTodo {
            id: task.id.clone(),
            expected_revision: task.revision,
        },
    )
}
type Rows = Vec<Vec<rusqlite::types::Value>>;
/// Every table column that refers to a task, read from the schema.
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
/// Saved rows of a task in each table, without empty tables.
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
/// Saves one stopped run with every kind of record that refers to a task.
fn record_history(store: &Store, task: &Todo) -> PathBuf {
    let artifacts = store.root.join("artifacts").join(&task.id);
    let run_id = format!("{}-run", task.id);
    let mut run = execution(task, &run_id, finished(), store.root.clone());
    run.spec.artifacts = artifacts.join("executions").join(&run_id);
    fs::create_dir_all(&run.spec.artifacts).expect("artifacts");
    fs::write(run.spec.artifacts.join("stdout.log"), "private output").expect("log");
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
fn other_task(store: &mut Store, root: &std::path::Path) -> Todo {
    let ResponseBody::Mutation { change, .. } = store
        .handle(&request(
            "save-other",
            Operation::CreateTodo {
                draft: TodoDraft {
                    repo_path: root.join("repo").to_string_lossy().into_owned(),
                    base_branch: None,
                    title: "Keep task".into(),
                    objective: "Stay on the map".into(),
                    acceptance: "Still readable".into(),
                },
            },
        ))
        .expect("save another task")
    else {
        panic!("saved task")
    };
    change.todo
}
/// Restores a directory's permissions when a test ends, even after a failed assertion.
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
    let (_root, mut store, task) = fixture();
    let task = prepare(&mut store, &task);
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
    before.retain(|(table, _)| table != "workspace_reservations");
    assert_eq!(after, before, "only the reservation is released");
    assert_eq!(placement_events(&store, &task.id), 1);
    assert!(
        artifacts
            .join(format!("executions/{}-run/stdout.log", task.id))
            .exists()
    );
}

#[test]
fn purge_removes_every_task_record_and_artifact_but_keeps_source_and_other_tasks() {
    let (root, mut store, task) = fixture();
    let other = other_task(&mut store, root.path());
    let other_artifacts = record_history(&store, &other);
    let other_rows = task_rows(&store, &other.id);
    let task = prepare(&mut store, &task);
    let checkout = task.checkout.clone().expect("checkout");
    let artifacts = record_history(&store, &task);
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
        serde_json::from_str::<crate::ipc::protocol::EventPayload>(&payload).expect("payload"),
        crate::ipc::protocol::EventPayload::Deleted {
            deleted_todo_id: task.id.clone()
        }
    );

    assert_eq!(
        fs::read(root.path().join("repo/user.txt")).expect("source retained"),
        b"original dirty bytes"
    );
    assert_eq!(
        crate::checkout::inspect(checkout.workspace.path.to_str().expect("path"))
            .expect("untouched checkout")
            .branch,
        checkout.branch,
        "the worktree and branch stay"
    );
    assert!(
        std::process::Command::new("git")
            .arg("-C")
            .arg(&checkout.workspace.path)
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("refs/heads/{}", checkout.branch))
            .status()
            .expect("run Git")
            .success(),
        "the branch ref stays"
    );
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
fn purge_refuses_a_running_task_and_keeps_its_records_and_artifacts() {
    let (_root, mut store, task) = fixture();
    let task = prepare(&mut store, &task);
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
    let (_root, mut store, task) = fixture();
    let task = prepare(&mut store, &task);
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
    let (_root, mut store, task) = fixture();
    let task = prepare(&mut store, &task);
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

#[test]
fn purge_succeeds_when_removal_fails_and_startup_removes_the_tombstone() {
    let (root, mut store, task) = fixture();
    let task = prepare(&mut store, &task);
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
    // The locked directory moved into the tombstone, so unlock it there.
    drop(Locked(tombstone.join("executions")));
    drop(locked);
    drop(store);
    Store::open(&root.path().join("db")).expect("reopen");
    assert_eq!(tombstones(root.path()), Vec::<PathBuf>::new());
}

#[test]
fn startup_restores_the_tombstone_of_a_task_that_still_exists() {
    let (root, mut store, task) = fixture();
    let task = prepare(&mut store, &task);
    let artifacts = record_history(&store, &task);
    let log = format!("executions/{}-run/stdout.log", task.id);
    // A crash between the rename and the commit leaves this state.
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

    // When both copies exist, the sweep keeps the tombstone for inspection.
    fs::create_dir(&tombstone).expect("second copy");
    drop(store);
    Store::open(&root.path().join("db")).expect("reopen again");
    assert!(tombstone.exists() && artifacts.join(&log).exists());
}
