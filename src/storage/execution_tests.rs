use super::*;
use crate::core::execution::{FixtureScenario, Phase, ProcessIdentity, Update};
use crate::core::models::ExecutionMode;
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
    let mut store = Store::open_with_mode(
        &root.path().join("menda.db"),
        ExecutionMode::FixtureExecution,
    )
    .expect("fixture database");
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
    let response = store
        .handle(&request(
            "start",
            Operation::StartFixture {
                id: change.todo.id,
                expected_revision: 1,
                scenario: FixtureScenario::Happy,
            },
        ))
        .expect("start");
    let ResponseBody::Mutation { change, .. } = response else {
        panic!("mutation")
    };
    (root, store, change.todo)
}
#[test]
fn cancellation_before_claim_is_finalized_without_spawn_and_overrides_late_success() {
    let (_root, mut store, task) = fixture();
    let id = task.execution.as_ref().expect("execution").id.clone();
    let cancel = request(
        "cancel",
        Operation::Cancel {
            id: task.id.clone(),
            expected_revision: task.revision,
        },
    );
    let first = store.handle(&cancel).expect("persist cancellation");
    assert_eq!(store.handle(&cancel).expect("dedup"), first);
    let claimed = store
        .execution_job(None, Update::Inspect)
        .expect("claim cancellation")
        .expect("cancelled unspawned invocation must remain eligible for stop processing");
    assert!(claimed.cancellation_requested);
    assert!(claimed.process.is_none());
    assert!(matches!(claimed.phase, Phase::Cancelling));
    let stopped = crate::runner::run(
        claimed.clone(),
        std::path::Path::new("/unused"),
        std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0)),
        |update| {
            assert!(
                matches!(update, Update::Inspect),
                "cancellation before claim must never reach spawn metadata"
            );
            Ok(claimed.clone())
        },
    );
    assert!(stopped.stopped);
    assert!(!stopped.success);
    assert!(
        !claimed.spec.directory.join("fixture-output.txt").exists(),
        "no fixture subprocess may run before cancellation finalizes"
    );

    // A spawn that raced the cancellation transaction still records ownership and stays Cancelling.
    let spawned = store
        .execution_job(
            Some(&id),
            Update::Started(ProcessIdentity {
                pid: std::process::id(),
                group: std::process::id(),
                start_observation: "fixture metadata only; no signal".into(),
            }),
        )
        .expect("racing spawn")
        .expect("execution");
    assert!(spawned.cancellation_requested);
    assert!(matches!(spawned.phase, Phase::Cancelling));
    let finished = store
        .execution_job(
            Some(&id),
            Update::Finished {
                success: true,
                stopped: true,
                reason: "plausible late success".into(),
                exit_code: Some(0),
            },
        )
        .expect("finalize")
        .expect("execution");
    assert!(matches!(
        finished.phase,
        Phase::Finished { success: false, .. }
    ));
    assert_eq!(
        todo(&store.connection, &task.id).expect("cancelled").status,
        TodoStatus::Cancelled
    );
    assert_eq!(
        store
            .connection
            .query_row("SELECT count(*) FROM workspace_reservations", [], |r| r
                .get::<_, i64>(0))
            .expect("reservations"),
        0
    );
}
#[test]
fn restart_with_launch_intent_never_dispatches_and_does_not_signal_unrelated_pid() {
    let (root, mut store, task) = fixture();
    let id = task.execution.as_ref().expect("execution").id.clone();
    let mut unrelated = Command::new("/bin/sleep")
        .arg("20")
        .spawn()
        .expect("unrelated disposable child");
    store
        .execution_job(
            Some(&id),
            Update::Started(ProcessIdentity {
                pid: unrelated.id(),
                group: unrelated.id(),
                start_observation: "deliberately mismatched identity".into(),
            }),
        )
        .expect("persist uncertain metadata");
    drop(store);
    let mut reopened = Store::open_with_mode(
        &root.path().join("menda.db"),
        ExecutionMode::FixtureExecution,
    )
    .expect("restart");
    let recovered = todo(&reopened.connection, &task.id).expect("blocked");
    assert_eq!(recovered.status, TodoStatus::Blocked);
    assert!(matches!(
        recovered.execution.expect("execution").phase,
        Phase::Interrupted { .. }
    ));
    assert!(
        reopened
            .execution_job(None, Update::Inspect)
            .expect("no claim")
            .is_none()
    );
    assert!(
        unrelated.try_wait().expect("unrelated state").is_none(),
        "integer PID metadata must not authorize startup signals"
    );
    unrelated.kill().expect("stop own fixture child");
    unrelated.wait().expect("reap own child");
}

#[test]
fn crash_after_spawn_before_pid_persistence_fences_the_intent_without_touching_survivor() {
    use std::os::unix::process::CommandExt;
    let (root, store, task) = fixture();
    // The database still has only LaunchIntended when this real disposable child starts.
    let mut child = Command::new("/bin/sleep")
        .arg("20")
        .process_group(0)
        .spawn()
        .expect("unrecorded owned fixture child");
    drop(store);
    let mut reopened = Store::open_with_mode(
        &root.path().join("menda.db"),
        ExecutionMode::FixtureExecution,
    )
    .expect("restart after spawn boundary");
    let recovered = todo(&reopened.connection, &task.id).expect("blocked");
    let execution = recovered.execution.expect("intent");
    assert!(execution.process.is_none());
    assert!(matches!(execution.phase, Phase::Interrupted { .. }));
    assert!(
        reopened
            .execution_job(None, Update::Inspect)
            .expect("fenced")
            .is_none()
    );
    assert!(child.try_wait().expect("survivor").is_none());
    child.kill().expect("stop child owned by test");
    child.wait().expect("reap test child");
}

#[test]
fn restart_updates_the_process_fence_without_erasing_retired_data() {
    let (root, store, task) = fixture();
    let id = &task.execution.as_ref().expect("execution").id;
    store.connection.execute(
        r#"UPDATE executions SET record=json_set(record,'$.contract',json('{"provider":"retired"}'),
            '$.native_result',json('{"old":"opaque result"}')) WHERE id=?1"#,
        [id],
    ).expect("write retired data");
    drop(store);

    let reopened = Store::open_with_mode(
        &root.path().join("menda.db"),
        ExecutionMode::FixtureExecution,
    )
    .expect("restart with retired data");
    let record: (String, bool) = reopened
        .connection
        .query_row(
            "SELECT record,active FROM executions WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("recover saved execution");
    let json: serde_json::Value = serde_json::from_str(&record.0).expect("saved JSON");
    assert_eq!(json["phase"]["phase"], "interrupted");
    assert!(record.1, "the uncertain fixture keeps its slot");
    assert_eq!(json["contract"], serde_json::json!({"provider":"retired"}));
    assert_eq!(
        json["native_result"],
        serde_json::json!({"old":"opaque result"})
    );
}
