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
    let mut daemon = Daemon::new();
    let provider = daemon.directory.path().join("local codex");
    fs::write(
        &provider,
        r#"#!/usr/bin/env python3
import json, os, pathlib, sys, time, uuid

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
emit(type="thread.started", thread_id=ident)
emit(type="turn.started")
emit(type="item.started", item={"type":"command_execution","command":"fixture work"})
print("fixture stderr", file=sys.stderr, flush=True)
while not (root / "release").exists():
    time.sleep(0.02)
emit(type="item.completed", item={"type":"agent_message","text":"Fixture reply."})
emit(type="turn.completed")
"#,
    )
    .expect("isolated provider script");
    fs::set_permissions(&provider, fs::Permissions::from_mode(0o700))
        .expect("provider permissions");
    fs::write(
        daemon.directory.path().join("menda.conf"),
        format!("agent codex command \"{}\"\n", provider.display()),
    )
    .expect("isolated provider config");
    daemon.start();
    daemon
}

fn create(daemon: &Daemon, request_id: &str, hex: [i32; 2]) -> Value {
    let mut client = daemon.client();
    let project = client.call(&json!({"version":9,"request_id":"project","kind":"register_project","repo_path":daemon.repo_path()}));
    assert_eq!(project["kind"], "project", "{project}");
    let response = client.call(&json!({
        "version":9,"request_id":request_id,"kind":"create_territory_task",
        "project_id":project["project"]["id"], "title":request_id, "hex":hex,
    }));
    assert_eq!(response["kind"], "mutation", "{response}");
    response["change"]["todo"].clone()
}

fn run_request(task: &Value, key: &str, prompt: &str) -> Value {
    json!({"version":9,"request_id":key,"kind":"run","id":task["id"],"expected_revision":task["revision"],"prompt":prompt})
}

fn run(daemon: &Daemon, task: &Value, key: &str) -> Value {
    let response = daemon.client().call(&run_request(task, key, PROMPT));
    assert_eq!(response["kind"], "mutation", "{response}");
    assert_eq!(response["change"]["todo"]["status"], "todo");
    response["change"]["todo"]["execution"].clone()
}

fn status(daemon: &Daemon, task: &Value) -> Value {
    let response = daemon
        .client()
        .call(&json!({"version":9,"request_id":"task","kind":"get_todo","id":task["id"]}));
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
    daemon.client().call(&json!({"version":9,"request_id":"session","kind":"get_run_session","id":task["id"],"execution_id":run["id"]}))
}

fn release(daemon: &Daemon, execution: &Value) {
    let id = execution["id"].as_str().expect("run id");
    fs::write(daemon.directory.path().join(id).join("release"), "").expect("release test provider");
}

#[test]
fn title_only_task_runs_literal_prompt_and_reconnects_with_logs_and_exact_session() {
    let mut daemon = harness();
    let task = create(&daemon, "Check a patch", [0, 0]);
    assert_eq!(task["objective"], "");
    let mut subscriber = daemon.client();
    let before =
        subscriber.call(&json!({"version":9,"request_id":"feed","kind":"subscribe","after":null}));
    assert_eq!(before["kind"], "snapshot");
    let rejected = daemon.client().call(&run_request(&task, "blank", " \n "));
    assert_eq!(rejected["code"], "validation");
    let old_start = daemon.client().call(&json!({"version":9,"request_id":"removed","kind":"start","id":task["id"],"expected_revision":task["revision"]}));
    assert_eq!(old_start["code"], "invalid_request");

    let reserved = run(&daemon, &task, "literal");
    loop {
        let frame = subscriber.receive();
        let events = frame["events"].as_array().expect("updates after snapshot");
        if let Some(queued) = events
            .iter()
            .find(|event| event["event_type"] == "RunQueued")
        {
            assert_eq!(queued["payload"]["todo"]["execution"]["id"], reserved["id"]);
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
        args,
        [
            "--no-daemon",
            "exec",
            "--sandbox",
            "workspace-write",
            "-c",
            "approval_policy=\"never\"",
            "--json",
            "--color",
            "never",
            "-"
        ]
    );

    assert_eq!(session(&daemon, &task, &execution)["code"], "busy");
    let pid = daemon.client().call(&request("ping", "before-close"))["pid"].clone();
    drop(subscriber);
    let mut new_client = daemon.client();
    assert_eq!(new_client.call(&request("ping", "after-close"))["pid"], pid);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let live = new_client.call(&json!({"version":9,"request_id":"live","kind":"read_log","execution_id":execution["id"],"stream":"stdout","offset":0,"limit":4096}));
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
    assert_eq!(replay["change"]["todo"]["execution"]["id"], execution["id"]);

    release(&daemon, &execution);
    let finished = wait(&daemon, &task, |value| {
        value["phase"]["phase"] == "finished"
    });
    assert_eq!(finished["phase"]["success"], true, "{finished}");
    let resumed = session(&daemon, &task, &finished);
    assert_eq!(resumed["kind"], "run_session");
    assert_eq!(resumed["session_id"], execution["lead"]["session_id"]);
    assert_eq!(resumed["directory"], daemon.repo_path());
    let history = new_client
        .call(&json!({"version":9,"request_id":"history","kind":"get_executions","id":task["id"]}));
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
    assert!(status(&daemon, &task)["workflow"].is_null());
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
            "version":9,"request_id":key,"kind":"stop","id":task["id"],"execution_id":execution["id"]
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
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            assert_eq!(interrupted["phase"]["stopped"], false);
            assert_eq!(reply["code"], "busy");
            let current = status(&daemon, &task);
            assert_eq!(
                daemon
                    .client()
                    .call(&run_request(&current, "fenced", PROMPT))["code"],
                "capacity"
            );
        } else {
            assert_eq!(interrupted["phase"]["stopped"], true);
            assert_eq!(reply["session_id"], execution["lead"]["session_id"]);
        }
        assert_eq!(interrupted["id"], execution["id"]);
        daemon.stop();
    }
}
