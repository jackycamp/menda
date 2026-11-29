mod support;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::Instant;

use serde_json::{Value, json};
use support::{Daemon, create, request};

#[test]
fn todo_survives_disconnect_restart_and_duplicate_retry_without_execution() {
    let mut daemon = Daemon::new();
    daemon.start();
    let first = daemon.client().call(&create(&daemon, "save-1"));
    assert_eq!(first["kind"], "mutation");
    assert_eq!(first["change"]["todo"]["status"], "todo");
    let id = first["change"]["todo"]["id"].as_str().expect("Todo ID");
    let mut get = request("get_todo", "get");
    get["id"] = json!(id);
    let todo = daemon.client().call(&get);
    assert_eq!(todo["todo"], first["change"]["todo"]);
    daemon.stop();
    daemon.start();
    assert_eq!(daemon.client().call(&create(&daemon, "save-1")), first);
    assert_eq!(daemon.client().call(&get), todo);
    let snapshot = daemon.client().call(&request("snapshot", "snapshot"));
    assert_eq!(snapshot["cursor"], first["cursor"]);
    assert_eq!(snapshot["todos"].as_array().expect("Todos").len(), 1);
    assert_eq!(snapshot["projects"].as_array().expect("projects").len(), 1);
    assert_eq!(
        snapshot["todos"][0]["status"], "todo",
        "restart never dispatches Todo tasks"
    );
    for directory in ["artifacts", "worktrees"] {
        assert_eq!(
            fs::read_dir(daemon.directory.path().join(directory))
                .expect("private directory")
                .count(),
            0,
            "no execution resources created"
        );
    }
    daemon.stop();
}

#[test]
fn territory_task_title_and_exact_hex_are_validated_by_the_daemon() {
    let mut daemon = Daemon::new();
    daemon.start();
    let mut client = daemon.client();
    assert_eq!(
        client.call(&request("get_config", "capabilities"))["desktop_task_placement"],
        true,
        "an older daemon does not advertise title-only exact placement"
    );
    let mut project = request("register_project", "project");
    project["repo_path"] = json!(daemon.repo_path());
    project["name"] = json!("Example territory");
    project["hex"] = json!([8, -3]);
    let registered = client.call(&project);
    assert_eq!(registered["kind"], "project");
    let project_id = &registered["project"]["id"];

    let task = |id, title, hex| {
        let mut task = request("create_territory_task", id);
        task["project_id"] = project_id.clone();
        task["title"] = json!(title);
        task["hex"] = json!(hex);
        task
    };
    for (id, title, cell, code) in [
        ("blank", " \t ", [8, -2], "validation"),
        ("unreserved", "Too far", [8, 0], "hex_not_available"),
        (
            "out-of-bounds",
            "Outside the map",
            [i32::MAX, 0],
            "hex_not_available",
        ),
    ] {
        assert_eq!(client.call(&task(id, title, cell))["code"], code);
    }
    let create = task("title-only", "Inspect the build", [8, -2]);
    let created = client.call(&create);
    assert_eq!(created["kind"], "mutation");
    assert_eq!(created["change"]["todo"]["title"], "Inspect the build");
    assert_eq!(created["change"]["todo"]["objective"], "");
    assert_eq!(created["change"]["todo"]["status"], "todo");
    let task_id = &created["change"]["todo"]["id"];
    assert_eq!(
        client.call(&create),
        created,
        "a retry keeps the same task ID"
    );
    assert_eq!(
        client.call(&task("occupied", "Cannot replace", [8, -2]))["code"],
        "hex_not_available"
    );

    daemon.stop();
    daemon.start();
    let snapshot = daemon.client().call(&request("snapshot", "after-restart"));
    assert_eq!(snapshot["todos"], json!([created["change"]["todo"]]));
    assert_eq!(
        snapshot["cursor"], created["cursor"],
        "failed requests did not create events"
    );
    let placement = snapshot["placements"]
        .as_array()
        .expect("placements")
        .iter()
        .find(|placement| placement["target"]["id"] == *task_id)
        .expect("saved task placement");
    assert_eq!(placement["target"]["kind"], "task");
    assert_eq!(placement["hex"], json!([8, -2]));
    daemon.stop();
}

#[test]
fn supervised_start_requires_an_objective_but_manual_sessions_do_not() {
    for (operation, simulation, fixture_execution) in [
        ("start", false, false),
        ("start", true, false),
        ("start_fixture", false, true),
    ] {
        let mut daemon = Daemon::new();
        daemon.simulation = simulation;
        daemon.fixture_execution = fixture_execution;
        fs::write(
            daemon.directory.path().join("menda.conf"),
            "agent codex command /missing/codex\nworktree_directory worktrees\n",
        )
        .expect("provider-free test configuration");
        daemon.start();
        let mut client = daemon.client();
        let mut project = request("register_project", "project");
        project["repo_path"] = json!(daemon.repo_path());
        let registered = client.call(&project);
        assert_eq!(registered["kind"], "project");

        let mut create = request("create_territory_task", "title-only");
        create["project_id"] = registered["project"]["id"].clone();
        create["title"] = json!("Inspect the build");
        let created = client.call(&create);
        assert_eq!(created["kind"], "mutation");
        let task = &created["change"]["todo"];
        let snapshot = client.call(&request("snapshot", "before-start"));

        let mut start = request(operation, "stale-start");
        start["id"] = task["id"].clone();
        start["expected_revision"] = json!(0);
        assert_eq!(client.call(&start)["code"], "stale_revision");
        start["request_id"] = json!("start");
        start["expected_revision"] = task["revision"].clone();
        let rejected = client.call(&start);
        assert_eq!(
            rejected["code"], "validation",
            "wrong result for {operation} in simulation={simulation}: {rejected}"
        );
        assert_eq!(
            rejected["message"],
            "Add an objective before starting a supervised run."
        );
        let after = client.call(&request("snapshot", "after-start"));
        assert_eq!(after["todos"], snapshot["todos"]);
        assert_eq!(after["cursor"], snapshot["cursor"]);

        if !simulation && !fixture_execution {
            let mut session = request("get_main_session", "manual-session");
            session["id"] = task["id"].clone();
            let session = client.call(&session);
            assert_eq!(session["kind"], "main_session");
            assert_eq!(session["id"], task["id"]);
            assert_eq!(session["workspace"]["path"], daemon.repo_path());
            assert!(session["session_id"].is_null());
        }

        daemon.stop();
        let connection = rusqlite::Connection::open_with_flags(
            daemon.directory.path().join("menda.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("fixture database");
        let reservations: u32 = connection
            .query_row("SELECT count(*) FROM workspace_reservations", [], |row| {
                row.get(0)
            })
            .expect("workspace reservations");
        assert_eq!(reservations, 0);
    }
}

#[test]
fn live_subscription_and_reconnect_replay_ordered_changes_without_gaps() {
    let mut daemon = Daemon::new();
    daemon.start();
    let mut subscriber = daemon.client();
    let initial =
        subscriber.call(&json!({"version":8,"request_id":"watch","kind":"subscribe","after":null}));
    assert_eq!(initial["kind"], "snapshot");
    let create_response = daemon.client().call(&create(&daemon, "create"));
    let first = subscriber.receive();
    assert_eq!(first["kind"], "events");
    assert_eq!(first["events"][0]["payload"], create_response["change"]);
    assert_eq!(first["cursor"], create_response["cursor"]);
    drop(subscriber);
    let edit = json!({"version":8,"request_id":"edit","kind":"update_todo", "id":create_response["change"]["todo"]["id"],"expected_revision":1,"draft":{
        "repo_path":daemon.repo_path(),"title":"Edited greeting","objective":"Add a greeting and a test","acceptance":"Tests still pass"
    }});
    let edited = daemon.client().call(&edit);
    assert_eq!(edited["change"]["todo"]["revision"], 2);
    assert_eq!(
        daemon.client().call(&edit),
        edited,
        "duplicate edit returns original result"
    );
    let replay = daemon.client().call(
        &json!({"version":8,"request_id":"reconnect","kind":"subscribe","after":first["cursor"]}),
    );
    assert_eq!(replay["events"].as_array().expect("replay events").len(), 1);
    assert_eq!(replay["events"][0]["event_type"], "WorkstreamUpdated");
    assert_eq!(replay["events"][0]["payload"], edited["change"]);
    assert_eq!(replay["cursor"], edited["cursor"]);
    assert_eq!(replay["more"], false);
    let reset = daemon.client().call(&json!({"version":8,"request_id":"reset","kind":"subscribe","after":{"database_id":"other-database","sequence":999}}));
    assert_eq!(reset["kind"], "snapshot");
    assert_eq!(reset["todos"][0], edited["change"]["todo"]);
    daemon.stop();
}

#[test]
fn ipc_works_without_a_display_in_each_execution_mode() {
    for (simulation, fixture_execution, mode) in [
        (false, false, "preparation"),
        (true, false, "simulation"),
        (false, true, "fixture_execution"),
    ] {
        let mut daemon = Daemon::new();
        daemon.simulation = simulation;
        daemon.fixture_execution = fixture_execution;
        let output = daemon
            .cli(&request("ping", "without-display"))
            .wait_with_output()
            .expect("IPC client completed");
        assert!(
            output.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let value: Value = serde_json::from_slice(&output.stdout).expect("JSON reply");
        assert_eq!(value["kind"], "pong");
        assert_eq!(value["mode"], mode);
        daemon.stop();
    }
}

#[test]
fn concurrent_automatic_startup_has_one_authoritative_daemon() {
    let mut daemon = Daemon::new();
    let clients: Vec<_> = (0..8)
        .map(|i| daemon.cli(&request("ping", &format!("ping-{i}"))))
        .collect();
    let mut pids = Vec::new();
    for child in clients {
        let output = child.wait_with_output().expect("CLI client completed");
        assert!(
            output.status.success(),
            "client failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let value: Value = serde_json::from_slice(&output.stdout).expect("JSON reply");
        assert_eq!(value["kind"], "pong");
        pids.push(value["pid"].clone());
    }
    assert!(
        pids.iter().all(|pid| *pid == pids[0]),
        "racing clients reached different daemons: {pids:?}"
    );
    let saved = daemon
        .cli(&create(&daemon, "via-cli"))
        .wait_with_output()
        .expect("CLI create");
    assert!(
        saved.status.success(),
        "{}",
        String::from_utf8_lossy(&saved.stderr)
    );
    let list = daemon
        .cli(&request("list_todos", "list"))
        .wait_with_output()
        .expect("CLI list");
    assert!(list.status.success());
    let list: Value = serde_json::from_slice(&list.stdout).expect("list JSON");
    assert_eq!(list["todos"].as_array().expect("Todos").len(), 1);
    daemon.start(); // A second daemon must fail without unlinking the owner's socket.
    daemon.expect_redundant_start_exit();
    assert_eq!(
        daemon.client().call(&request("ping", "still-owned"))["pid"],
        pids[0]
    );
    daemon.stop();
}

#[test]
fn protocol_errors_bad_frames_and_stale_edits_do_not_mutate_state() {
    let mut daemon = Daemon::new();
    daemon.start();
    let mut client = daemon.client();
    let mut bad_version = create(&daemon, "bad-version");
    bad_version["version"] = json!(99);
    assert_eq!(client.call(&bad_version)["code"], "incompatible_version");
    assert_eq!(
        client.call(&json!({"version":8,"request_id":"start","kind":"start"}))["code"],
        "invalid_request"
    );
    let mut bad_draft = create(&daemon, "invalid");
    bad_draft["draft"]["title"] = json!(" \t ");
    assert_eq!(client.call(&bad_draft)["code"], "validation");
    let saved = client.call(&create(&daemon, "save"));
    let mut changed = create(&daemon, "save");
    changed["draft"]["title"] = json!("Different objective");
    assert_eq!(client.call(&changed)["code"], "request_id_conflict");
    let mut edit = request("update_todo", "stale");
    edit["id"] = saved["change"]["todo"]["id"].clone();
    edit["expected_revision"] = json!(0);
    edit["draft"] = create(&daemon, "draft")["draft"].clone();
    assert_eq!(client.call(&edit)["code"], "stale_revision");
    let mut oversized = UnixStream::connect(daemon.socket()).expect("connect oversized client");
    oversized
        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .expect("timeout");
    let _ = oversized.write_all(&vec![b'x'; 65_537]);
    let mut line = String::new();
    BufReader::new(oversized)
        .read_line(&mut line)
        .expect("frame error response");
    let error: Value = serde_json::from_str(&line).expect("frame JSON error");
    assert_eq!(error["code"], "invalid_frame");
    let snapshot = client.call(&request("snapshot", "inspect"));
    assert_eq!(snapshot["cursor"]["sequence"], 1);
    assert_eq!(snapshot["todos"][0], saved["change"]["todo"]);
    daemon.stop();
}

#[test]
fn stale_socket_is_replaced_only_after_ownership_and_permissions_are_private() {
    let mut daemon = Daemon::new();
    fs::create_dir(daemon.directory.path().join("run")).expect("run dir");
    fs::set_permissions(
        daemon.directory.path().join("run"),
        fs::Permissions::from_mode(0o700),
    )
    .expect("private run");
    drop(UnixListener::bind(daemon.socket()).expect("stale socket"));
    daemon.start();
    assert_eq!(
        daemon.client().call(&request("ping", "ping"))["kind"],
        "pong"
    );
    for directory in ["", "run", "logs", "artifacts", "worktrees"] {
        assert_eq!(
            fs::metadata(daemon.directory.path().join(directory))
                .expect("directory metadata")
                .mode()
                & 0o777,
            0o700
        );
    }
    for file in [
        "run/menda.sock",
        "run/mendad.pid",
        "run/mendad.lock",
        "menda.db",
        "menda.db-wal",
        "menda.db-shm",
    ] {
        assert_eq!(
            fs::metadata(daemon.directory.path().join(file))
                .expect("file metadata")
                .mode()
                & 0o777,
            0o600,
            "{file}"
        );
    }
    let lock_before = fs::metadata(daemon.directory.path().join("run/mendad.lock"))
        .expect("lock inode")
        .ino();
    daemon.stop();
    daemon.start();
    let _ = daemon.client().call(&request("ping", "restart"));
    assert_eq!(
        fs::metadata(daemon.directory.path().join("run/mendad.lock"))
            .expect("lock inode")
            .ino(),
        lock_before
    );
    daemon.stop();
}

#[test]
fn database_write_wait_does_not_block_async_ping_service() {
    let mut daemon = Daemon::new();
    daemon.start();
    daemon.client().call(&request("ping", "ready"));
    let external = rusqlite::Connection::open(daemon.directory.path().join("menda.db"))
        .expect("fixture external database connection");
    external
        .execute_batch("BEGIN IMMEDIATE")
        .expect("hold write lock");
    let mut writer = daemon.client();
    writer.send(&create(&daemon, "waiting"));
    std::thread::sleep(std::time::Duration::from_millis(100));
    let start = Instant::now();
    assert_eq!(
        daemon.client().call(&request("ping", "responsive"))["kind"],
        "pong"
    );
    assert!(
        start.elapsed() < std::time::Duration::from_secs(1),
        "SQLite blocked the async runtime"
    );
    external
        .execute_batch("ROLLBACK")
        .expect("release fixture lock");
    let response = writer.receive();
    assert_eq!(response["kind"], "mutation", "{response}");
    daemon.stop();
}

#[test]
fn incompatible_existing_daemon_is_reported_without_starting_another_writer() {
    let daemon = Daemon::new();
    let run = daemon.directory.path().join("run");
    fs::create_dir(&run).expect("run dir");
    fs::set_permissions(&run, fs::Permissions::from_mode(0o700)).expect("private run dir");
    let listener = UnixListener::bind(daemon.socket()).expect("fixture incompatible daemon");
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept handshake");
        let mut reader = BufReader::new(stream.try_clone().expect("clone fixture stream"));
        let mut line = String::new();
        reader.read_line(&mut line).expect("handshake request");
        let request: Value = serde_json::from_str(&line).expect("handshake JSON");
        writeln!(
            stream,
            "{}",
            json!({"version":request["version"].as_u64().expect("client protocol")+1,"request_id":request["request_id"],"mode":"preparation","kind":"pong","pid":123})
        )
        .expect("incompatible reply");
    });
    let output = daemon
        .cli(&create(&daemon, "must-not-save"))
        .wait_with_output()
        .expect("CLI finished");
    server.join().expect("fixture server completed");
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    let version = request("ping", "current-protocol")["version"]
        .as_u64()
        .expect("test protocol");
    assert!(error.contains(&format!(
        "incompatible daemon protocol (client {version}, daemon {})",
        version + 1
    )));
    assert!(error.contains("Restart mendad"));
    assert!(error.contains("Build both binaries first"));
    assert!(
        !daemon.directory.path().join("menda.db").exists(),
        "client must not start a second writer"
    );
    assert!(!run.join("mendad.lock").exists());
}

#[test]
fn disconnected_save_can_be_retried_without_duplicate_and_restart_after_crash_is_fenced() {
    let mut daemon = Daemon::new();
    daemon.start();
    let mut client = daemon.client();
    client.send(&create(&daemon, "lost-reply"));
    drop(client);
    let saved = daemon.client().call(&create(&daemon, "lost-reply"));
    assert_eq!(saved["kind"], "mutation");
    // Kill the daemon process owned by this test, retaining its socket and PID file.
    daemon.crash();
    daemon.start();
    assert_eq!(daemon.client().call(&create(&daemon, "lost-reply")), saved);
    let snapshot = daemon.client().call(&request("snapshot", "after-crash"));
    assert_eq!(snapshot["todos"].as_array().expect("Todos").len(), 1);
    assert_eq!(snapshot["cursor"]["sequence"], 1);
    assert_eq!(snapshot["todos"][0]["status"], "todo");
    daemon.stop();
}

#[test]
fn insecure_directories_and_symlink_database_are_rejected_before_services_start() {
    for symlink_database in [false, true] {
        let daemon = Daemon::new();
        if symlink_database {
            let outside = tempfile::NamedTempFile::new().expect("unrelated file");
            fs::write(outside.path(), b"untouched").expect("fixture content");
            std::os::unix::fs::symlink(outside.path(), daemon.directory.path().join("menda.db"))
                .expect("database symlink");
            let output = std::process::Command::new(env!("CARGO_BIN_EXE_mendad"))
                .arg("--data-dir")
                .arg(daemon.directory.path())
                .output()
                .expect("reject symlink");
            assert!(!output.status.success());
            assert!(String::from_utf8_lossy(&output.stderr).contains("regular file"));
            assert_eq!(
                fs::read(outside.path()).expect("preserved file"),
                b"untouched"
            );
        } else {
            fs::set_permissions(daemon.directory.path(), fs::Permissions::from_mode(0o755))
                .expect("insecure directory");
            let output = std::process::Command::new(env!("CARGO_BIN_EXE_mendad"))
                .arg("--data-dir")
                .arg(daemon.directory.path())
                .output()
                .expect("reject permissions");
            assert!(!output.status.success());
            assert!(String::from_utf8_lossy(&output.stderr).contains("no group or other access"));
            assert!(!daemon.directory.path().join("menda.db").exists());
        }
        assert!(!daemon.socket().exists());
    }
}

#[test]
fn repository_registration_resolves_aliases_and_defaults_without_execution_readiness() {
    let mut daemon = Daemon::new();
    let config = daemon.directory.path().join("menda.conf");
    fs::write(&config,"default_base_branch current\nagent codex command /missing/codex\nagent claude command /missing/claude\nmax_process_retries 0\nstep_timeout_seconds 25\nunattended_execution yes\n").expect("fixture config");
    let repo = std::path::PathBuf::from(daemon.repo_path());
    fs::write(repo.join("dirty.txt"), b"user changes").expect("dirty source");
    fs::create_dir(repo.join("nested")).expect("repository subdirectory");
    let alias = daemon.directory.path().join("alias");
    std::os::unix::fs::symlink(repo.join("nested"), &alias).expect("repository alias");
    daemon.start();
    let register =
        json!({"version":8,"request_id":"register","kind":"register_project","repo_path":alias});
    let registered = daemon.client().call(&register);
    assert_eq!(registered["kind"], "project");
    assert_eq!(registered["project"]["repo_path"], daemon.repo_path());
    assert_eq!(
        registered["project"]["registration"]["default_base_branch"],
        "main"
    );
    assert_eq!(
        daemon.client().call(&register),
        registered,
        "registration retry is idempotent"
    );
    let mut draft = create(&daemon, "save");
    draft["draft"]["repo_path"] = json!(alias);
    draft["draft"]["base_branch"] = json!("missing-branch");
    let saved = daemon.client().call(&draft);
    assert_eq!(saved["kind"], "mutation");
    assert_eq!(
        saved["change"]["project"]["id"],
        registered["project"]["id"]
    );
    let planned = &saved["change"]["todo"]["planned"];
    assert_eq!(
        planned["implementation"]["agent"]["command"],
        "/missing/codex"
    );
    assert_eq!(planned["implementation"]["agent"]["model"], Value::Null);
    assert_eq!(planned["base_branch"], "main");
    assert_eq!(planned["base_branch_choice"], "current");
    assert!(
        planned["base_branch_issue"].is_null(),
        "legacy base override does not control normal Start"
    );
    assert_eq!(planned["unattended_default"], true);
    assert_eq!(
        planned["unattended_opt_in"], false,
        "Save never grants unattended consent"
    );
    assert_eq!(planned["step_timeout_seconds"], 25);
    assert_eq!(saved["change"]["todo"]["status"], "todo");
    let snapshot = daemon
        .client()
        .call(&request("snapshot", "registered-snapshot"));
    assert_eq!(snapshot["projects"].as_array().expect("projects").len(), 1);
    assert_eq!(snapshot["cursor"]["sequence"], 2);
    let initial = json!({"database_id":snapshot["cursor"]["database_id"],"sequence":0});
    let replay = daemon
        .client()
        .call(&json!({"version":8,"request_id":"events","kind":"subscribe","after":initial}));
    assert_eq!(replay["events"][0]["event_type"], "ProjectRegistered");
    assert_eq!(replay["events"][0]["workstream_id"], Value::Null);
    assert_eq!(replay["events"][1]["event_type"], "WorkstreamCreated");
    assert_eq!(
        fs::read(repo.join("dirty.txt")).expect("source preserved"),
        b"user changes"
    );
    daemon.stop();
}

#[test]
fn deletion_is_broadcast_replayed_and_durable_with_stale_confirmation_protection() {
    let mut daemon = Daemon::new();
    daemon.start();
    let saved = daemon
        .client()
        .call(&create(&daemon, "create-delete-target"));
    let id = saved["change"]["todo"]["id"].clone();
    let mut subscriber = daemon.client();
    subscriber.call(&json!({"version":8,"request_id":"watch-delete","kind":"subscribe","after":saved["cursor"]}));
    let mut edited = create(&daemon, "edit-before-delete");
    edited["kind"] = json!("update_todo");
    edited["id"] = id.clone();
    edited["expected_revision"] = json!(1);
    edited["draft"]["title"] = json!("Changed since confirmation");
    let edited = daemon.client().call(&edited);
    assert_eq!(edited["change"]["todo"]["revision"], 2);
    let update_event = subscriber.receive();
    assert_eq!(update_event["events"][0]["event_type"], "WorkstreamUpdated");
    let mut deletion = json!({"version":8,"request_id":"delete-target","kind":"delete_todo","id":id,"expected_revision":1});
    assert_eq!(daemon.client().call(&deletion)["code"], "stale_revision");
    deletion["expected_revision"] = json!(2);
    let deleted = daemon.client().call(&deletion);
    assert_eq!(deleted["kind"], "deleted");
    // Failed mutations may wake subscribers without advancing the durable cursor.
    let event = loop {
        let event = subscriber.receive();
        if !event["events"].as_array().expect("event batch").is_empty() {
            break event;
        }
    };
    assert_eq!(event["events"][0]["event_type"], "WorkstreamDeleted");
    assert_eq!(event["events"][0]["payload"]["deleted_todo_id"], id);
    assert_eq!(event["cursor"], deleted["cursor"]);
    assert_eq!(
        daemon.client().call(&deletion),
        deleted,
        "retry returns original deletion without another event"
    );
    assert_eq!(
        daemon
            .client()
            .call(&json!({"version":8,"request_id":"get-deleted","kind":"get_todo","id":id}))["code"],
        "not_found"
    );
    let snapshot = daemon.client().call(&request("snapshot", "after-delete"));
    assert!(snapshot["todos"].as_array().expect("Todos").is_empty());
    assert_eq!(snapshot["projects"].as_array().expect("projects").len(), 1);
    drop(subscriber);
    daemon.stop();
    daemon.start();
    assert_eq!(daemon.client().call(&deletion), deleted);
    let replay=daemon.client().call(&json!({"version":8,"request_id":"replay-delete","kind":"subscribe","after":edited["cursor"]}));
    assert_eq!(replay["events"].as_array().expect("events").len(), 1);
    assert_eq!(replay["events"][0]["payload"]["deleted_todo_id"], id);
    assert!(
        daemon
            .client()
            .call(&request("list_todos", "empty-after-restart"))["todos"]
            .as_array()
            .expect("Todos")
            .is_empty()
    );
    daemon.stop();
}

#[test]
fn failed_start_finalization_still_publishes_committed_intent_to_subscribers() {
    let mut daemon = Daemon::new();
    daemon.fixture_execution = true;
    fs::write(
        daemon.directory.path().join("menda.conf"),
        "worktree_directory worktrees\n",
    )
    .expect("isolated worktree configuration");
    daemon.start();
    let saved = daemon.client().call(&create(&daemon, "create"));
    let task = &saved["change"]["todo"];
    let mut subscriber = daemon.client();
    let initial =
        subscriber.call(&json!({"version":8,"request_id":"watch","kind":"subscribe","after":null}));
    assert_eq!(initial["todos"][0]["status"], "todo");
    let connection = rusqlite::Connection::open(daemon.directory.path().join("menda.db"))
        .expect("fixture database");
    connection.execute_batch("CREATE TRIGGER fail_finish BEFORE INSERT ON events WHEN NEW.event_type='ExecutionLaunchIntended' BEGIN SELECT RAISE(ABORT,'interrupted finalization'); END;").expect("inject final transaction failure");
    let response = daemon.client().call(&json!({"version":8,"request_id":"start","kind":"start_fixture","id":task["id"],"expected_revision":task["revision"]}));
    assert_eq!(response["code"], "storage_error");
    let event = subscriber.receive();
    assert_eq!(event["kind"], "events");
    assert_eq!(
        event["events"][0]["event_type"],
        "WorkspaceProvisioningIntended"
    );
    let observed = &event["events"][0]["payload"]["todo"];
    assert_eq!(observed["status"], "blocked");
    assert_eq!(observed["managed"]["state"]["stage"], "intent");
    let authoritative = daemon
        .client()
        .call(&json!({"version":8,"request_id":"get","kind":"get_todo","id":task["id"]}));
    assert_eq!(
        observed, &authoritative["todo"],
        "subscriber must receive the committed authoritative state despite failed finalization"
    );
    daemon.stop();
}
