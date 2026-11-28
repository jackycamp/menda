mod support;

use serde_json::{Value, json};
use std::time::{Duration, Instant};
use support::{Daemon, create, request};

fn simulated(config: &str) -> Daemon {
    let mut daemon = Daemon::new();
    daemon.simulation = true;
    std::fs::write(daemon.directory.path().join("menda.conf"), config).expect("fixture settings");
    daemon.start();
    daemon
}
fn task(daemon: &Daemon, id: &Value) -> Value {
    daemon
        .client()
        .call(&json!({"version":8,"request_id":"read","kind":"get_todo","id":id}))["todo"]
        .clone()
}
fn saved(daemon: &Daemon) -> Value {
    daemon.client().call(&create(daemon, "create"))["change"]["todo"].clone()
}
fn start(daemon: &Daemon, todo: &Value, scenario: &str) -> Value {
    daemon.client().call(&json!({"version":8,"request_id":"start","kind":"start","id":todo["id"],"expected_revision":todo["revision"],"scenario":scenario}))
}
fn wait(daemon: &Daemon, id: &Value, status: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let todo = task(daemon, id);
        if todo["status"] == status {
            return todo;
        }
        assert!(Instant::now() < deadline, "did not reach {status}: {todo}");
        std::thread::sleep(Duration::from_millis(20));
    }
}
fn history(daemon: &Daemon, id: &Value) -> Vec<Value> {
    daemon
        .client()
        .call(&json!({"version":8,"request_id":"history","kind":"get_history","id":id}))["attempts"]
        .as_array()
        .expect("history")
        .clone()
}
fn act(daemon: &Daemon, todo: &Value, kind: &str, fields: Value) -> Value {
    let mut value = json!({"version":8,"request_id":format!("action-{}",uuid::Uuid::new_v4()),"kind":kind,"id":todo["id"],"expected_revision":todo["revision"]});
    value
        .as_object_mut()
        .expect("request")
        .extend(fields.as_object().expect("fields").clone());
    daemon.client().call(&value)
}
fn approve(daemon: &Daemon, todo: &Value) -> Value {
    act(
        daemon,
        todo,
        "approve",
        json!({"review_token":todo["workflow"]["phase"]["review_token"]}),
    )
}

#[test]
fn happy_simulation_waits_for_approval_and_uses_separate_durable_attempts() {
    let mut daemon = simulated("");
    let todo = saved(&daemon);
    let started = start(&daemon, &todo, "happy");
    assert_eq!(started["kind"], "mutation");
    assert_eq!(started["change"]["todo"]["workflow"]["simulated"], true);
    let ready = wait(&daemon, &todo["id"], "needs_review");
    assert_eq!(daemon.client().call(&json!({"version":8,"request_id":"start","kind":"start","id":todo["id"],"expected_revision":todo["revision"],"scenario":"happy"})),started);
    assert_eq!(
        act(&daemon, &ready, "start", json!({"scenario":"happy"}))["code"],
        "invalid_state"
    );
    assert_eq!(
        act(&daemon, &ready, "approve", json!({"review_token":"stale"}))["code"],
        "workflow"
    );
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(task(&daemon, &todo["id"])["status"], "needs_review");
    let attempts = history(&daemon, &todo["id"]);
    assert_eq!(attempts.len(), 4);
    assert_eq!(
        attempts[0]["session_id"], attempts[3]["session_id"],
        "Lead context reused within one task"
    );
    assert_ne!(
        attempts[1]["session_id"], attempts[2]["session_id"],
        "independent review session"
    );
    for attempt in &attempts {
        assert!(
            attempt["session_id"]
                .as_str()
                .expect("session")
                .starts_with("sim-")
        );
        let relative = attempt["artifact_path"].as_str().expect("artifact");
        let bytes = std::fs::read(daemon.directory.path().join(relative))
            .expect("retained fixture artifact");
        let artifact: Value = serde_json::from_slice(&bytes).expect("result JSON");
        assert_eq!(artifact["simulated"], true);
    }
    let approved = approve(&daemon, &ready);
    assert_eq!(approved["change"]["todo"]["status"], "completed");
    assert_eq!(
        history(&daemon, &todo["id"]).len(),
        4,
        "approval launches no additional agent"
    );
    assert!(
        std::fs::read_dir(daemon.directory.path().join("worktrees"))
            .expect("worktrees")
            .next()
            .is_none()
    );
    daemon.start();
    daemon.expect_redundant_start_exit();
    daemon.stop();
}

#[test]
fn human_changes_revisit_assessment_and_require_a_new_review_token() {
    let mut daemon = simulated("");
    let todo = saved(&daemon);
    start(&daemon, &todo, "happy");
    let ready = wait(&daemon, &todo["id"], "needs_review");
    let previous = history(&daemon, &todo["id"]);
    let path = daemon
        .directory
        .path()
        .join(previous[0]["artifact_path"].as_str().expect("artifact"));
    let original = std::fs::read(&path).expect("artifact bytes");
    assert_eq!(
        act(&daemon, &ready, "request_changes", json!({"feedback":" "}))["code"],
        "workflow"
    );
    let feedback = act(
        &daemon,
        &ready,
        "request_changes",
        json!({"feedback":"Add the empty-name example"}),
    );
    assert_eq!(
        feedback["change"]["todo"]["workflow"]["phase"]["step"],
        "assess"
    );
    let next = wait(&daemon, &todo["id"], "needs_review");
    assert_eq!(next["workflow"]["revision_round"], 1);
    assert_eq!(
        next["workflow"]["feedback_history"][0],
        "Add the empty-name example"
    );
    assert_ne!(
        next["workflow"]["phase"]["review_token"],
        ready["workflow"]["phase"]["review_token"]
    );
    assert_eq!(
        act(
            &daemon,
            &next,
            "approve",
            json!({"review_token":ready["workflow"]["phase"]["review_token"]})
        )["code"],
        "workflow"
    );
    let attempts = history(&daemon, &todo["id"]);
    assert_eq!(attempts.len(), 8);
    assert_ne!(attempts[2]["session_id"], attempts[6]["session_id"]);
    assert_eq!(std::fs::read(path).expect("historical artifact"), original);
    assert_eq!(
        approve(&daemon, &next)["change"]["todo"]["status"],
        "completed"
    );
    daemon.stop();
}
#[test]
fn clarification_requires_a_recorded_answer_and_explicit_resume() {
    let mut daemon = simulated("");
    let todo = saved(&daemon);
    start(&daemon, &todo, "clarification");
    let blocked = wait(&daemon, &todo["id"], "blocked");
    assert_eq!(
        act(&daemon, &blocked, "resume", json!({}))["code"],
        "workflow"
    );
    let answered = act(
        &daemon,
        &blocked,
        "respond",
        json!({"response":"Use Hello"}),
    )["change"]["todo"]
        .clone();
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(task(&daemon, &todo["id"])["status"], "blocked");
    assert_eq!(history(&daemon, &todo["id"]).len(), 1);
    act(&daemon, &answered, "resume", json!({}));
    let ready = wait(&daemon, &todo["id"], "needs_review");
    assert!(
        ready["workflow"]["plan"]["assignment"]
            .as_str()
            .expect("assignment")
            .contains("Use Hello")
    );
    assert_eq!(history(&daemon, &todo["id"]).len(), 5);
    daemon.stop();
}
#[test]
fn missing_verification_and_exhausted_revision_budget_block_instead_of_completing() {
    for (scenario, config, reason) in [
        ("missing_verification", "", "verification"),
        (
            "exhaust_revisions",
            "max_review_iterations 1\n",
            "budget exhausted",
        ),
    ] {
        let mut daemon = simulated(config);
        let todo = saved(&daemon);
        start(&daemon, &todo, scenario);
        let blocked = wait(&daemon, &todo["id"], "blocked");
        assert!(
            blocked["workflow"]["phase"]["reason"]
                .as_str()
                .expect("reason")
                .contains(reason)
        );
        assert_eq!(
            act(&daemon, &blocked, "resume", json!({}))["code"],
            "workflow"
        );
        assert_eq!(
            act(
                &daemon,
                &blocked,
                "approve",
                json!({"review_token":"anything"})
            )["code"],
            "workflow"
        );
        let prior = history(&daemon, &todo["id"]);
        daemon.stop();
        daemon.start();
        assert_eq!(task(&daemon, &todo["id"])["status"], "blocked");
        assert_eq!(history(&daemon, &todo["id"]), prior);
        daemon.stop();
    }
}
#[test]
fn safe_retry_and_review_revision_scenarios_preserve_counters() {
    for (scenario, config, retries, rounds) in [
        ("safe_retry", "max_process_retries 1\n", 1, 0),
        ("review_changes", "", 0, 1),
    ] {
        let mut daemon = simulated(config);
        let todo = saved(&daemon);
        start(&daemon, &todo, scenario);
        let ready = wait(&daemon, &todo["id"], "needs_review");
        assert_eq!(ready["workflow"]["process_retries_used"], retries);
        assert_eq!(ready["workflow"]["revision_round"], rounds);
        daemon.stop();
        daemon.start();
        assert_eq!(task(&daemon, &todo["id"])["workflow"], ready["workflow"]);
        daemon.stop();
    }
}
#[test]
fn crash_records_interrupted_attempt_and_requires_manual_resume() {
    let mut daemon = simulated("");
    let todo = saved(&daemon);
    start(&daemon, &todo, "happy");
    let running = wait(&daemon, &todo["id"], "running");
    assert_eq!(running["workflow"]["phase"]["step"], "plan");
    daemon.crash();
    daemon.start();
    let interrupted = task(&daemon, &todo["id"]);
    assert_eq!(interrupted["status"], "blocked");
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(history(&daemon, &todo["id"]).len(), 1);
    assert_eq!(
        history(&daemon, &todo["id"])[0]["result"]["status"],
        "interrupted"
    );
    act(&daemon, &interrupted, "resume", json!({}));
    wait(&daemon, &todo["id"], "needs_review");
    daemon.stop();
}
#[test]
fn production_never_dispatches_simulated_work_and_mode_mismatches_do_not_start_another_writer() {
    let mut daemon = Daemon::new();
    std::fs::write(
        daemon.directory.path().join("menda.conf"),
        "worktree_directory worktrees\nagent codex command /missing/provider-trap\nagent claude command /missing/provider-trap\n",
    )
    .expect("isolated worktrees");
    daemon.start();
    let todo = saved(&daemon);
    let refused = start(&daemon, &todo, "happy");
    assert_eq!(refused["code"], "consent_required", "{refused}");
    let unchanged = task(&daemon, &todo["id"]);
    assert_eq!(unchanged["status"], "todo");
    for field in ["checkout", "managed", "workflow", "execution", "production"] {
        assert!(
            unchanged.get(field).is_none(),
            "unauthorized Start created {field}"
        );
    }
    assert!(history(&daemon, &todo["id"]).is_empty());
    let database = rusqlite::Connection::open(daemon.directory.path().join("menda.db"))
        .expect("isolated database");
    let count: i64 = database
        .query_row("SELECT count(*) FROM executions", [], |row| row.get(0))
        .expect("no provider invocations");
    assert_eq!(count, 0);
    let pid = daemon.client().call(&request("ping", "pid"))["pid"].clone();
    daemon.simulation = true;
    let output = daemon
        .cli(&request("ping", "mismatch"))
        .wait_with_output()
        .expect("mismatched CLI");
    daemon.simulation = false;
    assert!(!output.status.success());
    assert_eq!(
        daemon.client().call(&request("ping", "still-owned"))["pid"],
        pid
    );
    daemon.stop();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_mendad"))
        .args(["--simulate", "--data-dir"])
        .arg(daemon.directory.path())
        .output()
        .expect("mode mismatch");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("mode mismatch"));
}
