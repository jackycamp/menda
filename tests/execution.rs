mod support;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use support::{Daemon, PROTOCOL_VERSION, create, request};

fn fixture(timeout: u32) -> Daemon {
    let mut daemon = Daemon::new();
    daemon.fixture_execution = true;
    fs::write(daemon.directory.path().join("menda.conf"),format!("worktree_directory worktrees\nstep_timeout_seconds {timeout}\nagent codex command /missing/provider-trap\nagent claude command /missing/provider-trap\n")).expect("isolated fixture config");
    daemon.start();
    assert_eq!(
        daemon.client().call(&request("ping", "ready"))["mode"],
        "fixture_execution"
    );
    daemon
}
fn get(daemon: &Daemon, id: &Value) -> Value {
    daemon
        .client()
        .call(&json!({"version":PROTOCOL_VERSION,"request_id":"read","kind":"get_todo","id":id}))["todo"]
        .clone()
}
fn start(daemon: &Daemon, scenario: &str) -> Value {
    let mut creation = create(daemon, "create");
    if scenario == "stdin_stall" {
        creation["draft"]["objective"] = json!("x".repeat(60000));
    }
    let saved = daemon.client().call(&creation);
    let task = &saved["change"]["todo"];
    let response=daemon.client().call(&json!({"version":PROTOCOL_VERSION,"request_id":"start","kind":"start_fixture","id":task["id"],"expected_revision":task["revision"],"scenario":scenario}));
    assert_eq!(response["kind"], "mutation", "{response}");
    response["change"]["todo"].clone()
}
fn wait(daemon: &Daemon, id: &Value, predicate: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let task = get(daemon, id);
        if predicate(&task) {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "fixture did not reach state: {task}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
fn finished(daemon: &Daemon, id: &Value) -> Value {
    wait(daemon, id, |t| {
        t["execution"]["phase"]["phase"] == "finished"
    })
}
fn running(daemon: &Daemon, id: &Value) -> Value {
    wait(daemon, id, |t| {
        t["execution"]["phase"]["phase"] == "running"
    })
}
fn path(task: &Value) -> PathBuf {
    PathBuf::from(task["managed"]["path"].as_str().expect("managed path"))
}
fn artifacts(task: &Value) -> PathBuf {
    PathBuf::from(
        task["execution"]["spec"]["artifacts"]
            .as_str()
            .expect("artifacts"),
    )
}
fn wait_file(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !path.exists() {
        assert!(Instant::now() < deadline, "missing {}", path.display());
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn cancel(daemon: &Daemon, task: &Value) -> Value {
    daemon.client().call(&json!({"version":PROTOCOL_VERSION,"request_id":"cancel","kind":"cancel","id":task["id"],"expected_revision":task["revision"]}))
}
fn reservation_count(daemon: &Daemon) -> i64 {
    rusqlite::Connection::open(daemon.directory.path().join("menda.db"))
        .expect("fixture DB")
        .query_row("SELECT count(*) FROM workspace_reservations", [], |r| {
            r.get(0)
        })
        .expect("reservations")
}
fn process_live(pid: u32) -> bool {
    let output = std::process::Command::new("/bin/ps")
        .args(["-p", &pid.to_string(), "-o", "stat="])
        .output()
        .expect("process observation");
    let status = String::from_utf8_lossy(&output.stdout);
    !status.trim().is_empty() && !status.trim().starts_with('Z')
}
fn kill_fixture_group(task: &Value) {
    if let Some(group) = task["execution"]["process"]["group"]
        .as_i64()
        .and_then(|id| rustix::process::Pid::from_raw(id as i32))
    {
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    }
}
#[test]
fn fixture_writes_evidence_streams_logs_and_finishes_without_production_done() {
    let mut daemon = fixture(10);
    let cli = daemon
        .cli(&request("ping", "fixture-cli"))
        .wait_with_output()
        .expect("fixture CLI handshake");
    assert!(
        cli.status.success(),
        "{}",
        String::from_utf8_lossy(&cli.stderr)
    );
    daemon.start();
    daemon.expect_redundant_start_exit();
    let task = start(&daemon, "happy");
    let done = finished(&daemon, &task["id"]);
    assert_eq!(done["status"], "blocked");
    assert_eq!(done["execution"]["phase"]["success"], true, "{done}");
    assert!(done.get("workflow").is_none());
    assert_eq!(
        fs::read(path(&done).join("fixture-prompt.json")).expect("stdin evidence"),
        done["execution"]["spec"]["prompt"]
            .as_str()
            .expect("prompt")
            .as_bytes()
    );
    for stream in ["stdout", "stderr"] {
        let response=daemon.client().call(&json!({"version":PROTOCOL_VERSION,"request_id":format!("log-{stream}"),"kind":"read_log","execution_id":done["execution"]["id"],"stream":stream,"offset":0,"limit":64}));
        assert_eq!(response["kind"], "log", "{response}");
        assert!(response["next_offset"].as_u64().expect("offset") <= 64);
        assert!(response["text"].as_str().expect("log").contains("FIXTURE"));
    }
    let excessive=daemon.client().call(&json!({"version":PROTOCOL_VERSION,"request_id":"oversized-read","kind":"read_log","execution_id":done["execution"]["id"],"stream":"stdout","offset":0,"limit":65536}));
    assert_eq!(excessive["code"], "log");
    assert!(artifacts(&done).join("final.json").is_file());
    let history = daemon.client().call(
        &json!({"version":PROTOCOL_VERSION,"request_id":"executions","kind":"get_executions","id":done["id"]}),
    );
    assert_eq!(history["executions"].as_array().expect("history").len(), 1);
    let retry=daemon.client().call(&json!({"version":PROTOCOL_VERSION,"request_id":"start","kind":"start_fixture","id":task["id"],"expected_revision":1,"scenario":"happy"}));
    assert_eq!(
        retry["change"]["todo"]["execution"]["id"],
        done["execution"]["id"]
    );
    assert_eq!(reservation_count(&daemon), 1);
    daemon.stop();
}
#[test]
fn running_fixture_is_responsive_and_cancel_stops_term_resistant_descendants() {
    let mut daemon = fixture(20);
    let task = start(&daemon, "child");
    let active = running(&daemon, &task["id"]);
    wait_file(&path(&active).join("fixture-descendant.pid"));
    let child: u32 = fs::read_to_string(path(&active).join("fixture-descendant.pid"))
        .expect("child PID")
        .parse()
        .expect("numeric PID");
    assert!(process_live(child));
    let before = fs::read(artifacts(&active).join("stdout.log")).expect("streamed stdout");
    assert!(!before.is_empty());
    assert!(
        fs::metadata(artifacts(&active).join("stderr.log"))
            .expect("stderr")
            .len()
            > 0
    );
    let began = Instant::now();
    assert_eq!(
        daemon.client().call(&request("ping", "responsive"))["kind"],
        "pong"
    );
    assert!(began.elapsed() < Duration::from_secs(1));
    let response = cancel(&daemon, &active);
    assert_eq!(response["change"]["todo"]["status"], "cancelling");
    let duplicate = cancel(&daemon, &active);
    assert_eq!(duplicate, response, "same cancel request must replay");
    let done = wait(&daemon, &task["id"], |t| t["status"] == "cancelled");
    assert_eq!(done["execution"]["phase"]["stopped"], true, "{done}");
    assert!(!process_live(child));
    assert!(path(&done).join("fixture-output.txt").exists());
    assert!(artifacts(&done).join("stdout.log").exists());
    assert_eq!(reservation_count(&daemon), 0);
    daemon.stop();
    daemon.start();
    assert_eq!(
        get(&daemon, &task["id"])["status"],
        "cancelled",
        "workspace reconciliation must preserve terminal cancellation"
    );
    daemon.stop();
}
#[test]
fn timeout_stdin_stall_flood_and_bad_results_are_controlled_without_retry() {
    for scenario in [
        "ignore_term",
        "stdin_stall",
        "flood",
        "malformed",
        "missing",
        "oversized",
        "nonzero",
    ] {
        let mut daemon = fixture(1);
        let task = start(&daemon, scenario);
        let done = finished(&daemon, &task["id"]);
        assert_eq!(done["status"], "blocked", "{scenario}: {done}");
        assert_eq!(
            done["execution"]["phase"]["success"], false,
            "{scenario}: {done}"
        );
        assert_eq!(
            done["execution"]["phase"]["stopped"], true,
            "{scenario}: {done}"
        );
        let total = fs::metadata(artifacts(&done).join("stdout.log"))
            .expect("stdout")
            .len()
            + fs::metadata(artifacts(&done).join("stderr.log"))
                .expect("stderr")
                .len();
        assert!(total <= 1024 * 1024, "log quota must cap bytes");
        let id = done["execution"]["id"].clone();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(get(&daemon, &task["id"])["execution"]["id"], id);
        assert_eq!(reservation_count(&daemon), 1);
        daemon.stop();
    }
}
#[test]
fn leader_exit_does_not_finalize_until_the_surviving_group_is_stopped() {
    let mut daemon = fixture(10);
    let task = start(&daemon, "leader_exits");
    let done = finished(&daemon, &task["id"]);
    assert_eq!(done["execution"]["phase"]["stopped"], true, "{done}");
    assert_eq!(done["execution"]["phase"]["success"], false);
    assert!(
        done["execution"]["phase"]["reason"]
            .as_str()
            .expect("reason")
            .contains("descendants"),
        "{done}"
    );
    if let Ok(pid) = fs::read_to_string(path(&done).join("fixture-descendant.pid")) {
        assert!(!process_live(pid.parse().expect("PID")));
    }
    daemon.stop();
}
#[test]
fn cancellation_wins_over_late_output_and_plausible_success() {
    let mut daemon = fixture(10);
    let task = start(&daemon, "late_output");
    let active = running(&daemon, &task["id"]);
    wait_file(&path(&active).join("fixture-prompt.json"));
    let response = cancel(&daemon, &active);
    assert_eq!(response["kind"], "mutation");
    let done = wait(&daemon, &task["id"], |t| t["status"] == "cancelled");
    assert_eq!(done["execution"]["phase"]["success"], false);
    assert_eq!(done["execution"]["cancellation_requested"], true);
    assert!(
        fs::read_to_string(artifacts(&done).join("stdout.log"))
            .expect("late logs")
            .contains("late output")
    );
    assert!(
        artifacts(&done).join("fixture-result.json").exists(),
        "late plausible success must not override cancellation"
    );
    daemon.stop();
}
#[test]
fn restart_fences_a_surviving_group_and_never_signals_or_launches_replacement() {
    let mut daemon = fixture(30);
    let task = start(&daemon, "child");
    let active = running(&daemon, &task["id"]);
    wait_file(&path(&active).join("fixture-descendant.pid"));
    let child: u32 = fs::read_to_string(path(&active).join("fixture-descendant.pid"))
        .expect("child PID")
        .parse()
        .expect("PID");
    daemon.crash();
    daemon.start();
    let recovered = get(&daemon, &task["id"]);
    assert_eq!(recovered["status"], "blocked");
    assert_eq!(recovered["execution"]["phase"]["phase"], "interrupted");
    assert_eq!(recovered["execution"]["id"], active["execution"]["id"]);
    std::thread::sleep(Duration::from_millis(250));
    assert!(
        process_live(child),
        "startup must not signal an integer PID/group from disk"
    );
    assert_eq!(reservation_count(&daemon), 1);
    let resume=daemon.client().call(&json!({"version":PROTOCOL_VERSION,"request_id":"resume","kind":"resume","id":task["id"],"expected_revision":recovered["revision"]}));
    assert_eq!(resume["code"], "invalid_request");
    kill_fixture_group(&active);
    daemon.stop();
}
#[test]
fn clean_shutdown_stops_owned_group_and_records_manual_recovery_without_cancellation() {
    let mut daemon = fixture(30);
    let task = start(&daemon, "child");
    let active = running(&daemon, &task["id"]);
    wait_file(&path(&active).join("fixture-descendant.pid"));
    let child: u32 = fs::read_to_string(path(&active).join("fixture-descendant.pid"))
        .expect("child PID")
        .parse()
        .expect("PID");
    daemon.stop();
    assert!(!process_live(child));
    daemon.start();
    let recovered = get(&daemon, &task["id"]);
    assert_eq!(recovered["status"], "blocked");
    assert_eq!(recovered["execution"]["cancellation_requested"], false);
    assert!(
        recovered["execution"]["phase"]["reason"]
            .as_str()
            .expect("reason")
            .contains("shutdown")
    );
    assert_eq!(reservation_count(&daemon), 1);
    daemon.stop();
}
#[test]
fn process_metadata_or_final_state_write_failure_never_replays_the_invocation() {
    for event in ["ExecutionStarted", "ExecutionFinished"] {
        let mut daemon = fixture(5);
        let db = rusqlite::Connection::open(daemon.directory.path().join("menda.db"))
            .expect("fixture DB");
        db.execute_batch(&format!("CREATE TRIGGER fail_execution BEFORE INSERT ON events WHEN NEW.event_type='{event}' BEGIN SELECT RAISE(ABORT,'injected interruption'); END;")).expect("fault injection");
        let task = start(&daemon, "happy");
        let observed = if event == "ExecutionStarted" {
            finished(&daemon, &task["id"])
        } else {
            running(&daemon, &task["id"])
        };
        wait_file(&artifacts(&observed).join("final.json"));
        if event == "ExecutionStarted" {
            assert!(
                observed["execution"]["phase"]["reason"]
                    .as_str()
                    .expect("reason")
                    .contains("ownership metadata")
            );
        }
        db.execute_batch("DROP TRIGGER fail_execution")
            .expect("remove injection");
        daemon.crash();
        daemon.start();
        let recovered = get(&daemon, &task["id"]);
        assert_eq!(recovered["status"], "blocked");
        assert_eq!(recovered["execution"]["id"], task["execution"]["id"]);
        if event == "ExecutionFinished" {
            assert_eq!(recovered["execution"]["phase"]["phase"], "interrupted");
        }
        daemon.stop();
    }
}

#[test]
fn fixture_capacity_and_typed_mode_boundary_do_not_dispatch_arbitrary_commands() {
    let mut daemon = fixture(20);
    let first = start(&daemon, "slow");
    let active = running(&daemon, &first["id"]);
    let second = daemon.client().call(&create(&daemon, "second-create"))["change"]["todo"].clone();
    let denied=daemon.client().call(&json!({"version":PROTOCOL_VERSION,"request_id":"second-start","kind":"start_fixture","id":second["id"],"expected_revision":second["revision"]}));
    assert_eq!(denied["code"], "capacity");
    assert_eq!(get(&daemon, &second["id"])["status"], "todo");
    let arbitrary=daemon.client().call(&json!({"version":PROTOCOL_VERSION,"request_id":"arbitrary","kind":"start_fixture","id":second["id"],"expected_revision":second["revision"],"executable":"/bin/sh","arguments":["-c","touch forbidden"]}));
    assert_eq!(arbitrary["code"], "invalid_request");
    assert_eq!(cancel(&daemon, &active)["kind"], "mutation");
    wait(&daemon, &first["id"], |t| t["status"] == "cancelled");
    daemon.stop();
}

#[test]
fn failed_metadata_and_finalization_fence_dispatch_even_after_artifacts_move_and_cancel() {
    for move_artifacts in [false, true] {
        let mut daemon = fixture(10);
        let connection = rusqlite::Connection::open(daemon.directory.path().join("menda.db"))
            .expect("fixture database");
        connection.execute_batch("CREATE TRIGGER fail_dispatch_writes BEFORE INSERT ON events WHEN NEW.event_type IN ('ExecutionStarted','ExecutionFinished') BEGIN SELECT RAISE(ABORT,'both dispatch writes interrupted'); END;").expect("inject both failures");
        let task = start(&daemon, "happy");
        let original = artifacts(&task);
        wait_file(&original.join("final.json"));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if fs::read_to_string(daemon.directory.path().join("test-daemon-0.log"))
                .unwrap_or_default()
                .contains("dispatch stopped")
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "supervisor did not enter fail-closed dispatch state"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let manifest = fs::read(original.join("final.json")).expect("first retained manifest");
        let first: Value = serde_json::from_slice(&manifest).expect("manifest JSON");
        assert!(
            first["observed_outcome"]["reason"]
                .as_str()
                .expect("metadata failure")
                .contains("ownership metadata"),
            "runner must already have spawned before failing metadata persistence"
        );
        let retained = if move_artifacts {
            let retained = original.with_file_name("retained-first-attempt");
            fs::rename(&original, &retained).expect("retain artifacts aside");
            retained
        } else {
            original.clone()
        };
        connection
            .execute_batch("DROP TRIGGER fail_dispatch_writes")
            .expect("restore database writes");
        let unrelated=daemon.client().call(&json!({"version":PROTOCOL_VERSION,"request_id":"wake-unrelated","kind":"register_project","repo_path":daemon.repo_path()}));
        assert_eq!(unrelated["kind"], "project");
        let latest = get(&daemon, &task["id"]);
        assert_eq!(latest["execution"]["phase"]["phase"], "launch_intended");
        assert_eq!(
            cancel(&daemon, &latest)["change"]["todo"]["status"],
            "cancelling"
        );
        daemon.client().call(&request("ping", "after-cancel-wake"));
        std::thread::sleep(Duration::from_millis(300));
        let fenced = get(&daemon, &task["id"]);
        assert_eq!(
            fenced["execution"]["phase"]["phase"], "cancelling",
            "later wakes cannot reinterpret an earlier attempt as a safe pre-spawn failure"
        );
        assert!(fenced["execution"]["process"].is_null());
        assert_eq!(fenced["execution"]["id"], task["execution"]["id"]);
        assert_eq!(
            fs::read(retained.join("final.json")).expect("unchanged first manifest"),
            manifest,
            "no attempt may replace retained evidence"
        );
        if move_artifacts {
            assert!(
                !original.exists(),
                "artifact absence must not permit replacement spawn"
            );
        }
        assert_eq!(
            reservation_count(&daemon),
            1,
            "uncertain ownership cannot be released by a second runner pass"
        );
        let second =
            daemon.client().call(&create(&daemon, "capacity-create"))["change"]["todo"].clone();
        let denied=daemon.client().call(&json!({"version":PROTOCOL_VERSION,"request_id":"capacity-start","kind":"start_fixture","id":second["id"],"expected_revision":second["revision"]}));
        assert_eq!(denied["code"], "capacity");
        daemon.stop();
        daemon.start();
        let recovered = get(&daemon, &task["id"]);
        assert_eq!(recovered["execution"]["phase"]["phase"], "interrupted");
        assert_eq!(recovered["execution"]["cancellation_requested"], true);
        assert_eq!(reservation_count(&daemon), 1);
        assert_eq!(
            fs::read(retained.join("final.json")).expect("evidence after restart"),
            manifest
        );
        daemon.stop();
    }
}
