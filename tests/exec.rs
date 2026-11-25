mod support;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};
use support::{Daemon, create, request};
fn fixture(scenario: &str) -> Daemon {
    let mut daemon = Daemon::new();
    let root = daemon.directory.path();
    let script = root.join("explicit-native-fixture.py");
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/native_codex_fixture.py"),
        &script,
    )
    .expect("copy explicit test executable");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).expect("fixture executable");
    fs::create_dir(root.join("artifacts")).expect("private artifact root");
    fs::set_permissions(root.join("artifacts"), fs::Permissions::from_mode(0o700))
        .expect("private artifacts");
    fs::write(root.join("artifacts/native-scenario"), scenario).expect("explicit test scenario");
    fs::write(root.join("menda.conf"),format!("agent codex command {}\nagent claude command /missing/unused-claude\nstep_timeout_seconds 20\nmax_review_iterations 1\nresume_sessions yes\n",script.display())).expect("explicit fixture selection");
    daemon.start();
    daemon
}
fn get(daemon: &Daemon, id: &Value) -> Value {
    daemon
        .client_with_timeout(Duration::from_secs(10))
        .call(&json!({"version":8,"kind":"get_todo","request_id":"read","id":id}))["todo"]
        .clone()
}
fn save(daemon: &Daemon) -> Value {
    let response = daemon.client().call(&create(daemon, "create"));
    assert_eq!(response["kind"], "mutation", "{response}");
    response["change"]["todo"].clone()
}
fn start(daemon: &Daemon, task: &Value, new: bool) -> Value {
    let request = json!({"version":8,"kind":"start","request_id":"start","id":task["id"],"expected_revision":task["revision"],"consent":true,"choice":if new{json!({"mode":"new_branch","name":"task/greeting"})}else{json!({"mode":"current"})}});
    let response = daemon
        .client_with_timeout(Duration::from_secs(10))
        .call(&request);
    assert_eq!(response["kind"], "mutation", "{response}");
    assert_eq!(
        daemon.client().call(&request),
        response,
        "Start retry is cached"
    );
    response["change"]["todo"].clone()
}
fn wait(daemon: &Daemon, id: &Value, predicate: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let task = get(daemon, id);
        if predicate(&task) {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "native fixture did not reach expected state: {task}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
fn ready(daemon: &Daemon, id: &Value) -> Value {
    wait(daemon, id, |t| {
        t["status"] == "needs_review" || t["status"] == "blocked"
    })
}
fn count(daemon: &Daemon, table: &str) -> i64 {
    rusqlite::Connection::open(daemon.directory.path().join("menda.db"))
        .expect("test DB")
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .expect("count")
}
fn approve(daemon: &Daemon, task: &Value, id: &str) -> Value {
    daemon.client_with_timeout(Duration::from_secs(10)).call(&json!({"version":8,"kind":"approve_snapshot","request_id":id,"id":task["id"],"expected_revision":task["revision"],"snapshot_id":task["production"]["pending_snapshot"]}))
}
fn review(daemon: &Daemon, task: &Value, snapshot: &Value) -> String {
    let mut offset = 0;
    let mut text = String::new();
    loop {
        let response=daemon.client_with_timeout(Duration::from_secs(10)).call(&json!({"version":8,"kind":"read_snapshot","request_id":"review-page","id":task["id"],"snapshot_id":snapshot,"offset":offset,"limit":4096}));
        assert_eq!(response["kind"], "review_page", "{response}");
        text.push_str(response["page"]["text"].as_str().expect("review text"));
        if response["page"]["eof"] == true {
            return text;
        }
        offset = response["page"]["next_offset"]
            .as_u64()
            .expect("next offset");
    }
}
fn git(repo: &str, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .expect("fixture Git");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("Git UTF8")
        .trim()
        .into()
}
#[test]
fn native_current_and_new_complete_only_after_exact_retained_snapshot_approval() {
    for new in [false, true] {
        let mut daemon = fixture("happy");
        let repo = daemon.repo_path();
        fs::write(
            Path::new(&repo).join("original-untracked"),
            b"user bytes\0\xff",
        )
        .expect("original work");
        let task = save(&daemon);
        let started = start(&daemon, &task, new);
        assert_eq!(started["workflow"]["simulated"], false);
        assert_eq!(started["workflow"]["lead_session_id"], "");
        let ready = ready(&daemon, &task["id"]);
        assert_eq!(ready["status"], "needs_review", "{ready}");
        assert_eq!(count(&daemon, "workspace_reservations"), 1);
        let history = daemon.client().call(
            &json!({"version":8,"kind":"get_executions","request_id":"history","id":task["id"]}),
        );
        let history = history["executions"].as_array().expect("native history");
        assert_eq!(history.len(), 4);
        let steps: Vec<_> = history
            .iter()
            .map(|e| e["contract"]["contract"]["step"].as_str().expect("role"))
            .collect();
        assert_eq!(steps, ["plan", "implement", "review", "assess"]);
        for execution in history {
            assert_eq!(execution["fixture"], false);
            assert!(execution["native_result"]["session_id"].as_str().is_some());
            assert_eq!(execution["phase"]["stopped"], true);
        }
        assert_eq!(
            history[0]["native_result"]["session_id"],
            history[3]["native_result"]["session_id"]
        );
        assert_ne!(
            history[1]["native_result"]["session_id"],
            history[2]["native_result"]["session_id"]
        );
        let snapshot = ready["production"]["pending_snapshot"].clone();
        let report = review(&daemon, &ready, &snapshot);
        for part in [
            "Add a greeting",
            "Added greeting",
            "Independent review",
            "python3 -m unittest",
            "Task untracked changes",
        ] {
            assert!(report.contains(part), "missing {part}: {report}");
        }
        assert!(report.contains("original-untracked"));
        assert_eq!(
            git(&repo, &["branch", "--show-current"]),
            if new { "task/greeting" } else { "main" }
        );
        daemon.stop();
        daemon.start();
        let restored = get(&daemon, &task["id"]);
        assert_eq!(restored["status"], "needs_review");
        assert_eq!(restored["production"]["pending_snapshot"], snapshot);
        let approved = approve(&daemon, &restored, "approve");
        assert_eq!(
            approved["change"]["todo"]["status"], "completed",
            "{approved}"
        );
        assert_eq!(count(&daemon, "workspace_reservations"), 0);
        assert_eq!(count(&daemon, "approval_decisions"), 1);
        assert_eq!(review(&daemon, &restored, &snapshot), report);
        fs::write(Path::new(&repo).join("greeting.py"), b"later edit\n").expect("later source");
        assert_eq!(review(&daemon, &restored, &snapshot), report);
        assert_eq!(
            fs::read(Path::new(&repo).join("original-untracked")).expect("original bytes"),
            b"user bytes\0\xff"
        );
        assert_eq!(
            approve(&daemon, &restored, "stale-second-client")["code"],
            "stale_revision"
        );
    }
}
#[test]
fn missing_authorization_and_old_protocol_never_switch_or_launch() {
    let daemon = fixture("happy");
    let task = save(&daemon);
    let response=daemon.client().call(&json!({"version":8,"kind":"start","request_id":"unconsented","id":task["id"],"expected_revision":task["revision"],"choice":{"mode":"new_branch","name":"must-not-exist"}}));
    assert_eq!(response["code"], "consent_required", "{response}");
    assert_eq!(count(&daemon, "workspace_reservations"), 0);
    assert_eq!(count(&daemon, "executions"), 0);
    assert_eq!(
        git(&daemon.repo_path(), &["branch", "--show-current"]),
        "main"
    );
    assert_eq!(daemon.client().call(&json!({"version":6,"kind":"start","request_id":"old-client","id":task["id"],"expected_revision":task["revision"],"consent":true}))["code"],"incompatible_version");
    assert_eq!(count(&daemon, "executions"), 0);
}
#[test]
fn provider_and_handoff_failures_never_produce_done_or_release_checkout() {
    for scenario in [
        "fail_plan",
        "auth_lost",
        "missing_verification",
        "readonly_mutation",
        "assess_invalid",
        "permission_denied",
        "exhaust_revisions",
    ] {
        let daemon = fixture(scenario);
        let task = save(&daemon);
        start(&daemon, &task, false);
        let blocked = ready(&daemon, &task["id"]);
        assert_eq!(blocked["status"], "blocked", "{scenario}: {blocked}");
        assert_eq!(count(&daemon, "workspace_reservations"), 1);
        assert_eq!(count(&daemon, "approval_decisions"), 0);
        assert!(blocked["production"]["pending_snapshot"].is_null());
    }
}
#[test]
fn head_index_and_contents_each_invalidate_pending_approval_and_keep_report() {
    for mutation in ["head", "index", "content", "branch"] {
        let daemon = fixture("happy");
        let task = save(&daemon);
        start(&daemon, &task, false);
        let task = ready(&daemon, &task["id"]);
        assert_eq!(task["status"], "needs_review");
        let snapshot = task["production"]["pending_snapshot"].clone();
        let before = review(&daemon, &task, &snapshot);
        let repo = daemon.repo_path();
        match mutation {
            "branch" => {
                git(&repo, &["branch", "-m", "external-branch"]);
            }
            "head" => {
                git(
                    &repo,
                    &[
                        "-c",
                        "user.name=Fixture",
                        "-c",
                        "user.email=fixture@example.invalid",
                        "commit",
                        "--quiet",
                        "--allow-empty",
                        "-m",
                        "external",
                    ],
                );
            }
            "index" => {
                git(&repo, &["add", "greeting.py"]);
            }
            _ => fs::write(Path::new(&repo).join("greeting.py"), b"external content\n")
                .expect("source edit"),
        }
        let response = approve(&daemon, &task, "stale-source");
        assert_eq!(
            response["change"]["todo"]["status"], "blocked",
            "{mutation}: {response}"
        );
        assert_eq!(count(&daemon, "workspace_reservations"), 1);
        assert_eq!(count(&daemon, "approval_decisions"), 1);
        assert_eq!(review(&daemon, &task, &snapshot), before);
    }
}
#[test]
fn approval_write_failure_rolls_back_completion_decision_and_reservation_release() {
    let daemon = fixture("happy");
    let task = save(&daemon);
    start(&daemon, &task, false);
    let task = ready(&daemon, &task["id"]);
    assert_eq!(task["status"], "needs_review");
    let db =
        rusqlite::Connection::open(daemon.directory.path().join("menda.db")).expect("fault DB");
    let wrong=daemon.client().call(&json!({"version":8,"kind":"approve_snapshot","request_id":"wrong-snapshot","id":task["id"],"expected_revision":task["revision"],"snapshot_id":"another-snapshot"}));
    assert_eq!(wrong["code"], "stale_snapshot");
    assert_eq!(count(&daemon, "workspace_reservations"), 1);
    db.execute(
        "UPDATE executions SET active=1 WHERE id=?1",
        [task["execution"]["id"].as_str().expect("last execution")],
    )
    .expect("uncertainty fixture");
    assert_eq!(
        approve(&daemon, &task, "uncertain-approval")["code"],
        "production"
    );
    assert_eq!(count(&daemon, "workspace_reservations"), 1);
    assert_eq!(count(&daemon, "approval_decisions"), 0);
    db.execute(
        "UPDATE executions SET active=0 WHERE id=?1",
        [task["execution"]["id"].as_str().expect("last execution")],
    )
    .expect("restore stopped fixture");
    db.execute_batch("CREATE TRIGGER fail_approval BEFORE INSERT ON approval_decisions BEGIN SELECT RAISE(FAIL,'injected approval failure'); END;").expect("fault trigger");
    assert_eq!(
        approve(&daemon, &task, "approve-atomic")["code"],
        "storage_error"
    );
    assert_eq!(get(&daemon, &task["id"])["status"], "needs_review");
    assert_eq!(count(&daemon, "workspace_reservations"), 1);
    assert_eq!(count(&daemon, "approval_decisions"), 0);
    db.execute_batch("DROP TRIGGER fail_approval")
        .expect("remove fault");
    assert_eq!(
        approve(&daemon, &task, "approve-atomic")["change"]["todo"]["status"],
        "completed"
    );
}
#[test]
fn cancellation_during_native_implementation_stops_before_releasing_and_retains_files() {
    let daemon = fixture("slow");
    let task = save(&daemon);
    start(&daemon, &task, false);
    let task = wait(&daemon, &task["id"], |t| {
        t["execution"]["contract"]["contract"]["step"] == "implement"
            && Path::new(&daemon.repo_path())
                .join("native-running")
                .exists()
    });
    let response=daemon.client().call(&json!({"version":8,"kind":"cancel","request_id":"cancel","id":task["id"],"expected_revision":task["revision"]}));
    assert_eq!(
        response["change"]["todo"]["status"], "cancelling",
        "{response}"
    );
    let cancelled = wait(&daemon, &task["id"], |t| t["status"] == "cancelled");
    assert_eq!(cancelled["execution"]["phase"]["stopped"], true);
    assert_eq!(count(&daemon, "workspace_reservations"), 0);
    assert!(
        Path::new(&daemon.repo_path())
            .join("native-running")
            .exists()
    );
    assert_eq!(count(&daemon, "executions"), 2);
}

#[test]
fn restart_fences_native_invocation_without_signalling_or_launching_replacement() {
    let mut daemon = fixture("slow");
    let task = save(&daemon);
    start(&daemon, &task, false);
    let running = wait(&daemon, &task["id"], |t| {
        t["execution"]["contract"]["contract"]["step"] == "implement"
            && Path::new(&daemon.repo_path())
                .join("native-running")
                .exists()
    });
    let pid = running["execution"]["process"]["pid"]
        .as_u64()
        .expect("live test-owned invocation") as i32;
    daemon.crash();
    daemon.start();
    let interrupted = get(&daemon, &task["id"]);
    assert_eq!(interrupted["status"], "blocked");
    assert_eq!(interrupted["execution"]["phase"]["phase"], "interrupted");
    assert_eq!(count(&daemon, "executions"), 2);
    let pid = rustix::process::Pid::from_raw(pid).expect("test-owned native PID");
    let survived = rustix::process::test_kill_process(pid).is_ok();
    let response=daemon.client().call(&json!({"version":8,"kind":"cancel","request_id":"cancel-interrupted","id":task["id"],"expected_revision":interrupted["revision"]}));
    assert_eq!(response["change"]["todo"]["status"], "blocked");
    assert_eq!(count(&daemon, "workspace_reservations"), 1);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(count(&daemon, "executions"), 2);
    // This invocation was created and observed live by this test before killing its daemon.
    let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    assert!(
        survived,
        "restart must not signal the test-owned surviving invocation"
    );
}

#[test]
fn normal_daemon_ownership_and_ipc_clients_preserve_the_native_boundary() {
    let mut daemon = fixture("happy");
    let output = daemon
        .cli(&request("ping", "native-client"))
        .wait_with_output()
        .expect("IPC output");
    assert!(output.status.success());
    let reply: Value = serde_json::from_slice(&output.stdout).expect("client JSON");
    assert_eq!(reply["mode"], "preparation");
    daemon.start();
    daemon.expect_redundant_start_exit();
    assert_eq!(
        daemon.client().call(&request("ping", "owner-still-live"))["kind"],
        "pong"
    );
    assert_eq!(count(&daemon, "executions"), 0);
}

#[test]
fn a_blocked_queued_task_is_published_and_does_not_strand_later_work() {
    for mutation in ["branch", "untracked"] {
        let daemon = fixture("slow");
        let first = save(&daemon);
        start(&daemon, &first, false);
        let running = wait(&daemon, &first["id"], |t| {
            t["execution"]["contract"]["contract"]["step"] == "implement"
                && Path::new(&daemon.repo_path())
                    .join("native-running")
                    .exists()
        });
        let mut tasks = Vec::new();
        let mut repos = Vec::new();
        for label in ["blocked", "later"] {
            let repo = daemon.directory.path().join(label);
            fs::create_dir(&repo).expect("independent repository");
            let repo = repo.to_str().expect("repo path");
            git(repo, &["init", "--quiet", "--initial-branch=main"]);
            git(
                repo,
                &[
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
            );
            fs::write(Path::new(repo).join("user.txt"), b"original user content")
                .expect("original dirty source");
            let saved=daemon.client().call(&json!({"version":8,"kind":"create_todo","request_id":format!("save-{label}"),"draft":{"repo_path":repo,"title":label,"objective":"Add a greeting and a test","acceptance":"Tests pass"}}));
            let task = saved["change"]["todo"].clone();
            let queued=daemon.client_with_timeout(Duration::from_secs(10)).call(&json!({"version":8,"kind":"start","request_id":format!("start-{label}"),"id":task["id"],"expected_revision":task["revision"],"consent":true}));
            assert_eq!(queued["change"]["todo"]["status"], "queued", "{queued}");
            tasks.push(task);
            repos.push(repo.to_owned());
        }
        let mut subscriber = daemon.client_with_timeout(Duration::from_secs(30));
        assert_eq!(
            subscriber.call(
                &json!({"version":8,"kind":"subscribe","request_id":"observe-queue","after":null})
            )["kind"],
            "snapshot"
        );
        if mutation == "branch" {
            git(&repos[0], &["branch", "-m", "external-branch"]);
        } else {
            fs::write(
                Path::new(&repos[0]).join("user.txt"),
                b"external edit while queued",
            )
            .expect("outside edit");
        }
        fs::write(
            daemon.directory.path().join("artifacts/native-scenario"),
            "happy",
        )
        .expect("future test invocations complete normally");
        let cancelled=daemon.client().call(&json!({"version":8,"kind":"cancel","request_id":"release-first-slot","id":first["id"],"expected_revision":running["revision"]}));
        assert_eq!(cancelled["change"]["todo"]["status"], "cancelling");
        let deadline = Instant::now() + Duration::from_secs(45);
        let mut blocked_seen = false;
        let mut ready_seen = false;
        while !blocked_seen || !ready_seen {
            assert!(
                Instant::now() < deadline,
                "queue/subscription progress: blocked={blocked_seen}, later_ready={ready_seen}"
            );
            let frame = subscriber.receive();
            for event in frame["events"].as_array().expect("event batch") {
                let task = &event["payload"]["todo"];
                if task["id"] == tasks[0]["id"] && task["status"] == "blocked" {
                    blocked_seen = true;
                }
                if task["id"] == tasks[1]["id"] && task["status"] == "needs_review" {
                    ready_seen = true;
                }
            }
        }
        let blocked = get(&daemon, &tasks[0]["id"]);
        assert_eq!(blocked["status"], "blocked");
        let later = get(&daemon, &tasks[1]["id"]);
        assert_eq!(later["status"], "needs_review");
        let database = rusqlite::Connection::open(daemon.directory.path().join("menda.db"))
            .expect("isolated DB");
        let invocations: i64 = database
            .query_row(
                "SELECT count(*) FROM executions WHERE workstream_id=?1",
                [tasks[0]["id"].as_str().expect("task ID")],
                |r| r.get(0),
            )
            .expect("blocked task history");
        assert_eq!(invocations, 0, "changed queued task never launches Plan");
        assert_eq!(
            count(&daemon, "workspace_reservations"),
            2,
            "blocked and review owners remain reserved"
        );
    }
}

#[test]
fn retained_native_output_preview_uses_validated_results_and_checks_task_ownership() {
    let mut daemon = fixture("happy");
    let original = save(&daemon);
    start(&daemon, &original, false);
    let task = ready(&daemon, &original["id"]);
    assert_eq!(task["status"], "needs_review", "{task}");
    let records=daemon.client().call(&json!({"version":8,"kind":"get_executions","request_id":"history-for-preview","id":task["id"]}));
    let execution = records["executions"]
        .as_array()
        .expect("executions")
        .last()
        .expect("assessment");
    let preview=daemon.client().call(&json!({"version":8,"kind":"read_preview","request_id":"preview","id":task["id"],"execution_id":execution["id"]}));
    assert_eq!(preview["kind"], "preview", "{preview}");
    assert_eq!(preview["preview"]["source"], "last_result");
    assert_eq!(
        preview["preview"]["session_id"],
        execution["native_result"]["session_id"]
    );
    assert!(
        !preview["preview"]["text"]
            .as_str()
            .expect("readable text")
            .is_empty()
    );
    assert!(
        !preview["preview"]["text"]
            .as_str()
            .expect("readable text")
            .starts_with('{')
    );
    let other = daemon.client().call(&create(&daemon, "other-task"));
    let unowned=daemon.client().call(&json!({"version":8,"kind":"read_preview","request_id":"unowned","id":other["change"]["todo"]["id"],"execution_id":execution["id"]}));
    assert_eq!(unowned["code"], "not_found");
    assert_eq!(
        get(&daemon, &task["id"]),
        task,
        "reading output cannot approve a snapshot or mutate execution state"
    );
    daemon.stop();
}
