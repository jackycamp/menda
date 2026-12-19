use std::fs;
use std::process::Command;

use rusqlite::params;

use super::store::{Store, created_task, draft, request};
use crate::core::exec::{Attention, Phase};
use crate::core::task::report::{Report, Status};
use crate::core::task::{ManualStatus, TaskStatus};
use crate::db::session;
use crate::db::task::todo;
use crate::ipc::{Operation, ResponseBody, Task, TaskDraft};

fn fixture() -> (tempfile::TempDir, Store, Task) {
    let root = tempfile::tempdir().expect("isolated data");
    let draft = TaskDraft {
        title: "Fixture".into(),
        objective: "Write fixture".into(),
        acceptance: String::new(),
        ..draft(root.path())
    };
    let mut store = Store::open(&root.path().join("menda.db")).expect("fixture database");
    let task = created_task(&mut store, "create", draft);
    (root, store, task)
}

// Save an active run in the shape that the retired run engine wrote.
fn legacy_run(store: &Store, task: &Task, lead: bool, phase: &str, pid: Option<u32>) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let repo: String = store
        .connection
        .query_row(
            "SELECT repo_path FROM projects WHERE id=?1",
            [&task.project_id],
            |row| row.get(0),
        )
        .expect("project repository");
    let workspace =
        crate::core::exec::WorkspaceIdentity::read(std::path::Path::new(&repo)).expect("workspace");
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
fn an_interactive_session_does_not_write_retired_runner_fields() {
    let (_root, mut store, task) = fixture();
    let ResponseBody::InteractiveLaunch { execution_id, .. } = store
        .handle(&request(
            "start",
            Operation::StartInteractive {
                parent_execution_id: None,
                owner_pid: std::process::id(),
                id: task.id,
                provider: crate::core::agent::Provider::Codex,
            },
        ))
        .expect("start interactive session")
    else {
        panic!("expected an interactive launch");
    };
    for (id, operation) in [
        (
            "started",
            Operation::InteractiveStarted {
                execution_id: execution_id.clone(),
                pid: std::process::id(),
            },
        ),
        (
            "exited",
            Operation::InteractiveExited {
                execution_id: execution_id.clone(),
                exit_code: Some(0),
            },
        ),
    ] {
        store.handle(&request(id, operation)).expect(id);
        let (record, active) = saved(&store, &execution_id);
        for name in ["launch_token", "fixture", "cancellation_requested"] {
            assert!(record.get(name).is_none(), "{name} was saved");
        }
        for name in [
            "arguments",
            "prompt",
            "timeout_seconds",
            "output_limit",
            "artifacts",
            "permission",
        ] {
            assert!(record["spec"].get(name).is_none(), "{name} was saved");
        }
        assert_eq!(active, id == "started");
        assert!(record["spec"]["executable"].is_string());
        assert!(record["lead"]["workspace"].is_object());
    }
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
        TaskStatus::Todo,
        "run state is not task status"
    );
    assert_eq!(
        recovered.sessions[0].attention,
        crate::core::exec::Attention::Failed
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
    assert_eq!(recovered.status, TaskStatus::Blocked);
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

// Save a closed lead run with a provider session ID, as the retired run engine left it.
fn closed_legacy_session(store: &Store, task: &Task, phase: serde_json::Value) -> String {
    let id = legacy_run(store, task, true, "running", None);
    store
        .connection
        .execute(
            "UPDATE executions SET active=0,
                record=json_set(record,'$.phase',json(?2),'$.lead.session_id','legacy-session')
             WHERE id=?1",
            params![id, phase.to_string()],
        )
        .expect("closed legacy session");
    id
}

#[test]
fn only_a_confirmed_stopped_legacy_session_offers_resume() {
    let (root, mut store, task) = fixture();
    let stopped = closed_legacy_session(
        &store,
        &task,
        serde_json::json!({"phase": "finished", "success": true, "stopped": true,
            "reason": "Provider finished", "exit_code": 0}),
    );
    let repo = root.path().join("repo");
    let worktree = root.path().join("prior-worktree");
    let git = Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "worktree",
            "add",
            "--quiet",
            "--detach",
        ])
        .arg(&worktree)
        .output()
        .expect("create historical linked worktree");
    assert!(
        git.status.success(),
        "{}",
        String::from_utf8_lossy(&git.stderr)
    );
    let workspace = crate::core::exec::WorkspaceIdentity::read(&worktree).expect("saved workspace");
    assert_ne!(workspace.path, repo.canonicalize().expect("project root"));
    store.connection.execute(
        "UPDATE executions SET record=json_set(record,'$.lead.workspace',json(?2),'$.spec.directory',?3) WHERE id=?1",
        params![stopped, serde_json::to_string(&workspace).unwrap(), workspace.path.to_str().unwrap()],
    ).expect("store the historical workspace");

    let resume = |request_id| {
        request(
            request_id,
            Operation::StartInteractive {
                parent_execution_id: Some(stopped.clone()),
                owner_pid: std::process::id(),
                id: task.id.clone(),
                provider: crate::core::agent::Provider::Codex,
            },
        )
    };
    let moved = root.path().join("moved-worktree");
    fs::rename(&worktree, &moved).expect("move the original directory out of the way");
    fs::create_dir(&worktree).expect("put a replacement directory at the same path");
    assert_eq!(
        store
            .handle(&resume("resume-replaced"))
            .expect_err("reject a changed workspace identity")
            .code,
        "workspace"
    );
    fs::remove_dir(&worktree).expect("remove the replacement");
    fs::rename(&moved, &worktree).expect("restore the original directory");

    let saved = todo(&store.connection, &task.id).expect("task");
    assert_eq!(saved.sessions.len(), 1);
    assert_eq!(saved.sessions[0].id, stopped);
    assert!(!saved.sessions[0].active);
    assert!(saved.sessions[0].resumable, "a confirmed stop can resume");
    let launch = store
        .handle(&resume("resume-stopped"))
        .expect("resume the stopped legacy session");
    let ResponseBody::InteractiveLaunch {
        execution_id,
        session_id,
        command,
        directory,
        ..
    } = launch
    else {
        panic!("expected an interactive launch");
    };
    assert_eq!(session_id.as_deref(), Some("legacy-session"));
    assert_eq!(command, std::path::Path::new("/retired/provider"));
    let child = session::load(&store.connection, &execution_id).expect("resumed session");
    assert_eq!(child.parent_execution_id.as_deref(), Some(stopped.as_str()));
    assert_eq!(directory, workspace.path);
    assert_eq!(child.spec.directory, workspace.path);
    assert_eq!(child.provider_session.unwrap().workspace, workspace);

    let (_root, mut store, task) = fixture();
    let unconfirmed = closed_legacy_session(
        &store,
        &task,
        serde_json::json!({"phase": "interrupted", "reason": "Daemon stopped", "stopped": false}),
    );
    let saved = todo(&store.connection, &task.id).expect("task");
    assert_eq!(saved.sessions[0].id, unconfirmed);
    assert!(
        !saved.sessions[0].resumable,
        "an unconfirmed stop must not offer Resume"
    );
    assert_eq!(
        store
            .handle(&request(
                "resume-unconfirmed",
                Operation::StartInteractive {
                    parent_execution_id: Some(unconfirmed),
                    owner_pid: std::process::id(),
                    id: task.id.clone(),
                    provider: crate::core::agent::Provider::Codex,
                },
            ))
            .expect_err("the daemon refuses an unconfirmed stop")
            .code,
        "busy"
    );
}

fn launch(
    store: &mut Store,
    request_id: &str,
    task_id: &str,
    parent: Option<&str>,
) -> (String, Option<String>) {
    let ResponseBody::InteractiveLaunch {
        execution_id,
        prompt,
        ..
    } = store
        .handle(&request(
            request_id,
            Operation::StartInteractive {
                parent_execution_id: parent.map(str::to_owned),
                owner_pid: std::process::id(),
                id: task_id.to_owned(),
                provider: crate::core::agent::Provider::Claude,
            },
        ))
        .expect(request_id)
    else {
        panic!("expected an interactive launch");
    };
    (execution_id, prompt)
}

fn exit(store: &mut Store, request_id: &str, execution_id: &str, started: bool) {
    if started {
        store
            .handle(&request(
                &format!("{request_id}-started"),
                Operation::InteractiveStarted {
                    execution_id: execution_id.to_owned(),
                    pid: std::process::id(),
                },
            ))
            .expect("register the process");
    }
    store
        .handle(&request(
            request_id,
            Operation::InteractiveExited {
                execution_id: execution_id.to_owned(),
                exit_code: started.then_some(0),
            },
        ))
        .expect(request_id);
}

#[test]
fn only_the_first_started_session_gets_the_task_instructions() {
    let (_root, mut store, task) = fixture();
    let (failed, prompt) = launch(&mut store, "first", &task.id, None);
    assert_eq!(prompt.as_deref(), Some("Write fixture"));
    exit(&mut store, "failed", &failed, false);
    let (resumed, prompt) = launch(&mut store, "resume-failed", &task.id, Some(&failed));
    assert_eq!(prompt, None, "a resume of a launch without a process");
    exit(&mut store, "resume-failed-exited", &resumed, false);

    let (first, prompt) = launch(&mut store, "retry", &task.id, None);
    assert_eq!(
        prompt.as_deref(),
        Some("Write fixture"),
        "a launch without a process keeps the instructions"
    );
    exit(&mut store, "first-exited", &first, true);

    let (second, prompt) = launch(&mut store, "second", &task.id, None);
    assert_eq!(prompt, None, "a later new session");
    exit(&mut store, "second-exited", &second, true);
    let (_, prompt) = launch(&mut store, "resume", &task.id, Some(&first));
    assert_eq!(prompt, None, "a resumed session");

    for (title, objective) in [("Empty", ""), ("Old", "Old \u{1b}[1m objective")] {
        let ResponseBody::Mutation { change, .. } = store
            .handle(&request(
                title,
                Operation::CreateTerritoryTask {
                    project_id: task.project_id.clone(),
                    title: title.into(),
                    objective: objective.into(),
                    hex: None,
                },
            ))
            .expect(title)
        else {
            panic!("expected a new task");
        };
        let (_, prompt) = launch(&mut store, &format!("{title}-start"), &change.todo.id, None);
        assert_eq!(prompt, None, "{title}");
    }
}

#[test]
fn session_changes_reports_and_restarts_keep_a_manual_status() {
    let (root, mut store, task) = fixture();
    store
        .handle(&request(
            "complete",
            Operation::SetTaskStatus {
                id: task.id.clone(),
                expected_revision: task.revision,
                status: Some(ManualStatus::Completed),
            },
        ))
        .expect("set the status");
    let (run, _) = launch(&mut store, "open", &task.id, None);
    for (request_id, operation) in [
        (
            "started",
            Operation::InteractiveStarted {
                execution_id: run.clone(),
                pid: std::process::id(),
            },
        ),
        (
            "working",
            Operation::SessionEvent {
                provider_session_id: None,
                observed_at: None,
                execution_id: run.clone(),
                state: Some(Attention::Working),
            },
        ),
        (
            "blocked",
            Operation::ReportTask {
                execution_id: run.clone(),
                report: Report::Status(Status::Blocked("Need a key".into())),
            },
        ),
        (
            "exited",
            Operation::InteractiveExited {
                execution_id: run.clone(),
                exit_code: Some(0),
            },
        ),
    ] {
        let ResponseBody::Mutation { change, .. } = store
            .handle(&request(request_id, operation))
            .expect(request_id)
        else {
            panic!("expected a mutation for {request_id}");
        };
        assert_eq!(
            change.todo.manual_status,
            Some(ManualStatus::Completed),
            "{request_id}"
        );
    }
    let ResponseBody::InteractiveLaunch {
        execution_id: orphan,
        ..
    } = store
        .handle(&request(
            "orphan",
            Operation::StartInteractive {
                parent_execution_id: None,
                owner_pid: u32::MAX,
                id: task.id.clone(),
                provider: crate::core::agent::Provider::Codex,
            },
        ))
        .expect("start a session without a live owner")
    else {
        panic!("expected an interactive launch");
    };
    assert!(
        store
            .reconcile_interactive()
            .expect("interrupt the session")
    );
    drop(store);

    let store = Store::open(&root.path().join("menda.db")).expect("reopen the database");
    let saved = todo(&store.connection, &task.id).expect("saved task");
    assert_eq!(saved.manual_status, Some(ManualStatus::Completed));
    assert_eq!(saved.status, TaskStatus::Todo);
    assert_eq!(
        saved.task_report.map(|report| report.status),
        Some(Status::Blocked("Need a key".into()))
    );
    let session = saved.sessions.first().expect("saved session");
    assert_eq!(
        (session.id.as_str(), session.attention, session.active),
        (orphan.as_str(), Attention::Failed, false)
    );
}
