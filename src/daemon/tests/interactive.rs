use std::fs;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use super::support::{DaemonFixture, PROTOCOL_VERSION, frontend_child, frontend_stdout, request};
use crate::core::geom::{HexCell, neighbors};
use serde_json::{Value, json};

const FOREIGN_RUN: &str = "00000000-0000-0000-0000-000000000000";

fn harness() -> DaemonFixture {
    let mut daemon = DaemonFixture::new();
    daemon.start();
    daemon
}

fn create(daemon: &DaemonFixture, request_id: &str, hex: [i32; 2]) -> Value {
    let mut client = daemon.client();
    let project = client.call(&json!({"version":PROTOCOL_VERSION,"request_id":"project","kind":"register_project","repo_path":daemon.repo_path()}));
    assert_eq!(project["kind"], "project", "{project}");
    let response = client.call(&json!({
        "version":PROTOCOL_VERSION,"request_id":request_id,"kind":"create_territory_task",
        "project_id":project["project"]["id"], "title":request_id, "hex":hex,
    }));
    assert_eq!(response["kind"], "mutation", "{response}");
    response["change"]["todo"].clone()
}

fn status(daemon: &DaemonFixture, task: &Value) -> Value {
    let response = daemon.client().call(
        &json!({"version":PROTOCOL_VERSION,"request_id":"task","kind":"get_todo","id":task["id"]}),
    );
    assert_eq!(response["kind"], "todo", "{response}");
    response["todo"].clone()
}

// The test process stands in for the terminal, so liveness checks keep the session active.
fn open_session(daemon: &DaemonFixture, task: &Value, provider: &str, key: &str) -> String {
    let mut client = daemon.client();
    let launch = client.call(&json!({
        "version":PROTOCOL_VERSION,"kind":"start_interactive","request_id":format!("{key}-launch"),
        "id":task["id"],"provider":provider,"owner_pid":std::process::id(),
    }));
    assert_eq!(launch["kind"], "interactive_launch", "{launch}");
    let id = launch["execution_id"]
        .as_str()
        .expect("interactive execution ID")
        .to_owned();
    let started = client.call(&json!({
        "version":PROTOCOL_VERSION,"kind":"interactive_started","request_id":format!("{key}-started"),
        "execution_id":id,"pid":std::process::id(),
    }));
    assert_eq!(started["kind"], "mutation", "{started}");
    id
}

fn close_session(daemon: &DaemonFixture, execution_id: &str, key: &str) {
    let exited = daemon.client().call(&json!({
        "version":PROTOCOL_VERSION,"kind":"interactive_exited","request_id":format!("{key}-exited"),
        "execution_id":execution_id,"exit_code":0,
    }));
    assert_eq!(exited["kind"], "mutation", "{exited}");
}

#[test]
fn version_thirteen_clients_can_read_config_and_execution_replies() {
    let mut fixture = DaemonFixture::new();
    fs::write(
        fixture.directory.path().join("menda.conf"),
        "agent codex command /fixture/codex\nagent claude command /fixture/claude\n",
    )
    .expect("provider config");
    fixture.start();
    let mut client = fixture.client();
    let config = client.call(&request("get_config", "v13-config"));
    assert_eq!(config["kind"], "config");
    assert_eq!(
        config["config"],
        json!({
            "codex":{"command":"/fixture/codex","model":null,"effort":null,"model_configured":false,"effort_configured":false},
            "claude":{"command":"/fixture/claude","model":null,"effort":null,"model_configured":false,"effort_configured":false},
            "default_agent":"codex","default_model":null,"default_effort":null,"review_agent":"codex","lead_agent":"codex",
            "max_concurrent_agents":0,"default_workspace_mode":"existing","worktree_directory":"","default_base_branch":"auto",
            "cleanup":"never","max_review_iterations":0,"max_process_retries":0,"step_timeout_seconds":0,
            "unattended_execution":false,"resume_sessions":true,"mouse_enabled":true,"show_activity":true,
            "refresh_interval":250,"keybindings":{},
        })
    );

    let task = create(&fixture, "Compatibility", [0, 0]);
    let execution = open_session(&fixture, &task, "codex", "v13");
    let single = json!({
        "version":PROTOCOL_VERSION,"request_id":"v13-one","kind":"get_execution",
        "id":task["id"],"execution_id":execution,
    });
    let page = json!({
        "version":PROTOCOL_VERSION,"request_id":"v13-page","kind":"get_executions","id":task["id"],
    });
    let read_execution = |client: &mut super::support::Client| {
        let reply = client.call(&single);
        assert_eq!(reply["kind"], "execution", "{reply}");
        let record = &reply["execution"];
        assert_eq!(client.call(&page)["executions"], json!([record]));
        record.clone()
    };
    let reply = read_execution(&mut client);
    assert_eq!(reply["launch_token"], execution);
    assert_eq!(reply["fixture"], false);
    assert_eq!(reply["cancellation_requested"], false);
    assert_eq!(reply["workstream_id"], task["id"]);
    assert_eq!(
        reply["spec"],
        json!({"executable":"/fixture/codex","directory":fixture.repo_path(),"arguments":[],
               "prompt":"","timeout_seconds":0,"output_limit":0,"artifacts":"","permission":""})
    );

    let connection =
        rusqlite::Connection::open(fixture.directory.path().join("menda.db")).expect("database");
    let raw: String = connection
        .query_row(
            "SELECT record FROM executions WHERE id=?1",
            [&execution],
            |row| row.get(0),
        )
        .expect("durable execution");
    let mut saved: Value = serde_json::from_str(&raw).expect("record JSON");
    for name in ["launch_token", "fixture", "cancellation_requested"] {
        assert!(saved.get(name).is_none(), "wire placeholder stored: {name}");
    }
    assert_eq!(
        saved["spec"],
        json!({"executable":"/fixture/codex","directory":fixture.repo_path()})
    );
    saved["launch_token"] = json!("historical-token");
    saved["fixture"] = json!(true);
    saved["cancellation_requested"] = json!(true);
    saved["spec"] = json!({"executable":"/fixture/codex","directory":fixture.repo_path(),
                            "arguments":["exec"],"prompt":"old instructions","timeout_seconds":120,
                            "output_limit":8192,"artifacts":"/fixture/previous","permission":"old mode"});
    connection
        .execute(
            "UPDATE executions SET record=?1 WHERE id=?2",
            rusqlite::params![saved.to_string(), execution],
        )
        .expect("write historical record");
    assert_eq!(read_execution(&mut client), saved);
}

#[test]
fn renaming_a_task_keeps_its_active_session_and_placement() {
    let mut daemon = harness();
    let task = create(&daemon, "Initial title", [0, 1]);
    let layout = daemon
        .client()
        .call(&request("get_layout", "before-rename"));
    let placements = layout["placements"].as_array().expect("saved placements");
    assert!(placements.iter().any(|placement| {
        placement["target"]["id"] == task["id"] && placement["hex"] == json!([0, 1])
    }));
    let session = open_session(&daemon, &task, "codex", "rename-session");
    let before = status(&daemon, &task);
    assert_eq!(before["sessions"][0]["id"], session.as_str());
    assert_eq!(before["sessions"][0]["active"], true);

    let rename = |request_id, expected_revision, title| {
        json!({
            "version":PROTOCOL_VERSION, "request_id":request_id, "kind":"rename_todo",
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
    assert_eq!(
        after, expected,
        "only the task title, revision, and time changed"
    );
    assert_eq!(
        daemon.client().call(&request("get_layout", "after-rename"))["placements"],
        layout["placements"]
    );
    close_session(&daemon, &session, "rename-session");
    assert_eq!(status(&daemon, &task)["title"], "New title");
    daemon.stop();
}

fn report_in(
    daemon: &DaemonFixture,
    execution_id: &str,
    args: &[&str],
    document: &str,
    cwd: Option<&Path>,
) -> Output {
    use std::io::Write;
    let mut command = frontend_child(std::iter::once("task").chain(args.iter().copied()));
    command
        .env("MENDA_EXECUTION_ID", execution_id)
        .env("MENDA_SOCKET", daemon.socket())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command.spawn().expect("start the report CLI");
    child
        .stdin
        .take()
        .expect("report CLI stdin")
        .write_all(document.as_bytes())
        .expect("write the report document");
    child.wait_with_output().expect("finish the report CLI")
}

fn report(daemon: &DaemonFixture, execution_id: &str, args: &[&str]) {
    let output = report_in(daemon, execution_id, args, "", None);
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        frontend_stdout(&output.stdout).is_empty(),
        "{args:?} wrote to stdout"
    );
}

fn rejected(output: &Output, case: &str) {
    assert!(!output.status.success(), "{case} was accepted");
    assert!(
        frontend_stdout(&output.stdout).is_empty(),
        "{case}: rejections cannot fall back to stdout"
    );
}

fn set_workflow(daemon: &DaemonFixture, execution_id: &str, plan: &Value) {
    let output = report_in(
        daemon,
        execution_id,
        &["set-workflow"],
        &plan.to_string(),
        None,
    );
    assert!(
        output.status.success(),
        "{plan}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn reports_arrive_live_and_a_blocker_outlasts_the_session() {
    let mut daemon = harness();
    let task = create(&daemon, "Report an outcome", [0, 0]);
    let other = create(&daemon, "Do not update this task", [0, 1]);
    let mut subscriber = daemon.client();
    let initial = subscriber.call(
        &json!({"version":PROTOCOL_VERSION,"request_id":"reports","kind":"subscribe","after":null}),
    );
    assert_eq!(initial["kind"], "snapshot", "{initial}");
    let session = open_session(&daemon, &task, "codex", "report");
    report(&daemon, &session, &["update", "The existing checks pass."]);
    report(
        &daemon,
        &session,
        &["blocked", "Which output format do you want?"],
    );
    rejected(
        &report_in(&daemon, FOREIGN_RUN, &["update", "Wrong run."], "", None),
        "a report from an unknown run",
    );

    let mut observed = Vec::new();
    while observed.len() < 2 {
        let frame = subscriber.receive();
        for event in frame["events"].as_array().expect("live status events") {
            if event["event_type"] == "TaskStatusReported" {
                let saved = &event["payload"]["todo"];
                assert_eq!(saved["id"], task["id"]);
                assert_eq!(saved["sessions"][0]["id"], session.as_str());
                assert_eq!(saved["sessions"][0]["active"], true);
                assert!(
                    saved["execution"].is_null(),
                    "report event contains a full execution"
                );
                assert_eq!(saved["task_report"]["run_id"], session.as_str());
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
    assert_eq!(active["sessions"][0]["attention"], "waiting");
    assert_eq!(active["task_report"]["status"], observed[1].1);
    assert!(status(&daemon, &other)["task_report"].is_null());

    close_session(&daemon, &session, "report");
    let closed = status(&daemon, &task);
    assert_eq!(closed["sessions"][0]["active"], false);
    assert_eq!(closed["sessions"][0]["attention"], "finished");
    for id in [session.as_str(), FOREIGN_RUN] {
        rejected(
            &report_in(&daemon, id, &["update", "Too late"], "", None),
            "a report after the session closed",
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
    assert_eq!(saved["sessions"][0]["id"], session.as_str());
    assert_eq!(saved["sessions"][0]["attention"], "finished");
    let mut replay = daemon.client();
    let history = replay.call(
        &json!({"version":PROTOCOL_VERSION,"request_id":"replay","kind":"subscribe","after":initial["cursor"]}),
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
fn an_agent_creates_an_unstarted_task_in_its_own_project() {
    let mut daemon = harness();
    create(&daemon, "First", [0, 0]);
    let caller = create(&daemon, "Caller", [-1, 0]);
    assert_eq!(caller.get("linked_from"), None, "{caller}");
    let session = open_session(&daemon, &caller, "codex", "create");
    let mut subscriber = daemon.client();
    let initial = subscriber.call(
        &json!({"version":PROTOCOL_VERSION,"request_id":"created","kind":"subscribe","after":null}),
    );
    assert_eq!(initial["kind"], "snapshot", "{initial}");

    let output = report_in(
        &daemon,
        &session,
        &[
            "create",
            "Fix bug",
            "--instructions",
            "- Read src/a.rs\n\tFix it.\n",
        ],
        "",
        None,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let created = loop {
        let frame = subscriber.receive();
        let events = frame["events"].as_array().expect("live events");
        if let Some(event) = events
            .iter()
            .find(|event| event["event_type"] == "WorkstreamCreated")
        {
            break event["payload"]["todo"].clone();
        }
    };
    let id = created["id"].as_str().expect("new task ID");
    assert_eq!(
        frontend_stdout(&output.stdout),
        format!("{id}\n").as_bytes()
    );
    assert_eq!(created["project_id"], caller["project_id"]);
    assert_eq!(created["title"], "Fix bug");
    assert_eq!(created["objective"], "- Read src/a.rs\n\tFix it.");
    assert_eq!(created["status"], "todo");
    assert_eq!(created["linked_from"], json!([caller["id"]]));
    assert_eq!(
        status(&daemon, &created)["linked_from"],
        created["linked_from"]
    );
    let layout = daemon
        .client()
        .call(&request("get_layout", "created-layout"));
    let hex = |task: &Value| -> HexCell {
        let placements = layout["placements"].as_array().expect("placements");
        let placement = placements
            .iter()
            .find(|placement| placement["target"]["id"] == task["id"])
            .expect("task placement");
        serde_json::from_value(placement["hex"].clone()).expect("task hex")
    };
    assert!(
        neighbors(hex(&caller)).any(|cell| cell == hex(&created)),
        "{layout}"
    );

    for title in ["Fix\nbug", "   ", &"Ω".repeat(257)] {
        rejected(
            &report_in(&daemon, &session, &["create", title], "", None),
            &format!("the title {title:?}"),
        );
    }
    let oversized = daemon.client().call(&json!({
        "version":PROTOCOL_VERSION,"request_id":"oversized","kind":"create_task_from_session",
        "execution_id":session,"title":"Oversized","objective":"a".repeat(4097),
    }));
    assert_eq!(oversized["code"], "validation", "{oversized}");
    close_session(&daemon, &session, "create");
    rejected(
        &report_in(&daemon, &session, &["create", "Too late"], "", None),
        "a task from a closed session",
    );
    let tasks = daemon.client().call(&request("list_todos", "tasks"));
    assert_eq!(
        tasks["todos"].as_array().expect("tasks").len(),
        3,
        "{tasks}"
    );
    daemon.stop();
}

#[test]
fn output_reports_save_paged_results_with_a_file_outside_the_project() {
    let mut daemon = harness();
    let task = create(&daemon, "Reported outputs", [0, 0]);
    let other = create(&daemon, "Other task", [1, 0]);
    let folder = daemon.directory.path().join("Other files/notes");
    fs::create_dir_all(&folder).expect("unrelated non-Git folder");
    let path = folder.join("Example report.txt");
    fs::write(&path, "fixture").expect("test output file");
    let path = path.canonicalize().expect("canonical output path");
    let project = daemon.repo_path();
    assert!(!path.starts_with(&project));
    let mut subscriber = daemon.client();
    let initial = subscriber
        .call(&json!({"version":PROTOCOL_VERSION,"request_id":"outputs-feed","kind":"subscribe"}));
    assert_eq!(initial["kind"], "snapshot");
    let session = open_session(&daemon, &task, "codex", "outputs");
    report(&daemon, &session, &["output", "branch", "topic/main"]);
    report(
        &daemon,
        &session,
        &["output", "pr", "https://example.test/repo/pull/42"],
    );
    let file = report_in(
        &daemon,
        &session,
        &["output", "file", path.to_str().expect("UTF-8 path"), "7"],
        "",
        Some(Path::new(&project)),
    );
    assert!(
        file.status.success(),
        "{}",
        String::from_utf8_lossy(&file.stderr)
    );
    for index in 0..7 {
        report(
            &daemon,
            &session,
            &["output", "branch", &format!("report/{index}")],
        );
    }
    rejected(
        &report_in(
            &daemon,
            FOREIGN_RUN,
            &["output", "branch", "foreign"],
            "",
            None,
        ),
        "an output from an unknown run",
    );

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
                assert_eq!(todo["sessions"][0]["active"], true);
                markers.push(
                    todo["latest_output_id"]
                        .as_i64()
                        .expect("latest output marker"),
                );
            }
        }
    }
    assert!(markers.windows(2).all(|pair| pair[0] < pair[1]));
    let mut client = daemon.client();
    let first = client.call(&json!({"version":PROTOCOL_VERSION,"request_id":"outputs-newest","kind":"get_task_outputs","id":task["id"]}));
    assert_eq!(first["kind"], "task_outputs");
    let entries = first["outputs"]
        .as_array()
        .expect("one bounded output page");
    assert_eq!(entries.len(), 8);
    assert_eq!(entries[0]["id"], markers[9]);
    let file = entries.last().expect("reported file");
    assert_eq!(file["output"], json!({"kind":"file","path":path,"line":7}));
    assert_eq!(file["run_id"], session.as_str());
    let before = first["next"].clone();
    let last = client.call(&json!({"version":PROTOCOL_VERSION,"request_id":"outputs-older","kind":"get_task_outputs","id":task["id"],"before":before}));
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

    let foreign = client.call(&json!({"version":PROTOCOL_VERSION,"request_id":"other-file","kind":"get_task_output","id":other["id"],"output_id":file["id"]}));
    assert_eq!(foreign["code"], "not_found");
    let empty = client.call(&json!({"version":PROTOCOL_VERSION,"request_id":"other-outputs","kind":"get_task_outputs","id":other["id"]}));
    assert_eq!(empty["outputs"], json!([]));
    close_session(&daemon, &session, "outputs");
    drop(subscriber);
    daemon.stop();
    daemon.start();
    let persisted = daemon.client().call(&json!({"version":PROTOCOL_VERSION,"request_id":"outputs-restarted","kind":"get_task_outputs","id":task["id"]}));
    assert_eq!(persisted["outputs"], first["outputs"]);
    assert_eq!(persisted["next"], first["next"]);
    let saved_file = daemon.client().call(&json!({"version":PROTOCOL_VERSION,"request_id":"saved-file","kind":"get_task_output","id":task["id"],"output_id":file["id"]}));
    assert_eq!(&saved_file["output"], file);
    assert_eq!(status(&daemon, &task)["latest_output_id"], markers[9]);
    daemon.stop();
}

fn workflow_events(
    subscriber: &mut super::support::Client,
    task: &Value,
    count: usize,
) -> Vec<i64> {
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
                assert_eq!(todo["sessions"][0]["active"], true);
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
fn an_old_file_report_is_accepted_and_saved_as_an_absolute_path() {
    let mut fixture = harness();
    let task = create(&fixture, "Outputs", [0, 0]);
    let execution_id = open_session(&fixture, &task, "codex", "old-output");
    let folder = fixture.directory.path().join("Previous folder");
    fs::create_dir(&folder).expect("folder");
    fs::write(folder.join("older.txt"), "reported from a v13 client").expect("file");
    let workspace =
        crate::core::exec::WorkspaceIdentity::read(&folder).expect("directory identity");
    let mut client = fixture.client();
    let mut old = request("report_task", "report-old");
    old["execution_id"] = json!(execution_id);
    old["report"] = json!({"kind":"file","worktree":workspace,"path":"older.txt","line":7});
    let reported = client.call(&old);
    assert_eq!(reported["kind"], "mutation", "{reported}");
    assert_eq!(
        client.call(&old),
        reported,
        "the original request can retry"
    );
    let id = reported["change"]["todo"]["latest_output_id"]
        .as_i64()
        .expect("output ID");
    let stored: String = rusqlite::Connection::open(fixture.directory.path().join("menda.db"))
        .expect("database")
        .query_row("SELECT output FROM task_outputs WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .expect("stored file link");
    assert_eq!(
        serde_json::from_str::<Value>(&stored).expect("output JSON"),
        json!({"kind":"file","path":workspace.path.join("older.txt"),"line":7})
    );
    let relative = report_in(
        &fixture,
        &execution_id,
        &["output", "file", "older.txt"],
        "",
        Some(&folder),
    );
    assert!(
        relative.status.success(),
        "{}",
        String::from_utf8_lossy(&relative.stderr)
    );
    let latest = status(&fixture, &task)["latest_output_id"].clone();
    assert_ne!(latest, json!(id));
    let mut lookup = request("get_task_output", "relative-file");
    lookup["id"] = task["id"].clone();
    lookup["output_id"] = latest;
    assert_eq!(
        client.call(&lookup)["output"]["output"],
        json!({"kind":"file","path":workspace.path.join("older.txt"),"line":null})
    );
    drop(client);
    close_session(&fixture, &execution_id, "old-output");
    fixture.stop();
}

#[test]
fn workflow_reports_keep_revisions_session_history_and_results_without_scheduling() {
    let mut daemon = harness();
    let task = create(&daemon, "Optional workflow", [0, 0]);
    let other = create(&daemon, "Other task", [1, 0]);
    let mut subscriber = daemon.client();
    let initial = subscriber
        .call(&json!({"version":PROTOCOL_VERSION,"request_id":"workflow-feed","kind":"subscribe"}));
    assert_eq!(initial["kind"], "snapshot");
    let read_workflows = |daemon: &DaemonFixture, task: &Value, before: Value| {
        let response = daemon.client().call(&json!({
            "version":PROTOCOL_VERSION,"request_id":"plans","kind":"get_task_workflows",
            "id":task["id"],"before":before,
        }));
        assert_eq!(response["kind"], "task_workflows", "{response}");
        response
    };
    let read_execution = |daemon: &DaemonFixture, execution_id: &str| {
        let response = daemon.client().call(&json!({
            "version":PROTOCOL_VERSION,"request_id":"execution","kind":"get_execution",
            "id":task["id"],"execution_id":execution_id,
        }));
        assert_eq!(response["kind"], "execution", "{response}");
        response["execution"].clone()
    };
    assert!(status(&daemon, &task).get("latest_workflow_id").is_none());
    assert_eq!(
        read_workflows(&daemon, &task, Value::Null)["workflows"],
        json!([])
    );

    let first_session = open_session(&daemon, &task, "claude", "original-plan");
    let original = json!({"steps":[
        {"id":"inspect","name":"Inspect patch","depends_on":[]},
        {"id":"verify","name":"Verify","depends_on":["inspect"]},
        {"id":"archive","name":"Archive notes","depends_on":["verify"]},
    ]});
    report(&daemon, &first_session, &["update", "The patch passed."]);
    report(
        &daemon,
        &first_session,
        &["output", "branch", "retain/patch"],
    );
    set_workflow(&daemon, &first_session, &original);
    rejected(
        &report_in(
            &daemon,
            FOREIGN_RUN,
            &["set-workflow"],
            r#"{"steps":[]}"#,
            None,
        ),
        "a plan from an unknown run",
    );
    rejected(
        &report_in(
            &daemon,
            &first_session,
            &["set-workflow"],
            r#"{"steps":[{"id":"loop","name":"Invalid cycle","depends_on":["loop"]}]}"#,
            None,
        ),
        "a plan with a dependency cycle",
    );
    let first_marker = workflow_events(&mut subscriber, &task, 1)[0];
    let first = read_workflows(&daemon, &task, Value::Null);
    let saved_original = &first["workflows"][0];
    assert_eq!(saved_original["id"], first_marker);
    assert_eq!(saved_original["run_id"], first_session.as_str());
    assert!(
        saved_original["reported_at"]
            .as_i64()
            .is_some_and(|time| time > 0)
    );
    assert_eq!(saved_original["plan"], original);
    assert_eq!(first["workflows"].as_array().expect("one plan").len(), 1);

    close_session(&daemon, &first_session, "original-plan");
    let first_record = read_execution(&daemon, &first_session);
    assert_eq!(first_record["phase"]["success"], true);
    assert_eq!(first_record["lead"]["session_id"], first_session.as_str());
    let before_revision = status(&daemon, &task);
    let outputs_request = json!({
        "version":PROTOCOL_VERSION,"request_id":"retained-output","kind":"get_task_outputs","id":task["id"],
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

    let second_session = open_session(&daemon, &task, "codex", "revised-plan");
    assert_ne!(second_session, first_session);
    let mut revisions = (1..=8)
        .map(|number| {
            json!({"steps":[
                {"id":"verify","name":format!("Review revision {number}"),"depends_on":[]},
                {"id":"inspect","name":"Inspect review notes","depends_on":["verify"]},
            ]})
        })
        .collect::<Vec<_>>();
    revisions.push(json!({"steps":[]}));
    for plan in &revisions {
        set_workflow(&daemon, &second_session, plan);
    }
    let markers = workflow_events(&mut subscriber, &task, revisions.len());
    assert!(markers.windows(2).all(|pair| pair[0] < pair[1]));
    let newest = read_workflows(&daemon, &task, Value::Null);
    let newest_records = newest["workflows"].as_array().expect("one bounded page");
    assert_eq!(newest_records.len(), 8);
    assert_eq!(newest_records[0]["id"], markers[8]);
    assert_eq!(newest_records[0]["plan"], json!({"steps":[]}));
    for (record, expected) in newest_records.iter().zip(revisions.iter().rev()) {
        assert_eq!(record["run_id"], second_session.as_str());
        assert_eq!(&record["plan"], expected);
    }
    let older = read_workflows(&daemon, &task, newest["next"].clone());
    assert_eq!(older["workflows"][0]["plan"], revisions[0]);
    assert_eq!(&older["workflows"][1], saved_original);
    assert_eq!(older["workflows"].as_array().expect("older page").len(), 2);
    assert!(older["next"].is_null());
    let unrelated = read_workflows(&daemon, &other, newest["next"].clone());
    assert_eq!(unrelated["workflows"], json!([]));

    close_session(&daemon, &second_session, "revised-plan");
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
    assert_eq!(read_execution(&daemon, &first_session), first_record);
    let history = daemon.client().call(&json!({
        "version":PROTOCOL_VERSION,"request_id":"workflow-runs","kind":"get_executions","id":task["id"],
    }));
    let sessions = history["executions"].as_array().expect("session history");
    assert_eq!(
        sessions.len(),
        2,
        "recorded dependencies must not schedule work"
    );
    assert!(
        sessions
            .iter()
            .all(|session| session["kind"] == "interactive" && session["phase"]["success"] == true)
    );
    daemon.stop();
}

#[test]
fn reported_steps_follow_the_task_across_plan_revisions() {
    let mut daemon = harness();
    let task = create(&daemon, "Track plan progress", [0, 0]);
    let session = open_session(&daemon, &task, "codex", "steps");
    let graph = || {
        daemon.client().call(
            &json!({"version":PROTOCOL_VERSION,"request_id":"graph","kind":"get_task_plan","id":task["id"]}),
        )["graph"]
            .clone()
    };
    set_workflow(
        &daemon,
        &session,
        &json!({"steps":[{"id":"build","name":"Build"},{"id":"review","name":"Review","depends_on":["build"]}]}),
    );
    report(&daemon, &session, &["step", "build", "started"]);
    report(&daemon, &session, &["step", "build", "done"]);
    report(&daemon, &session, &["step", "review", "blocked"]);
    report(&daemon, &session, &["blocked", "Please review."]);
    report(&daemon, &session, &["step", "later", "failed"]);
    assert_eq!(
        graph()["states"],
        json!({"build":"done","review":"blocked"})
    );
    let saved = status(&daemon, &task);
    assert_eq!(saved["sessions"][0]["attention"], "waiting");
    let marker = saved["latest_step_event_id"]
        .as_i64()
        .expect("step event marker");

    set_workflow(
        &daemon,
        &session,
        &json!({"steps":[{"id":"later","name":"Test"},{"id":"build","name":"Compile"}]}),
    );
    let revised = graph();
    assert_eq!(revised["workflow"]["revision"], 2);
    assert_eq!(revised["states"], json!({"build":"done","later":"failed"}));
    report(&daemon, &session, &["step", "later", "started"]);
    report(&daemon, &session, &["step", "later", "done"]);
    assert_eq!(graph()["states"], json!({"build":"done","later":"done"}));
    assert!(
        status(&daemon, &task)["latest_step_event_id"]
            .as_i64()
            .expect("step event marker")
            > marker
    );
    close_session(&daemon, &session, "steps");
    assert_eq!(
        status(&daemon, &task)["sessions"][0]["attention"],
        "finished"
    );
    daemon.stop();
}

#[test]
fn session_history_is_paged_and_exact_records_stay_readable() {
    let mut daemon = DaemonFixture::new();
    // A long provider path makes each saved session large, so a few sessions fill a page.
    let command = format!("/{}", "long-provider-path/".repeat(1500));
    fs::write(
        daemon.directory.path().join("menda.conf"),
        format!("agent codex command \"{command}codex\"\n"),
    )
    .expect("isolated provider configuration");
    daemon.start();
    let task = create(&daemon, "Repeated sessions", [0, 0]);
    let other = create(&daemon, "Other sessions", [0, 1]);
    let mut history = Vec::new();
    for index in 0..24 {
        let session = open_session(&daemon, &task, "codex", &format!("session-{index}"));
        close_session(&daemon, &session, &format!("session-{index}"));
        history.push(Value::String(session));
    }
    let snapshot = daemon.client().call(&request("snapshot", "after"));
    let saved = snapshot["todos"]
        .as_array()
        .expect("saved tasks")
        .iter()
        .find(|saved| saved["id"] == task["id"])
        .expect("task in snapshot");
    assert_eq!(
        saved["sessions"].as_array().expect("latest session").len(),
        1,
        "the feed keeps only the latest closed session"
    );
    assert_eq!(saved["sessions"][0]["id"], history[23]);

    let mut client = daemon.client();
    let mut after = Value::Null;
    let mut paged = Vec::new();
    let mut pages = 0;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let page = client.call(&json!({"version":PROTOCOL_VERSION,"request_id":"history","kind":"get_executions","id":task["id"],"after":after}));
        assert_eq!(page["kind"], "executions", "{page}");
        for entry in page["executions"].as_array().expect("history page") {
            assert_eq!(entry["kind"], "interactive");
            paged.push(entry["id"].clone());
        }
        pages += 1;
        after = page["next"].clone();
        if after.is_null() {
            break;
        }
        assert!(pages < 10 && Instant::now() < deadline);
    }
    assert!(pages > 1, "history fit on one page");
    assert_eq!(paged, history);
    let exact = client.call(&json!({"version":PROTOCOL_VERSION,"request_id":"exact","kind":"get_execution","id":task["id"],"execution_id":history[0]}));
    assert_eq!(exact["execution"]["id"], history[0]);
    assert_eq!(
        exact["execution"]["spec"]["executable"],
        format!("{command}codex")
    );
    let wrong_owner = client.call(&json!({"version":PROTOCOL_VERSION,"request_id":"wrong-owner","kind":"get_execution","id":other["id"],"execution_id":history[0]}));
    assert_eq!(wrong_owner["code"], "not_found");
    daemon.stop();
}

#[test]
fn early_interactive_report_waits_for_process_registration() {
    let mut daemon = harness();
    let task = create(&daemon, "Register the terminal", [0, 0]);
    let launch=daemon.client().call(&json!({"version":PROTOCOL_VERSION,"kind":"start_interactive","request_id":"launch","id":task["id"],"provider":"codex","owner_pid":std::process::id()}));
    let id = launch["execution_id"].as_str().unwrap();
    let mut cli = frontend_child(["task", "update", "Ready"])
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
    daemon.client().call(&json!({"version":PROTOCOL_VERSION,"kind":"interactive_started","request_id":"registered","execution_id":id,"pid":std::process::id()}));
    assert!(cli.wait().unwrap().success());
    assert_eq!(
        status(&daemon, &task)["task_report"]["status"]["message"],
        "Ready"
    );
    daemon.stop();
}

#[test]
fn interactive_state_keeps_newer_signals_and_final_exit_status() {
    let mut daemon = harness();
    let task = create(&daemon, "Session status", [0, 0]);
    for (code, state) in [(0, "finished"), (3, "failed")] {
        let launch=daemon.client().call(&json!({"version":PROTOCOL_VERSION,"kind":"start_interactive","request_id":format!("launch-{code}"),"id":task["id"],"provider":"codex","owner_pid":std::process::id()}));
        let id = &launch["execution_id"];
        daemon.client().call(&json!({"version":PROTOCOL_VERSION,"kind":"interactive_started","request_id":format!("started-{code}"),"execution_id":id,"pid":std::process::id()}));
        daemon.client().call(&json!({"version":PROTOCOL_VERSION,"kind":"session_event","request_id":format!("wait-{code}"),"execution_id":id,"state":"waiting"}));
        daemon.client().call(&json!({"version":PROTOCOL_VERSION,"kind":"session_event","request_id":format!("late-enter-{code}"),"execution_id":id,"state":"working","observed_at":1}));
        assert_eq!(
            status(&daemon, &task)["sessions"][0]["attention"],
            "waiting"
        );
        daemon.client().call(&json!({"version":PROTOCOL_VERSION,"kind":"interactive_exited","request_id":format!("exit-{code}"),"execution_id":id,"exit_code":code}));
        assert_eq!(status(&daemon, &task)["sessions"][0]["attention"], state);
    }
    daemon.stop();
}

fn hook(daemon: &DaemonFixture, id: &str, args: &[&str], stdin: &str) {
    use std::io::Write;
    let mut child = frontend_child(["session", "event"].into_iter().chain(args.iter().copied()))
        .env("MENDA_EXECUTION_ID", id)
        .env("MENDA_SOCKET", daemon.socket())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let reply = child.wait_with_output().unwrap();
    assert!(reply.status.success(), "{:?}", reply.stderr);
    assert!(frontend_stdout(&reply.stdout).is_empty());
}

#[test]
fn provider_hook_command_updates_the_interactive_session() {
    let mut daemon = harness();
    let task = create(&daemon, "Review permission", [0, 0]);
    let id = open_session(&daemon, &task, "codex", "chat");
    let signal = |args: &[&str], stdin: &str, expected: &str| {
        hook(&daemon, &id, args, stdin);
        assert_eq!(status(&daemon, &task)["sessions"][0]["attention"], expected);
    };
    for state in ["working", "waiting", "idle"] {
        signal(&[state], "", state);
    }
    let lead = uuid::Uuid::new_v4().to_string();
    let background = uuid::Uuid::new_v4().to_string();
    let completion =
        |thread: &str| json!({"type":"agent-turn-complete","thread-id":thread}).to_string();
    let notify = |thread: &str, expected| {
        signal(
            &["idle", "--turn-complete", &completion(thread)],
            "",
            expected,
        );
    };
    signal(&["working"], "", "working");
    notify(&background, "working");
    signal(
        &["idle", "--bind-session"],
        &json!({"session_id":lead}).to_string(),
        "working",
    );
    notify(&background, "working");
    assert!(status(&daemon, &task)["unread_reply"].is_null());
    // Hook commands from a running older desktop still report attention alone.
    signal(&["idle", &completion(&lead)], "", "idle");
    assert!(status(&daemon, &task)["unread_reply"].is_null());
    notify(&lead, "idle");
    let reply = status(&daemon, &task)["unread_reply"].clone();
    assert_eq!(reply["execution_id"], id);
    notify(&background, "idle");
    signal(&["waiting"], "", "waiting");
    signal(&["idle"], "", "idle");
    assert_eq!(status(&daemon, &task)["unread_reply"], reply);
    daemon.stop();
}

#[test]
fn a_claude_reply_survives_background_work_restart_and_delayed_reads() {
    let mut daemon = harness();
    let task = create(&daemon, "Replies", [0, 0]);
    let id = open_session(&daemon, &task, "claude", "chat");
    let payload = r#"{"background_tasks":[{"status":"running"}]}"#;
    hook(&daemon, &id, &["idle", "--unless-background"], payload);
    let legacy = status(&daemon, &task);
    assert_eq!(legacy["sessions"][0]["attention"], "working");
    assert!(legacy["unread_reply"].is_null());
    hook(
        &daemon,
        &id,
        &["idle", "--turn-complete", "--unless-background"],
        payload,
    );
    let first = status(&daemon, &task);
    assert_eq!(first["sessions"][0]["attention"], "working");
    let first = &first["unread_reply"];
    assert_eq!(first["execution_id"], id);
    let completion = json!({"version":PROTOCOL_VERSION,"kind":"session_event","request_id":"second",
        "execution_id":id,"state":"idle","turn_complete":true});
    let completed = daemon.client().call(&completion);
    let second = &completed["change"]["todo"]["unread_reply"];
    assert_eq!(second["execution_id"], id);
    assert_ne!(first["token"], second["token"]);
    let manual = daemon.client().call(&json!({
        "version":PROTOCOL_VERSION, "kind":"set_task_status", "request_id":"manual",
        "id":task["id"], "expected_revision":completed["change"]["todo"]["revision"], "status":"blocked",
    }));
    assert_eq!(
        manual["change"]["todo"]["manual_status"], "blocked",
        "{manual}"
    );
    close_session(&daemon, &id, "chat");
    daemon.stop();
    daemon.start();
    let saved = status(&daemon, &task);
    assert_eq!(&saved["unread_reply"], second);
    assert_eq!(saved["manual_status"], "blocked");
    let read = |key: &str, reply: &Value| {
        json!({"version":PROTOCOL_VERSION,"kind":"mark_reply_read",
        "request_id":key,"id":task["id"],"token":reply["token"]})
    };
    assert_eq!(
        daemon.client().call(&read("late", first))["kind"],
        "session_event_ignored"
    );
    assert_eq!(status(&daemon, &task), saved);
    let reply = daemon.client().call(&read("now", second));
    assert_eq!(reply["kind"], "mutation", "{reply}");
    assert!(reply["change"]["todo"]["unread_reply"].is_null());
    assert_eq!(daemon.client().call(&completion), completed);
    assert_eq!(daemon.client().call(&read("now", second)), reply);
    assert_eq!(
        daemon.client().call(&read("duplicate", second))["kind"],
        "session_event_ignored"
    );
    let after = status(&daemon, &task);
    assert!(after["unread_reply"].is_null());
    assert_eq!(after["manual_status"], "blocked");
    assert_eq!(after["revision"], saved["revision"]);
    daemon.stop();
}

#[test]
fn late_replies_do_not_reset_attention_or_reappear_after_a_read() {
    let mut daemon = harness();
    let task = create(&daemon, "Delay", [0, 0]);
    let id = open_session(&daemon, &task, "claude", "delayed");
    daemon.client().call(
        &json!({"version":PROTOCOL_VERSION,"kind":"session_event","request_id":"working",
        "execution_id":id,"state":"working","observed_at":30}),
    );
    let finish = |key: &str, time| {
        daemon.client().call(
            &json!({"version":PROTOCOL_VERSION,"kind":"session_event","request_id":key,
        "execution_id":id,"state":"idle","turn_complete":true,"observed_at":time}),
        )
    };
    let reply = finish("finish", 20);
    let saved = &reply["change"]["todo"];
    assert_eq!(saved["sessions"][0]["attention"], "working");
    assert_eq!(saved["unread_reply"]["execution_id"], id);
    daemon.client().call(
        &json!({"version":PROTOCOL_VERSION,"kind":"mark_reply_read","request_id":"read",
        "id":task["id"],"token":saved["unread_reply"]["token"]}),
    );
    finish("duplicate", 20);
    finish("older", 10);
    assert!(status(&daemon, &task)["unread_reply"].is_null());
    daemon.stop();
}
