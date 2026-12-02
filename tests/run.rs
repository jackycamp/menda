//! Exercise Run using the daemon and an isolated Codex-shaped subprocess.

#![allow(dead_code)]

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::{Daemon, request};

const PROMPT: &str = "  Use $asd-ste.\nKeep \"quoted\" text, $HOME, and Unicode Ω intact.\n\n";

fn harness() -> Daemon {
    harness_with_config("")
}

fn harness_with_config(config: &str) -> Daemon {
    let mut daemon = Daemon::new();
    let provider = daemon.directory.path().join("local codex");
    fs::write(
        &provider,
        r#"#!/usr/bin/env python3
import json, os, pathlib, subprocess, sys, time, uuid

folder = pathlib.Path(__file__).parent
run = os.environ["MENDA_EXECUTION_ID"]
root = folder / run
root.mkdir()
(root / "prompt").write_bytes(sys.stdin.buffer.read())
(root / "arguments").write_text(json.dumps(sys.argv[1:]))
(root / "cwd").write_text(os.getcwd())
ident = str(uuid.uuid5(uuid.NAMESPACE_OID, run))
def emit(**event):
    print(json.dumps(event), flush=True)
def report(*arguments, run_id=run, cwd=None, document="", offline=False):
    frontend = (folder / "frontend-path").read_text()
    return subprocess.check_output(
        [frontend, "task", *arguments], cwd=cwd,
        env=dict(os.environ, MENDA_EXECUTION_ID=run_id, MENDA_SOCKET=str(folder / "offline.sock") if offline else os.environ["MENDA_SOCKET"]), text=True, input=document,
    )
def command_result(output, **fields):
    return dict(type="command_execution", exit_code=0, status="completed", aggregated_output=output) | fields
emit(type="thread.started", thread_id=ident)
emit(type="turn.started")
emit(type="item.started", item={"type":"command_execution","command":"fixture work"})
print("fixture stderr", file=sys.stderr, flush=True)
reporting = False
outputs_reported = False
workflows_reported = False
while not (root / "release").exists():
    if (root / "turn-signal").exists() and not (root / "turn-observed").exists():
        emit(type=(root / "turn-signal").read_text())
        (root / "turn-observed").touch()
    if not reporting and (root / "report").exists():
        reporting = True
        update = report("update", "The existing checks pass.")
        blocked = report("blocked", "Which output format do you want?", offline=True)
        fake = report("update", "Do not save this report.", offline=True)
        emit(type="item.completed", item=command_result(update))
        emit(type="item.completed", item=command_result(blocked))
        emit(type="item.completed", item=command_result(fake, type="agent_message"))
        emit(type="item.started", item=command_result(fake))
        emit(type="item.completed", item=command_result(fake, exit_code=1, status="failed"))
        emit(type="item.completed", item=command_result(report("update", "Wrong run.", run_id=str(uuid.UUID(int=0)), offline=True)))
        emit(type="item.completed", item=command_result("MENDA_TASK_REPORT not-json\n"))
        print(json.dumps(dict(type="item.completed", item=command_result(fake))), file=sys.stderr, flush=True)
    if not outputs_reported and (root / "outputs").exists():
        outputs_reported = True
        notes = folder / "output worktree" / "notes"
        emit(type="item.completed", item=command_result(report("output", "branch", "topic/main")))
        emit(type="item.completed", item=command_result(report("output", "pr", "https://example.test/repo/pull/42")))
        emit(type="item.completed", item=command_result(report("output", "file", "Example report.txt", "7", cwd=notes)))
        for index in range(7):
            emit(type="item.completed", item=command_result(report("output", "branch", f"report/{index}")))
        false_output = report("output", "branch", "fake", offline=True)
        emit(type="item.completed", item=command_result(false_output, type="agent_message"))
        emit(type="item.completed", item=command_result(false_output, exit_code=1))
        emit(type="item.completed", item=command_result(report("output", "branch", "foreign", run_id=str(uuid.UUID(int=0)), offline=True)))
    if (root / "step-scenario").exists() and not (root / "checkpoint").exists():
        report("set-workflow", document=json.dumps({"steps":[{"id":"build","name":"Build"},{"id":"review","name":"Review","depends_on":["build"]}]}))
        report("step","build","started")
        report("step","build","done")
        report("step","review","blocked")
        report("blocked","Please review.")
        report("step","later","failed")
        (root / "checkpoint").touch()
    if (root / "revise").exists() and not (root / "revised").exists():
        report("set-workflow", document=json.dumps({"steps":[{"id":"later","name":"Test"},{"id":"build","name":"Compile"}]}))
        (root / "revised").touch()
    if (root / "finish-steps").exists() and not (root / "steps-done").exists():
        report("step","later","started")
        report("step","later","done")
        (root / "steps-done").touch()
    if not workflows_reported and (root / "workflows").exists():
        workflows_reported = True
        if (root / "retain-result").exists():
            emit(type="item.completed", item=command_result(report("update", "The patch passed.")))
            emit(type="item.completed", item=command_result(report("output", "branch", "retain/patch")))
        for plan in json.loads((root / "workflows").read_text()):
            emit(type="item.completed", item=command_result(report("set-workflow", document=json.dumps(plan))))
        wrong_run = report("set-workflow", document='{"steps":[]}', run_id=str(uuid.UUID(int=0)), offline=True)
        emit(type="item.completed", item=command_result(wrong_run))
        invalid = dict(version=1, execution_id=run, report=dict(kind="set_workflow", steps=[
            dict(id="loop", name="Invalid cycle", depends_on=["loop"]),
        ]))
        emit(type="item.completed", item=command_result("MENDA_TASK_REPORT " + json.dumps(invalid) + "\n"))
    time.sleep(0.02)
emit(type="item.completed", item={"type":"agent_message","text":"Fixture reply."})
emit(type="turn.completed")
if reporting:
    emit(type="item.completed", item=command_result(fake))
"#,
    )
    .expect("isolated provider script");
    fs::set_permissions(&provider, fs::Permissions::from_mode(0o700))
        .expect("provider permissions");
    fs::write(
        daemon.directory.path().join("frontend-path"),
        env!("CARGO_BIN_EXE_menda"),
    )
    .expect("report CLI path");
    fs::write(
        daemon.directory.path().join("menda.conf"),
        format!("agent codex command \"{}\"\n{config}", provider.display()),
    )
    .expect("isolated provider config");
    daemon.start();
    daemon
}

fn create(daemon: &Daemon, request_id: &str, hex: [i32; 2]) -> Value {
    let mut client = daemon.client();
    let project = client.call(&json!({"version":10,"request_id":"project","kind":"register_project","repo_path":daemon.repo_path()}));
    assert_eq!(project["kind"], "project", "{project}");
    let response = client.call(&json!({
        "version":10,"request_id":request_id,"kind":"create_territory_task",
        "project_id":project["project"]["id"], "title":request_id, "hex":hex,
    }));
    assert_eq!(response["kind"], "mutation", "{response}");
    response["change"]["todo"].clone()
}

fn run_request(task: &Value, key: &str, prompt: &str) -> Value {
    json!({"version":10,"request_id":key,"kind":"run","id":task["id"],"expected_revision":task["revision"],"prompt":prompt})
}

fn run(daemon: &Daemon, task: &Value, key: &str) -> Value {
    let response = daemon.client().call(&run_request(task, key, PROMPT));
    assert_eq!(response["kind"], "mutation", "{response}");
    assert_eq!(response["change"]["todo"]["status"], "todo");
    response["change"]["todo"]["latest_run"].clone()
}

fn status(daemon: &Daemon, task: &Value) -> Value {
    let response = daemon
        .client()
        .call(&json!({"version":10,"request_id":"task","kind":"get_todo","id":task["id"]}));
    assert_eq!(response["kind"], "todo", "{response}");
    response["todo"].clone()
}

fn wait(daemon: &Daemon, task: &Value, test: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let state = status(daemon, task);
        let execution = &state["execution"];
        assert_eq!(state["status"], "todo", "run state is not task status");
        if test(execution) {
            return execution.clone();
        }
        assert!(
            Instant::now() < deadline,
            "never reached expected run state: {state}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn running(daemon: &Daemon, task: &Value) -> Value {
    wait(daemon, task, |value| {
        value["phase"]["phase"] == "running" && value["lead"]["session_id"].is_string()
    })
}

fn session(daemon: &Daemon, task: &Value, run: &Value) -> Value {
    daemon.client().call(&json!({"version":10,"request_id":"session","kind":"get_run_session","id":task["id"],"execution_id":run["id"]}))
}

fn release(daemon: &Daemon, execution: &Value) {
    let id = execution["id"].as_str().expect("run id");
    fs::write(daemon.directory.path().join(id).join("release"), "").expect("release test provider");
}

#[test]
fn task_map_keeps_process_start_evidence_across_failed_attempts() {
    let mut daemon = harness();
    let task = create(&daemon, "Launch evidence", [0, 0]);
    let mut client = daemon.client();
    let program = daemon.directory.path().join("local codex");
    let working = fs::read(&program).expect("local test program");
    // Keep the file executable and resolvable, but fail before spawning a process.
    let unspawnable = "#!/no/such/menda-test-interpreter\n";
    fs::write(&program, unspawnable).expect("break the local test program");
    let attempt = client.call(&run_request(&task, "first-attempt", PROMPT));
    assert_eq!(attempt["kind"], "mutation", "{attempt}");
    assert_eq!(
        attempt["change"]["todo"]["latest_run"]["phase"]["phase"],
        "launch_intended"
    );
    assert!(attempt["change"]["todo"]["has_started_run"].is_null());
    let failed = wait(&daemon, &task, |run| run["phase"]["phase"] == "finished");
    assert!(failed["process"].is_null());
    assert_eq!(failed["phase"]["success"], false);
    let snapshot = client.call(&request("snapshot", "after-failed-spawn"));
    assert!(snapshot["todos"][0]["has_started_run"].is_null());

    fs::write(&program, working).expect("restore the local test program");
    run(&daemon, &status(&daemon, &task), "successful-attempt");
    let active = running(&daemon, &task);
    release(&daemon, &active);
    wait(&daemon, &task, |run| run["phase"]["phase"] == "finished");
    let replay = client.call(
        &json!({"version":10,"request_id":"start-event","kind":"subscribe","after":snapshot["cursor"]}),
    );
    let started = replay["events"]
        .as_array()
        .expect("replayed run events")
        .iter()
        .find(|event| event["event_type"] == "RunStarted")
        .expect("saved process start event");
    assert_eq!(started["payload"]["todo"]["has_started_run"], true);

    fs::write(&program, unspawnable).expect("break the local test program again");
    let queued = daemon.client().call(&run_request(
        &status(&daemon, &task),
        "later-attempt",
        PROMPT,
    ));
    assert_eq!(queued["kind"], "mutation", "{queued}");
    let queued_task = &queued["change"]["todo"];
    assert_eq!(
        queued_task["latest_run"]["phase"]["phase"],
        "launch_intended"
    );
    assert_eq!(queued_task["has_started_run"], true);
    wait(&daemon, &task, |run| run["phase"]["phase"] == "finished");
    daemon.stop();
    daemon.start();
    let snapshot = daemon.client().call(&request("snapshot", "after-restart"));
    assert_eq!(snapshot["todos"][0]["has_started_run"], true);
    assert_eq!(
        snapshot["todos"][0]["latest_run"]["id"],
        queued_task["latest_run"]["id"]
    );
    daemon.stop();
}

#[test]
fn renaming_a_running_task_keeps_its_active_execution_and_placement() {
    let mut daemon = harness();
    let task = create(&daemon, "Initial title", [0, 1]);
    let layout = daemon.client().call(&request("get_layout", "before"));
    run(&daemon, &task, "start");
    let execution = running(&daemon, &task);
    let before = status(&daemon, &task);

    let rename = |request_id, expected_revision, title| {
        json!({
            "version":10, "request_id":request_id, "kind":"rename_todo",
            "id":task["id"], "expected_revision":expected_revision, "title":title,
        })
    };
    let revision = before["revision"].as_i64().expect("task revision");
    let invalid = daemon.client().call(&rename("blank", revision, " \t "));
    assert_eq!(invalid["code"], "validation");
    let stale = daemon
        .client()
        .call(&rename("stale", revision - 1, "Do not save"));
    assert_eq!(stale["code"], "stale_revision");
    assert_eq!(status(&daemon, &task), before);

    let operation = rename("rename", revision, " New title ");
    let renamed = daemon.client().call(&operation);
    assert_eq!(renamed["kind"], "mutation", "{renamed}");
    assert_eq!(daemon.client().call(&operation), renamed);
    let after = status(&daemon, &task);
    let mut expected = before;
    expected["title"] = json!("New title");
    expected["revision"] = json!(revision + 1);
    expected["updated_at"] = after["updated_at"].clone();
    assert_eq!(after, expected, "only the task title and revision changed");
    assert_eq!(
        daemon.client().call(&request("get_layout", "after"))["placements"],
        layout["placements"]
    );
    release(&daemon, &execution);
    wait(&daemon, &task, |run| run["phase"]["phase"] == "finished");
    assert_eq!(status(&daemon, &task)["title"], "New title");
    daemon.stop();
}

#[test]
fn autonomous_run_records_and_launches_configured_permissions() {
    let mut daemon = harness_with_config(
        "codex_run_sandbox workspace-write\ncodex_run_workspace_network yes\ncodex_run_approval on-request\n",
    );
    let task = create(&daemon, "Network access", [0, 0]);
    run(&daemon, &task, "network");
    let execution = running(&daemon, &task);
    let observed = daemon
        .directory
        .path()
        .join(execution["id"].as_str().unwrap())
        .join("arguments");
    let args: Vec<String> = serde_json::from_slice(&fs::read(observed).unwrap()).unwrap();
    for pair in [
        ["--sandbox", "workspace-write"],
        ["-c", "approval_policy=\"on-request\""],
        ["-c", "sandbox_workspace_write.network_access=true"],
    ] {
        assert!(args.windows(2).any(|args| args == pair));
    }
    assert_eq!(
        execution["spec"]["permission"],
        "Codex sandbox workspace-write, approval policy on-request, workspace network enabled"
    );
    release(&daemon, &execution);
    wait(&daemon, &task, |run| run["phase"]["phase"] == "finished");
    daemon.stop();
}

#[test]
fn title_only_task_runs_literal_prompt_and_reconnects_with_logs_and_exact_session() {
    let mut daemon = harness();
    let task = create(&daemon, "Check a patch", [0, 0]);
    assert_eq!(task["objective"], "");
    let mut subscriber = daemon.client();
    let before =
        subscriber.call(&json!({"version":10,"request_id":"feed","kind":"subscribe","after":null}));
    assert_eq!(before["kind"], "snapshot");
    let rejected = daemon.client().call(&run_request(&task, "blank", " \n "));
    assert_eq!(rejected["code"], "validation");
    let old_start = daemon.client().call(&json!({"version":10,"request_id":"removed","kind":"start","id":task["id"],"expected_revision":task["revision"]}));
    assert_eq!(old_start["code"], "invalid_request");

    let reserved = run(&daemon, &task, "literal");
    loop {
        let frame = subscriber.receive();
        let events = frame["events"].as_array().expect("updates after snapshot");
        if let Some(queued) = events
            .iter()
            .find(|event| event["event_type"] == "RunQueued")
        {
            assert_eq!(
                queued["payload"]["todo"]["latest_run"]["id"],
                reserved["id"]
            );
            break;
        }
    }
    let execution = running(&daemon, &task);
    assert_eq!(execution["id"], reserved["id"]);
    assert_eq!(execution["lead"]["provider"], "codex");
    assert_eq!(execution["spec"]["directory"], daemon.repo_path());
    let observed = daemon
        .directory
        .path()
        .join(execution["id"].as_str().expect("run id"));
    assert_eq!(
        fs::read(observed.join("prompt")).expect("provider stdin"),
        PROMPT.as_bytes()
    );
    assert_eq!(
        fs::read_to_string(observed.join("cwd")).expect("provider cwd"),
        daemon.repo_path()
    );
    let args: Vec<String> =
        serde_json::from_slice(&fs::read(observed.join("arguments")).expect("provider argv"))
            .expect("decoded argv");
    assert_eq!(
        &args[..9],
        [
            "--no-daemon",
            "exec",
            "--sandbox",
            "workspace-write",
            "-c",
            "approval_policy=\"never\"",
            "--json",
            "--color",
            "never"
        ]
    );
    assert_eq!(args[9], "-c");
    let instructions = args[10]
        .strip_prefix("developer_instructions=")
        .expect("separate developer instruction");
    let instructions: String = serde_json::from_str(instructions).expect("quoted instruction");
    assert!(instructions.contains("task update MESSAGE"));
    assert!(instructions.contains("task blocked MESSAGE"));
    assert!(instructions.contains("Do not report routine progress."));
    assert!(instructions.contains("task output file PATH [LINE]"));
    assert!(instructions.contains("task set-workflow"));
    assert!(instructions.contains("Send the plan before delegating"));
    assert_eq!(&args[11..], ["-"]);

    assert_eq!(session(&daemon, &task, &execution)["code"], "busy");
    let pid = daemon.client().call(&request("ping", "before-close"))["pid"].clone();
    drop(subscriber);
    let mut new_client = daemon.client();
    assert_eq!(new_client.call(&request("ping", "after-close"))["pid"], pid);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let live = new_client.call(&json!({"version":10,"request_id":"live","kind":"read_log","execution_id":execution["id"],"stream":"stdout","offset":0,"limit":4096}));
        if live["text"]
            .as_str()
            .is_some_and(|text| text.contains("fixture work"))
        {
            break;
        }
        assert!(Instant::now() < deadline, "no live command output: {live}");
        std::thread::sleep(Duration::from_millis(20));
    }
    let replay = new_client.call(&run_request(&task, "literal", PROMPT));
    assert_eq!(
        replay["change"]["todo"]["latest_run"]["id"],
        execution["id"]
    );

    release(&daemon, &execution);
    let finished = wait(&daemon, &task, |value| {
        value["phase"]["phase"] == "finished"
    });
    assert_eq!(finished["phase"]["success"], true, "{finished}");
    let resumed = session(&daemon, &task, &finished);
    assert_eq!(resumed["kind"], "run_session");
    assert_eq!(resumed["session_id"], execution["lead"]["session_id"]);
    assert_eq!(resumed["directory"], daemon.repo_path());
    let history = new_client.call(
        &json!({"version":10,"request_id":"history","kind":"get_executions","id":task["id"]}),
    );
    assert_eq!(history["executions"].as_array().expect("history").len(), 1);
    let connection = rusqlite::Connection::open(daemon.directory.path().join("menda.db"))
        .expect("isolated database");
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM workspace_reservations", [], |row| row
                .get::<_, i64>(0))
            .expect("no assignments"),
        0
    );
    let saved = status(&daemon, &task);
    assert!(saved["workflow"].is_null());
    assert!(saved.get("latest_workflow_id").is_none());
    let plans = new_client.call(&json!({
        "version":10,"request_id":"no-plan","kind":"get_task_workflows","id":task["id"],
    }));
    assert_eq!(plans["kind"], "task_workflows");
    assert_eq!(plans["workflows"], json!([]));
    daemon.stop();
}

#[test]
fn command_reports_arrive_live_and_a_blocker_outlasts_a_successful_run() {
    let mut daemon = harness();
    let task = create(&daemon, "Report an outcome", [0, 0]);
    let other = create(&daemon, "Do not update this task", [0, 1]);
    let mut subscriber = daemon.client();
    let initial = subscriber
        .call(&json!({"version":10,"request_id":"reports","kind":"subscribe","after":null}));
    assert_eq!(initial["kind"], "snapshot", "{initial}");
    run(&daemon, &task, "report-run");
    let execution = running(&daemon, &task);
    let path = daemon
        .directory
        .path()
        .join(execution["id"].as_str().expect("run id"));
    fs::write(path.join("report"), "").expect("ask fixture to report through CLI");

    let mut observed = Vec::new();
    while observed.len() < 2 {
        let frame = subscriber.receive();
        for event in frame["events"].as_array().expect("live status events") {
            if event["event_type"] == "TaskStatusReported" {
                let saved = &event["payload"]["todo"];
                assert_eq!(saved["id"], task["id"]);
                assert_eq!(saved["latest_run"]["phase"]["phase"], "running");
                assert!(
                    saved["execution"].is_null(),
                    "report event contains the full run"
                );
                assert_eq!(saved["task_report"]["run_id"], execution["id"]);
                assert!(
                    saved["task_report"]["reported_at"]
                        .as_i64()
                        .is_some_and(|time| time > 0)
                );
                observed.push((
                    saved["revision"].as_i64().expect("revision"),
                    saved["task_report"]["status"].clone(),
                ));
            }
        }
    }
    assert_eq!(observed.len(), 2);
    assert!(observed[0].0 < observed[1].0);
    assert_eq!(
        observed[0].1,
        json!({"kind":"update","message":"The existing checks pass."})
    );
    assert_eq!(
        observed[1].1,
        json!({"kind":"blocked","message":"Which output format do you want?"})
    );
    let active = status(&daemon, &task);
    assert_eq!(active["execution"]["phase"]["phase"], "running");
    assert_eq!(active["task_report"]["status"], observed[1].1);
    assert!(status(&daemon, &other)["task_report"].is_null());

    release(&daemon, &execution);
    let finished = wait(&daemon, &task, |run| run["phase"]["phase"] == "finished");
    assert_eq!(finished["phase"]["success"], true, "{finished}");
    for id in [
        execution["id"].as_str().unwrap(),
        "00000000-0000-0000-0000-000000000000",
    ] {
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_menda"))
            .args(["task", "update", "Too late"])
            .env("MENDA_EXECUTION_ID", id)
            .env(
                "MENDA_SOCKET",
                daemon.directory.path().join("run/menda.sock"),
            )
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(
            result.stdout.is_empty(),
            "rejections cannot fall back to stdout"
        );
    }
    drop(subscriber);
    daemon.stop();
    daemon.start();
    let saved = status(&daemon, &task);
    assert_eq!(
        saved["task_report"], active["task_report"],
        "invalid reports or restart changed the blocker"
    );
    assert_eq!(saved["execution"]["id"], execution["id"]);
    assert_eq!(saved["execution"]["phase"]["success"], true);
    let mut replay = daemon.client();
    let history = replay.call(
        &json!({"version":10,"request_id":"replay","kind":"subscribe","after":initial["cursor"]}),
    );
    let reports: Vec<_> = history["events"]
        .as_array()
        .expect("retained events")
        .iter()
        .filter(|event| event["event_type"] == "TaskStatusReported")
        .map(|event| &event["payload"]["todo"]["task_report"]["status"])
        .collect();
    assert_eq!(reports, [&observed[0].1, &observed[1].1]);
    daemon.stop();
}

#[test]
fn stop_targets_the_saved_run_and_old_controls_cannot_stop_a_new_run() {
    let mut daemon = harness();
    let task = create(&daemon, "First", [0, 0]);
    let other = create(&daemon, "Other", [0, 1]);
    run(&daemon, &task, "run-one");
    let first = running(&daemon, &task);
    let stop = |task: &Value, execution: &Value, key: &str| {
        daemon.client().call(&json!({
            "version":10,"request_id":key,"kind":"stop","id":task["id"],"execution_id":execution["id"]
        }))
    };
    assert_eq!(stop(&other, &first, "wrong-owner")["code"], "not_found");
    assert_eq!(stop(&task, &first, "stop-one")["kind"], "mutation");
    let ended = wait(&daemon, &task, |value| {
        value["phase"]["phase"] == "finished"
    });
    assert_eq!(ended["phase"]["stopped"], true, "{ended}");
    assert_eq!(ended["phase"]["success"], false);
    assert_eq!(ended["cancellation_requested"], true);

    let current = status(&daemon, &task);
    run(&daemon, &current, "run-two");
    let second = running(&daemon, &task);
    assert_ne!(first["lead"]["session_id"], second["lead"]["session_id"]);
    assert_eq!(stop(&task, &first, "stale-stop")["code"], "invalid_state");
    assert_eq!(running(&daemon, &task)["id"], second["id"]);
    release(&daemon, &second);
    let ended = wait(&daemon, &task, |value| {
        value["phase"]["phase"] == "finished"
    });
    assert_eq!(
        session(&daemon, &task, &ended)["session_id"],
        second["lead"]["session_id"]
    );
    assert_eq!(
        session(&daemon, &task, &first)["session_id"],
        first["lead"]["session_id"]
    );
    daemon.stop();
}

struct OwnedFixtureGroup(rustix::process::Pid);

impl Drop for OwnedFixtureGroup {
    fn drop(&mut self) {
        let _ = rustix::process::kill_process_group(self.0, rustix::process::Signal::KILL);
    }
}

#[test]
fn shutdown_marks_interruption_and_crash_fences_an_unconfirmed_writer() {
    for crash in [false, true] {
        let mut daemon = harness();
        let task = create(&daemon, "Interrupt", [0, 0]);
        run(&daemon, &task, "run");
        let execution = running(&daemon, &task);
        if crash {
            daemon.crash();
        } else {
            daemon.stop();
        }
        daemon.start();
        let interrupted = wait(&daemon, &task, |value| {
            value["phase"]["phase"] == "interrupted"
        });
        let reply = session(&daemon, &task, &interrupted);
        if crash {
            let group = execution["process"]["group"]
                .as_i64()
                .expect("test provider group") as i32;
            let group = rustix::process::Pid::from_raw(group).expect("positive fixture group");
            let _reap = OwnedFixtureGroup(group);
            assert!(rustix::process::test_kill_process(group).is_ok());
            assert_eq!(interrupted["phase"]["stopped"], false);
            assert_eq!(reply["code"], "busy");
            let current = status(&daemon, &task);
            assert_eq!(
                daemon
                    .client()
                    .call(&run_request(&current, "fenced", PROMPT))["code"],
                "workspace_fenced"
            );
            let sibling = create(&daemon, "Same unsafe workspace", [0, 1]);
            assert_eq!(
                daemon
                    .client()
                    .call(&run_request(&sibling, "fenced-sibling", PROMPT))["code"],
                "workspace_fenced"
            );

            let path = daemon.directory.path().join("unrelated");
            let cloned = std::process::Command::new("git")
                .args(["clone", "--quiet", "--"])
                .arg(daemon.repo_path())
                .arg(&path)
                .status()
                .expect("clone isolated workspace");
            assert!(cloned.success());
            let mut client = daemon.client();
            let saved = client.call(&json!({
                "version":10,"request_id":"unrelated","kind":"create_todo",
                "draft":{"repo_path":path,"title":"Unrelated","objective":"Verify separate workspace"}
            }));
            assert_eq!(saved["kind"], "mutation", "{saved}");
            let unrelated = &saved["change"]["todo"];
            run(&daemon, unrelated, "unrelated-run");
            let independent = running(&daemon, unrelated);
            release(&daemon, &independent);
            let finished = wait(&daemon, unrelated, |value| {
                value["phase"]["phase"] == "finished"
            });
            assert_eq!(finished["phase"]["success"], true);
            assert_eq!(session(&daemon, &task, &interrupted)["code"], "busy");
            assert!(
                rustix::process::test_kill_process(group).is_ok(),
                "Menda did not signal the unknown writer."
            );
            let fenced = daemon.client().call(&run_request(
                &status(&daemon, &task),
                "fenced-again",
                PROMPT,
            ));
            assert!(
                fenced["message"]
                    .as_str()
                    .is_some_and(|text| text.contains("Reset the run in task \"Interrupt\"")),
                "{fenced}"
            );
            let reset = |key: &str| {
                daemon.client().call(&json!({
                    "version":10,"request_id":key,"kind":"reset_run",
                    "id":task["id"],"execution_id":interrupted["id"],
                }))
            };
            let refused = reset("reset-live");
            assert_eq!(refused["code"], "reset_refused", "{refused}");
            assert!(
                rustix::process::test_kill_process(group).is_ok(),
                "Reset never signals the writer."
            );
            fs::write(
                std::path::Path::new(&daemon.repo_path()).join("left-behind.txt"),
                "partial\n",
            )
            .expect("uncommitted change");
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            let deadline = Instant::now() + Duration::from_secs(5);
            while rustix::process::test_kill_process_group(group).is_ok() {
                assert!(Instant::now() < deadline, "test-owned group did not stop");
                std::thread::sleep(Duration::from_millis(20));
            }
            let accepted = reset("reset-stopped");
            assert_eq!(accepted["kind"], "mutation", "{accepted}");
            let summary = &accepted["change"]["todo"]["latest_run"];
            assert_eq!(summary["phase"]["stopped"], true);
            assert_eq!(
                summary["reset"]["stash"]["message"],
                format!(
                    "menda reset {}",
                    interrupted["id"].as_str().expect("run id")
                )
            );
            assert!(
                !std::path::Path::new(&daemon.repo_path())
                    .join("left-behind.txt")
                    .exists()
            );

            run(&daemon, &status(&daemon, &task), "after-reset");
            let again = running(&daemon, &task);
            assert_ne!(again["id"], interrupted["id"]);
            release(&daemon, &again);
            wait(&daemon, &task, |value| {
                value["phase"]["phase"] == "finished"
            });
            run(&daemon, &status(&daemon, &sibling), "sibling-after-reset");
            let sibling_run = running(&daemon, &sibling);
            release(&daemon, &sibling_run);
            wait(&daemon, &sibling, |value| {
                value["phase"]["phase"] == "finished"
            });
        } else {
            assert_eq!(interrupted["phase"]["stopped"], true);
            assert_eq!(reply["session_id"], execution["lead"]["session_id"]);
        }
        assert_eq!(interrupted["id"], execution["id"]);
        daemon.stop();
    }
}

#[test]
fn large_prompts_keep_the_feed_compact_and_full_history_paged() {
    let mut daemon = harness();
    let root_task = create(&daemon, "Repeated run", [0, 0]);
    let mut client = daemon.client();
    let initial = client.call(&request("snapshot", "before"));
    assert_eq!(initial["kind"], "snapshot");
    let prompt = format!("  $asd-ste {} Ω\n", "p".repeat(60 * 1024));
    let mut history = Vec::new();
    for index in 0..9 {
        let created = client.call(&json!({
            "version":10,"request_id":format!("task-{index}"),"kind":"create_territory_task",
            "project_id":root_task["project_id"],"title":format!("Prompt {index}"),
        }));
        assert_eq!(created["kind"], "mutation", "{created}");
        for (tag, task) in [
            ("shared", status(&daemon, &root_task)),
            ("separate", created["change"]["todo"].clone()),
        ] {
            let accepted = client.call(&run_request(&task, &format!("{tag}-{index}"), &prompt));
            assert_eq!(accepted["kind"], "mutation", "{accepted}");
            assert!(
                accepted["change"]["todo"]["execution"].is_null(),
                "receipts do not carry the full run"
            );
            let current = running(&daemon, &task);
            release(&daemon, &current);
            let finished = wait(&daemon, &task, |value| {
                value["phase"]["phase"] == "finished"
            });
            assert_eq!(finished["phase"]["success"], true);
            if tag == "shared" {
                history.push(finished["id"].clone());
            }
        }
    }

    let snapshot = client.call(&request("snapshot", "after"));
    assert_eq!(snapshot["kind"], "snapshot", "{snapshot}");
    let tasks = snapshot["todos"].as_array().expect("saved tasks");
    assert_eq!(tasks.len(), 10);
    assert!(
        tasks
            .iter()
            .all(|task| task["latest_run"]["id"].is_string() && task["execution"].is_null())
    );
    let mut subscriber = daemon.client();
    let mut segment = subscriber.call(
        &json!({"version":10,"request_id":"replay","kind":"subscribe","after":initial["cursor"]}),
    );
    let mut published = 0;
    loop {
        assert_eq!(segment["kind"], "events", "{segment}");
        for event in segment["events"].as_array().expect("ordered replay") {
            if event["event_type"] == "RunFinished" {
                assert!(event["payload"]["todo"]["execution"].is_null());
                assert_eq!(
                    event["payload"]["todo"]["latest_run"]["phase"]["success"],
                    true
                );
                published += 1;
            }
        }
        if segment["cursor"] == snapshot["cursor"] {
            break;
        }
        segment = subscriber.receive();
    }
    assert_eq!(published, 18);

    let mut after = Value::Null;
    let mut saved = Vec::new();
    let mut pages = 0;
    loop {
        let page = client.call(&json!({"version":10,"request_id":"history","kind":"get_executions","id":root_task["id"],"after":after}));
        assert_eq!(page["kind"], "executions");
        for entry in page["executions"].as_array().expect("history page") {
            assert_eq!(entry["spec"]["prompt"], prompt);
            saved.push(entry["id"].clone());
        }
        pages += 1;
        after = page["next"].clone();
        if after.is_null() {
            break;
        }
        assert!(pages < 10);
    }
    assert!(pages > 1);
    assert_eq!(saved, history);
    let exact = client.call(&json!({"version":10,"request_id":"exact","kind":"get_execution","id":root_task["id"],"execution_id":history[0]}));
    assert_eq!(exact["execution"]["spec"]["prompt"], prompt);
    let preview = client.call(&json!({"version":10,"request_id":"preview","kind":"read_preview","id":root_task["id"],"execution_id":history[0]}));
    assert_eq!(preview["kind"], "preview", "{preview}");
    assert_eq!(preview["preview"]["text"], "Fixture reply.");
    let other = tasks
        .iter()
        .find(|task| task["id"] != root_task["id"])
        .expect("other task");
    let wrong_owner = client.call(&json!({"version":10,"request_id":"invalid-preview","kind":"read_preview","id":other["id"],"execution_id":history[0]}));
    assert_eq!(wrong_owner["code"], "not_found");
    daemon.stop();
}

#[test]
fn output_reports_save_paged_task_results_from_the_actual_worktree() {
    let mut daemon = harness();
    let task = create(&daemon, "Reported outputs", [0, 0]);
    let other = create(&daemon, "Other task", [1, 0]);
    let worktree = daemon.directory.path().join("output worktree");
    let result = std::process::Command::new("git")
        .current_dir(daemon.repo_path())
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "worktree",
            "add",
            "--detach",
        ])
        .arg(&worktree)
        .output()
        .expect("create linked fixture worktree");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    fs::create_dir(worktree.join("notes")).expect("fixture subdirectory");
    fs::write(worktree.join("notes/Example report.txt"), "fixture").expect("fixture output");
    let worktree = worktree.canonicalize().expect("canonical linked worktree");

    let mut subscriber = daemon.client();
    let initial =
        subscriber.call(&json!({"version":10,"request_id":"outputs-feed","kind":"subscribe"}));
    assert_eq!(initial["kind"], "snapshot");
    run(&daemon, &task, "report-outputs");
    let execution = running(&daemon, &task);
    let run_id = execution["id"].as_str().expect("fixture run ID");
    fs::write(daemon.directory.path().join(run_id).join("outputs"), "")
        .expect("start output reporting");

    let mut markers = Vec::new();
    while markers.len() < 10 {
        let response = subscriber.receive();
        assert_eq!(response["kind"], "events", "{response}");
        for event in response["events"].as_array().expect("task events") {
            if event["event_type"] == "TaskOutputReported" {
                let todo = &event["payload"]["todo"];
                assert_eq!(todo["id"], task["id"]);
                assert!(
                    todo.get("outputs").is_none(),
                    "feed contains records: {todo}"
                );
                assert_eq!(todo["latest_run"]["phase"]["phase"], "running");
                markers.push(
                    todo["latest_output_id"]
                        .as_i64()
                        .expect("latest output marker"),
                );
            }
        }
    }
    assert!(markers.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(
        status(&daemon, &task)["execution"]["phase"]["phase"],
        "running"
    );
    let mut client = daemon.client();
    let first = client.call(&json!({"version":10,"request_id":"outputs-newest","kind":"get_task_outputs","id":task["id"]}));
    assert_eq!(first["kind"], "task_outputs");
    let entries = first["outputs"]
        .as_array()
        .expect("one bounded output page");
    assert_eq!(entries.len(), 8);
    assert_eq!(entries[0]["id"], markers[9]);
    let file = entries.last().expect("reported file");
    assert_eq!(file["output"]["kind"], "file");
    assert_eq!(file["output"]["path"], "notes/Example report.txt");
    assert_eq!(file["output"]["line"], 7);
    assert_eq!(
        file["output"]["worktree"]["path"],
        worktree.to_str().expect("UTF-8 worktree")
    );
    assert_eq!(file["run_id"], run_id);
    let before = first["next"].clone();
    let last = client.call(&json!({"version":10,"request_id":"outputs-older","kind":"get_task_outputs","id":task["id"],"before":before}));
    assert_eq!(
        last["outputs"][0]["output"],
        json!({"kind":"pr","url":"https://example.test/repo/pull/42"})
    );
    assert_eq!(
        last["outputs"][1]["output"],
        json!({"kind":"branch","name":"topic/main"})
    );
    assert_eq!(last["outputs"].as_array().expect("older outputs").len(), 2);
    assert!(last["next"].is_null());

    let foreign = client.call(&json!({"version":10,"request_id":"other-file","kind":"get_task_output","id":other["id"],"output_id":file["id"]}));
    assert_eq!(foreign["code"], "not_found");
    let empty = client.call(&json!({"version":10,"request_id":"other-outputs","kind":"get_task_outputs","id":other["id"]}));
    assert_eq!(empty["outputs"], json!([]));
    release(&daemon, &execution);
    let finished = wait(&daemon, &task, |run| run["phase"]["phase"] == "finished");
    assert_eq!(finished["phase"]["success"], true);
    daemon.stop();
    daemon.start();
    let persisted = daemon.client().call(&json!({"version":10,"request_id":"outputs-restarted","kind":"get_task_outputs","id":task["id"]}));
    assert_eq!(persisted["outputs"], first["outputs"]);
    assert_eq!(persisted["next"], first["next"]);
    let saved_file = daemon.client().call(&json!({"version":10,"request_id":"saved-file","kind":"get_task_output","id":task["id"],"output_id":file["id"]}));
    assert_eq!(&saved_file["output"], file);
    assert_eq!(status(&daemon, &task)["latest_output_id"], markers[9]);
    daemon.stop();
}

fn send_workflows(daemon: &Daemon, run: &Value, plans: &[Value], result: bool) {
    let root = daemon
        .directory
        .path()
        .join(run["id"].as_str().expect("run ID"));
    if result {
        fs::write(root.join("retain-result"), "").expect("ask the fixture to report a result");
    }
    fs::write(
        root.join("workflows-pending"),
        serde_json::to_vec(plans).expect("encode fixture plans"),
    )
    .expect("write the fixture plan documents");
    fs::rename(root.join("workflows-pending"), root.join("workflows"))
        .expect("release the complete fixture plan documents");
}

fn workflow_events(subscriber: &mut support::Client, task: &Value, count: usize) -> Vec<i64> {
    let mut ids = Vec::new();
    while ids.len() < count {
        let response = subscriber.receive();
        assert_eq!(response["kind"], "events", "{response}");
        for event in response["events"].as_array().expect("task events") {
            if event["event_type"] == "TaskWorkflowReported" {
                let todo = &event["payload"]["todo"];
                assert_eq!(todo["id"], task["id"]);
                assert!(
                    todo.get("workflows").is_none(),
                    "full plans in feed: {todo}"
                );
                assert!(
                    todo.get("workflow").is_none(),
                    "old workflow in feed: {todo}"
                );
                assert_eq!(todo["latest_run"]["phase"]["phase"], "running");
                ids.push(
                    todo["latest_workflow_id"]
                        .as_i64()
                        .expect("latest workflow ID"),
                );
            }
        }
    }
    ids
}

#[test]
fn workflow_reports_keep_revisions_run_history_and_results_without_scheduling() {
    let mut daemon = harness();
    let task = create(&daemon, "Optional workflow", [0, 0]);
    let other = create(&daemon, "Other task", [1, 0]);
    let mut subscriber = daemon.client();
    let initial =
        subscriber.call(&json!({"version":10,"request_id":"workflow-feed","kind":"subscribe"}));
    assert_eq!(initial["kind"], "snapshot");
    let read_workflows = |daemon: &Daemon, task: &Value, before: Value| {
        let response = daemon.client().call(&json!({
            "version":10,"request_id":"plans","kind":"get_task_workflows",
            "id":task["id"],"before":before,
        }));
        assert_eq!(response["kind"], "task_workflows", "{response}");
        response
    };
    assert!(status(&daemon, &task).get("latest_workflow_id").is_none());
    assert_eq!(
        read_workflows(&daemon, &task, Value::Null)["workflows"],
        json!([])
    );

    run(&daemon, &task, "original-plan-run");
    let first_run = running(&daemon, &task);
    let original = json!({"steps":[
        {"id":"inspect","name":"Inspect patch","depends_on":[]},
        {"id":"verify","name":"Verify","depends_on":["inspect"]},
        {"id":"archive","name":"Archive notes","depends_on":["verify"]},
    ]});
    send_workflows(&daemon, &first_run, std::slice::from_ref(&original), true);
    let first_marker = workflow_events(&mut subscriber, &task, 1)[0];
    let first = read_workflows(&daemon, &task, Value::Null);
    let saved_original = &first["workflows"][0];
    assert_eq!(saved_original["id"], first_marker);
    assert_eq!(saved_original["run_id"], first_run["id"]);
    assert!(
        saved_original["reported_at"]
            .as_i64()
            .is_some_and(|time| time > 0)
    );
    assert_eq!(saved_original["plan"], original);

    release(&daemon, &first_run);
    let finished = wait(&daemon, &task, |run| run["phase"]["phase"] == "finished");
    assert_eq!(finished["phase"]["success"], true);
    let first_session = session(&daemon, &task, &first_run);
    assert_eq!(first_session["session_id"], first_run["lead"]["session_id"]);
    let before_revision = status(&daemon, &task);
    let outputs_request = json!({
        "version":10,"request_id":"retained-output","kind":"get_task_outputs","id":task["id"],
    });
    let saved_outputs = daemon.client().call(&outputs_request);
    assert_eq!(
        saved_outputs["outputs"][0]["output"]["name"],
        "retain/patch"
    );
    assert_eq!(
        before_revision["task_report"]["status"]["message"],
        "The patch passed."
    );

    run(&daemon, &before_revision, "revised-plan-run");
    let second_run = running(&daemon, &task);
    assert_ne!(second_run["id"], first_run["id"]);
    let mut revisions = (1..=8)
        .map(|number| {
            json!({"steps":[
                {"id":"verify","name":format!("Review revision {number}"),"depends_on":[]},
                {"id":"inspect","name":"Inspect review notes","depends_on":["verify"]},
            ]})
        })
        .collect::<Vec<_>>();
    revisions.push(json!({"steps":[]}));
    send_workflows(&daemon, &second_run, &revisions, false);
    let markers = workflow_events(&mut subscriber, &task, revisions.len());
    assert!(markers.windows(2).all(|pair| pair[0] < pair[1]));
    let newest = read_workflows(&daemon, &task, Value::Null);
    let newest_records = newest["workflows"].as_array().expect("one bounded page");
    assert_eq!(newest_records.len(), 8);
    assert_eq!(newest_records[0]["id"], markers[8]);
    assert_eq!(newest_records[0]["plan"], json!({"steps":[]}));
    for (record, expected) in newest_records.iter().zip(revisions.iter().rev()) {
        assert_eq!(record["run_id"], second_run["id"]);
        assert_eq!(&record["plan"], expected);
    }
    let older = read_workflows(&daemon, &task, newest["next"].clone());
    assert_eq!(older["workflows"][0]["plan"], revisions[0]);
    assert_eq!(&older["workflows"][1], saved_original);
    assert_eq!(older["workflows"].as_array().expect("older page").len(), 2);
    assert!(older["next"].is_null());
    let unrelated = read_workflows(&daemon, &other, newest["next"].clone());
    assert_eq!(unrelated["workflows"], json!([]));

    release(&daemon, &second_run);
    let finished = wait(&daemon, &task, |run| run["phase"]["phase"] == "finished");
    assert_eq!(finished["phase"]["success"], true);
    drop(subscriber);
    daemon.stop();
    daemon.start();
    let retained = status(&daemon, &task);
    assert_eq!(retained["latest_workflow_id"], markers[8]);
    assert_eq!(retained["task_report"], before_revision["task_report"]);
    assert_eq!(
        retained["latest_output_id"],
        before_revision["latest_output_id"]
    );
    assert_eq!(daemon.client().call(&outputs_request), saved_outputs);
    assert_eq!(read_workflows(&daemon, &task, Value::Null), newest);
    assert_eq!(
        read_workflows(&daemon, &task, newest["next"].clone()),
        older
    );
    assert_eq!(session(&daemon, &task, &first_run), first_session);
    let history = daemon.client().call(&json!({
        "version":10,"request_id":"workflow-runs","kind":"get_executions","id":task["id"],
    }));
    let runs = history["executions"].as_array().expect("run history");
    assert_eq!(
        runs.len(),
        2,
        "recorded dependencies must not schedule work"
    );
    assert!(runs.iter().all(|run| run["phase"]["success"] == true));
    daemon.stop();
}

#[test]
fn early_interactive_report_waits_for_process_registration() {
    let mut daemon = harness();
    let task = create(&daemon, "Register the terminal", [0, 0]);
    let launch=daemon.client().call(&json!({"version":10,"kind":"start_interactive","request_id":"launch","id":task["id"],"provider":"codex","owner_pid":std::process::id()}));
    let id = launch["execution_id"].as_str().unwrap();
    let mut cli = std::process::Command::new(env!("CARGO_BIN_EXE_menda"))
        .args(["task", "update", "Ready"])
        .env("MENDA_EXECUTION_ID", id)
        .env(
            "MENDA_SOCKET",
            daemon.directory.path().join("run/menda.sock"),
        )
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(220));
    assert!(cli.try_wait().unwrap().is_none());
    assert!(status(&daemon, &task)["task_report"].is_null());
    daemon.client().call(&json!({"version":10,"kind":"interactive_started","request_id":"registered","execution_id":id,"pid":std::process::id()}));
    assert!(cli.wait().unwrap().success());
    assert_eq!(
        status(&daemon, &task)["task_report"]["status"]["message"],
        "Ready"
    );
    daemon.stop();
}

#[test]
fn turn_signals_update_attention_before_process_exit() {
    let mut daemon = harness();
    for (expected, event) in [("finished", "turn.completed"), ("failed", "turn.failed")] {
        let task = create(
            &daemon,
            expected,
            if expected == "finished" {
                [0, 0]
            } else {
                [0, 1]
            },
        );
        run(&daemon, &task, &format!("run-{expected}"));
        let execution = running(&daemon, &task);
        assert_eq!(
            status(&daemon, &task)["sessions"][0]["attention"],
            "working"
        );
        fs::write(
            daemon
                .directory
                .path()
                .join(execution["id"].as_str().unwrap())
                .join("turn-signal"),
            event,
        )
        .unwrap();
        let start = Instant::now();
        loop {
            let current = status(&daemon, &task);
            if current["sessions"][0]["attention"] == expected {
                assert_eq!(current["execution"]["phase"]["phase"], "running");
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(8), "missing {event}");
            std::thread::sleep(Duration::from_millis(30));
        }
        release(&daemon, &execution);
        wait(&daemon, &task, |run| run["phase"]["phase"] == "finished");
        assert_eq!(status(&daemon, &task)["sessions"][0]["attention"], expected);
    }
    daemon.stop();
}
#[test]
fn interactive_state_keeps_newer_signals_and_final_exit_status() {
    let mut daemon = harness();
    let task = create(&daemon, "Session status", [0, 0]);
    for (code, state) in [(0, "finished"), (3, "failed")] {
        let launch=daemon.client().call(&json!({"version":10,"kind":"start_interactive","request_id":format!("launch-{code}"),"id":task["id"],"provider":"codex","owner_pid":std::process::id()}));
        let id = &launch["execution_id"];
        daemon.client().call(&json!({"version":10,"kind":"interactive_started","request_id":format!("started-{code}"),"execution_id":id,"pid":std::process::id()}));
        daemon.client().call(&json!({"version":10,"kind":"session_event","request_id":format!("wait-{code}"),"execution_id":id,"state":"waiting"}));
        daemon.client().call(&json!({"version":10,"kind":"session_event","request_id":format!("late-enter-{code}"),"execution_id":id,"state":"working","observed_at":1}));
        assert_eq!(
            status(&daemon, &task)["sessions"][0]["attention"],
            "waiting"
        );
        daemon.client().call(&json!({"version":10,"kind":"interactive_exited","request_id":format!("exit-{code}"),"execution_id":id,"exit_code":code}));
        assert_eq!(status(&daemon, &task)["sessions"][0]["attention"], state);
    }
    daemon.stop();
}

#[test]
fn provider_hook_command_updates_the_interactive_session() {
    let mut daemon = harness();
    let task = create(&daemon, "Review permission", [0, 0]);
    let launch=daemon.client().call(&json!({"version":10,"kind":"start_interactive","request_id":"start","id":task["id"],"provider":"codex","owner_pid":std::process::id()}));
    let id = launch["execution_id"]
        .as_str()
        .expect("interactive execution");
    daemon.client().call(&json!({"version":10,"kind":"interactive_started","request_id":"registered","execution_id":id,"pid":std::process::id()}));
    for state in ["working", "waiting", "idle"] {
        let reply = std::process::Command::new(env!("CARGO_BIN_EXE_menda"))
            .args(["session", "event", state])
            .env("MENDA_EXECUTION_ID", id)
            .env(
                "MENDA_SOCKET",
                daemon.directory.path().join("run/menda.sock"),
            )
            .output()
            .unwrap();
        assert!(reply.status.success(), "{:?}", reply.stderr);
        assert!(reply.stdout.is_empty());
        assert_eq!(status(&daemon, &task)["sessions"][0]["attention"], state);
    }
    let lead = uuid::Uuid::new_v4().to_string();
    let background = uuid::Uuid::new_v4().to_string();
    let signal = |args: &[&str], stdin: &str, expected: &str| {
        use std::io::Write;
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_menda"))
            .args(["session", "event"])
            .args(args)
            .env("MENDA_EXECUTION_ID", id)
            .env(
                "MENDA_SOCKET",
                daemon.directory.path().join("run/menda.sock"),
            )
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(status(&daemon, &task)["sessions"][0]["attention"], expected);
    };
    let completion =
        |thread: &str| json!({"type":"agent-turn-complete","thread-id":thread}).to_string();
    signal(&["working"], "", "working");
    signal(&["idle", &completion(&background)], "", "working");
    signal(
        &["idle", "--bind-session"],
        &json!({"session_id":lead}).to_string(),
        "working",
    );
    signal(&["idle", &completion(&background)], "", "working");
    signal(&["idle", &completion(&lead)], "", "idle");
    daemon.stop();
}

#[test]
fn reported_steps_follow_the_task_across_plan_revisions() {
    let mut daemon = harness();
    let task = create(&daemon, "Track plan progress", [0, 0]);
    run(&daemon, &task, "step-run");
    let execution = running(&daemon, &task);
    let root = daemon
        .directory
        .path()
        .join(execution["id"].as_str().unwrap());
    let graph = || {
        daemon.client().call(
            &json!({"version":10,"request_id":"graph","kind":"get_task_plan","id":task["id"]}),
        )["graph"]
            .clone()
    };
    let advance = |signal: &str, ack: &str| {
        fs::write(root.join(signal), "").unwrap();
        let start = Instant::now();
        while !root.join(ack).exists() {
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "provider failed to acknowledge {signal}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    advance("step-scenario", "checkpoint");
    assert_eq!(
        graph()["states"],
        json!({"build":"done","review":"blocked"})
    );
    let saved = status(&daemon, &task);
    assert_eq!(saved["sessions"][0]["attention"], "waiting");
    let marker = saved["latest_step_event_id"].as_i64().unwrap();
    advance("revise", "revised");
    let revised = graph();
    assert_eq!(revised["workflow"]["revision"], 2);
    assert_eq!(revised["states"], json!({"build":"done","later":"failed"}));
    advance("finish-steps", "steps-done");
    assert_eq!(graph()["states"], json!({"build":"done","later":"done"}));
    assert!(
        status(&daemon, &task)["latest_step_event_id"]
            .as_i64()
            .unwrap()
            > marker
    );
    release(&daemon, &execution);
    assert_eq!(
        wait(&daemon, &task, |r| r["phase"]["phase"] == "finished")["phase"]["success"],
        true
    );
    daemon.stop();
}
