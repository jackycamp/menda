//! Exercise retained graphs through the daemon with a private provider index.

use std::fs;
use std::io::Write as _;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::support::{Daemon, request};
use super::{create, harness, release, run, running, status, wait};

fn run_graph(daemon: &Daemon, task: &Value, run: &Value) -> Value {
    daemon.client().call(&json!({
        "version":9,
        "request_id":"graph",
        "kind":"get_run_graph",
        "id":task["id"],
        "execution_id":run["id"],
    }))
}

#[test]
fn graph_keeps_exact_child_facts_separate_from_plan_revisions() {
    let mut daemon = harness();
    let task = create(&daemon, "Observe graph", [0, 0]);
    let unrelated_task = create(&daemon, "Other graph", [1, 0]);
    run(&daemon, &task, "graph-first");
    let first = running(&daemon, &task);
    let lead = &first["lead"]["session_id"];
    let empty = run_graph(&daemon, &task, &first);
    assert_eq!(empty["kind"], "run_graph");
    assert!(empty["workflow"].is_null());
    assert_eq!(empty["observations"], json!([]));

    let home = daemon.directory.path().join("codex-home");
    let sessions = home.join("sessions");
    fs::create_dir_all(&sessions).expect("private fixture session directory");
    let path = sessions.join("exact-lead.jsonl");
    let mut rollout = fs::File::create(&path).expect("local rollout fixture");
    let turn = "00000000-0000-7000-8000-000000000004";
    let child = "00000000-0000-7000-8000-000000000006";
    let observation = |id: &str, kind: &str, from: &Value| {
        json!({"type":"event_msg","payload":{
            "type":"item_completed","thread_id":from,"turn_id":turn,
            "item":{"type":"SubAgentActivity","id":id,"agent_thread_id":child,
                "agent_path":"/root/check","kind":kind}
        }})
    };
    writeln!(
        rollout,
        "{}",
        json!({"type":"session_meta","payload":{
            "id":lead,"source":"exec","cwd":daemon.repo_path(),
        }})
    )
    .expect("session metadata");
    writeln!(
        rollout,
        "{}",
        json!({"type":"event_msg","payload":{
            "type":"task_started","turn_id":turn,
        }})
    )
    .expect("turn metadata");
    for row in [
        observation("start", "started", lead),
        observation("start", "started", lead),
        observation("foreign", "completed", &json!(child)),
    ] {
        writeln!(rollout, "{row}").expect("first structured facts");
    }
    let catalog = rusqlite::Connection::open(home.join("state_5.sqlite")).expect("private index");
    catalog
        .pragma_update(None, "journal_mode", "WAL")
        .expect("model the provider's live index");
    catalog
        .execute(
            "CREATE TABLE threads(id TEXT PRIMARY KEY,rollout_path TEXT)",
            [],
        )
        .expect("index schema");
    catalog
        .execute(
            "INSERT INTO threads VALUES(?1,?2)",
            [
                lead.as_str().expect("exact lead ID"),
                path.to_str().expect("fixture path"),
            ],
        )
        .expect("exact lookup row");

    let deadline = Instant::now() + Duration::from_secs(6);
    let live = loop {
        let graph = run_graph(&daemon, &task, &first);
        if graph["observations"]
            .as_array()
            .is_some_and(|facts| !facts.is_empty())
        {
            break graph;
        }
        assert!(Instant::now() < deadline, "no live observations: {graph}");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(
        live["observations"],
        json!([{
            "record_id":"start","child_id":child,"agent_path":"/root/check","transition":"started",
        }])
    );
    assert!(live["workflow"].is_null());
    assert_eq!(
        status(&daemon, &task)["execution"]["phase"]["phase"],
        "running"
    );
    let snapshot = daemon.client().call(&request("snapshot", "compact-graph"));
    assert!(
        !snapshot.to_string().contains("/root/check"),
        "no observation payloads in the feed"
    );
    assert_eq!(
        run_graph(&daemon, &unrelated_task, &first)["code"],
        "not_found",
        "graph reads must verify the run's task",
    );

    let first_dir = daemon
        .directory
        .path()
        .join(first["id"].as_str().expect("run id"));
    fs::write(
        first_dir.join("workflows"),
        r#"[{"steps":[{"id":"check","name":"Check reported plan"}]}]"#,
    )
    .expect("agent reports a plan with a similar name");
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let graph = run_graph(&daemon, &task, &first);
        if graph["workflow"]["plan"]["steps"][0]["id"] == "check" {
            assert_eq!(graph["observations"], live["observations"]);
            break;
        }
        assert!(Instant::now() < deadline, "no reported plan: {graph}");
        std::thread::sleep(Duration::from_millis(20));
    }
    writeln!(rollout, "{}", observation("done", "completed", lead)).expect("completion fact");
    release(&daemon, &first);
    let completed = wait(&daemon, &task, |run| run["phase"]["phase"] == "finished");
    assert_eq!(completed["phase"]["success"], true);
    let latest_task = status(&daemon, &task);
    assert_eq!(latest_task["execution"]["lead"]["activity_revision"], 2);
    let recorded = run_graph(&daemon, &task, &first);
    assert_eq!(recorded["observations"][1]["transition"], "completed");
    assert!(recorded["observations"][1].get("step_id").is_none());

    run(&daemon, &latest_task, "graph-revise");
    let second = running(&daemon, &task);
    let second_dir = daemon
        .directory
        .path()
        .join(second["id"].as_str().expect("run id"));
    fs::write(
        second_dir.join("workflows"),
        r#"[{"steps":[{"id":"verify","name":"Revised plan"}]}]"#,
    )
    .expect("report a revised plan");
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let graph = run_graph(&daemon, &task, &second);
        if graph["workflow"]["plan"]["steps"][0]["id"] == "verify" {
            assert_eq!(
                graph["observations"],
                json!([]),
                "do not reuse another run's children"
            );
            break;
        }
        assert!(Instant::now() < deadline, "no revised plan: {graph}");
        std::thread::sleep(Duration::from_millis(20));
    }
    release(&daemon, &second);
    wait(&daemon, &task, |run| run["phase"]["phase"] == "finished");
    daemon.stop();
    daemon.start();
    let old = run_graph(&daemon, &task, &first);
    assert_eq!(old["observations"], recorded["observations"]);
    assert_eq!(old["workflow"]["plan"]["steps"][0]["id"], "verify");
    daemon.stop();
}
