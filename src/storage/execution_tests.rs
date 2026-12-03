//! Restart fencing for runs that earlier daemon versions recorded and left active.
use super::*;
use crate::core::execution::Phase;
use std::fs;
use std::process::Command;

fn request(id: &str, operation: Operation) -> Request {
    Request {
        version: crate::ipc::VERSION,
        request_id: id.into(),
        operation,
    }
}

fn fixture() -> (tempfile::TempDir, Store, Todo) {
    let root = tempfile::tempdir().expect("isolated data");
    let repo = root.path().join("repo");
    fs::create_dir(&repo).expect("repo");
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
            "--allow-empty",
            "--quiet",
            "-m",
            "fixture",
        ],
    ] {
        assert!(
            Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .status()
                .expect("fixture Git")
                .success()
        );
    }
    let mut store = Store::open(&root.path().join("menda.db")).expect("fixture database");
    let response = store
        .handle(&request(
            "create",
            Operation::CreateTodo {
                draft: TodoDraft {
                    repo_path: repo.to_string_lossy().into_owned(),
                    base_branch: None,
                    title: "Fixture".into(),
                    objective: "Write fixture".into(),
                    acceptance: String::new(),
                },
            },
        ))
        .expect("create");
    let ResponseBody::Mutation { change, .. } = response else {
        panic!("mutation")
    };
    (root, store, change.todo)
}

/// Save an active run in the shape that the retired run engine wrote.
fn legacy_run(store: &Store, task: &Todo, lead: bool, phase: &str, pid: Option<u32>) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let repo: String = store
        .connection
        .query_row(
            "SELECT repo_path FROM projects WHERE id=?1",
            [&task.project_id],
            |row| row.get(0),
        )
        .expect("project repository");
    let workspace = crate::worktrees::identity(std::path::Path::new(&repo)).expect("workspace");
    let mut record = serde_json::json!({
        "id": id, "workstream_id": task.id, "launch_token": "legacy-token",
        "fixture": !lead, "scenario": if lead { serde_json::Value::Null } else { "happy".into() },
        "spec": {"executable": "/retired/provider", "arguments": ["exec"], "directory": repo,
            "prompt": "Retired prompt", "timeout_seconds": 1800, "output_limit": 1,
            "artifacts": "/retired/artifacts", "permission": "retired"},
        "phase": {"phase": phase},
        "process": pid.map(|pid| serde_json::json!({
            "pid": pid, "group": pid, "start_observation": "retired runner"
        })),
        "cancellation_requested": false, "intended_at": 1, "finished_at": null,
    });
    if lead {
        record["lead"] =
            serde_json::json!({"provider": "codex", "workspace": workspace, "session_id": null});
    }
    store
        .connection
        .execute(
            "INSERT INTO executions(id,workstream_id,record,active) VALUES(?1,?2,?3,1)",
            params![id, task.id, record.to_string()],
        )
        .expect("legacy run");
    id
}

fn saved(store: &Store, id: &str) -> (serde_json::Value, bool) {
    let (record, active): (String, bool) = store
        .connection
        .query_row(
            "SELECT record,active FROM executions WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("saved execution");
    (serde_json::from_str(&record).expect("saved JSON"), active)
}

#[test]
fn restart_fences_a_running_legacy_run_without_signalling_its_recorded_process() {
    let (root, store, task) = fixture();
    let mut unrelated = Command::new("/bin/sleep")
        .arg("20")
        .spawn()
        .expect("unrelated disposable child");
    let id = legacy_run(&store, &task, true, "running", Some(unrelated.id()));
    drop(store);
    let reopened = Store::open(&root.path().join("menda.db")).expect("restart");
    let (record, active) = saved(&reopened, &id);
    assert_eq!(record["phase"]["phase"], "interrupted");
    assert_eq!(record["phase"]["stopped"], false);
    assert!(!active, "a fenced lead run leaves the active slot");
    let recovered = todo(&reopened.connection, &task.id).expect("task");
    assert_eq!(
        recovered.status,
        TodoStatus::Todo,
        "run state is not task status"
    );
    assert_eq!(
        recovered.sessions[0].attention,
        crate::core::execution::Attention::Failed
    );
    assert!(
        unrelated.try_wait().expect("unrelated state").is_none(),
        "integer PID metadata must not authorize startup signals"
    );
    unrelated.kill().expect("stop own fixture child");
    unrelated.wait().expect("reap own child");
}

#[test]
fn restart_fences_an_unlaunched_legacy_fixture_and_blocks_its_task() {
    let (root, store, task) = fixture();
    let id = legacy_run(&store, &task, false, "launch_intended", None);
    drop(store);
    let reopened = Store::open(&root.path().join("menda.db")).expect("restart");
    let recovered = todo(&reopened.connection, &task.id).expect("blocked");
    assert_eq!(recovered.status, TodoStatus::Blocked);
    let execution = recovered.execution.expect("fixture intent");
    assert!(execution.process.is_none());
    assert!(matches!(
        execution.phase,
        Phase::Interrupted { stopped: false, .. }
    ));
    assert!(
        saved(&reopened, &id).1,
        "the uncertain fixture keeps its slot"
    );
}

#[test]
fn restart_updates_the_process_fence_without_erasing_retired_data() {
    let (root, store, task) = fixture();
    let id = legacy_run(&store, &task, false, "running", None);
    store.connection.execute(
        r#"UPDATE executions SET record=json_set(record,'$.contract',json('{"provider":"retired"}'),
            '$.native_result',json('{"old":"opaque result"}')) WHERE id=?1"#,
        [&id],
    ).expect("write retired data");
    drop(store);

    let reopened = Store::open(&root.path().join("menda.db")).expect("restart with retired data");
    let (json, active) = saved(&reopened, &id);
    assert_eq!(json["phase"]["phase"], "interrupted");
    assert!(active, "the uncertain fixture keeps its slot");
    assert_eq!(json["contract"], serde_json::json!({"provider":"retired"}));
    assert_eq!(json["scenario"], "happy");
    assert_eq!(
        json["native_result"],
        serde_json::json!({"old":"opaque result"})
    );
}

#[test]
fn a_data_directory_from_the_retired_fixture_mode_is_refused() {
    let (root, store, _task) = fixture();
    store
        .connection
        .execute(
            "UPDATE metadata SET value='\"fixture_execution\"' WHERE key='execution_mode'",
            [],
        )
        .expect("retired fixture mode");
    drop(store);
    let Err(error) = Store::open(&root.path().join("menda.db")) else {
        panic!("a fixture-mode data directory opened");
    };
    assert!(error.to_string().contains("--fixture-execution"), "{error}");
}
