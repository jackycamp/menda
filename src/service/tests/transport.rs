use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::{Duration, Instant};

use super::support::{
    PROTOCOL_VERSION, ServiceFixture, create, frontend_stdout, request, service_child,
};
use fs2::FileExt;
use serde_json::{Value, json};

#[test]
fn todo_survives_disconnect_restart_and_duplicate_retry_without_execution() {
    let mut daemon = ServiceFixture::new();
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
    assert_eq!(
        fs::read_dir(daemon.directory.path().join("artifacts"))
            .expect("private artifacts directory")
            .count(),
        0,
        "no execution resources were created"
    );
    assert!(!daemon.directory.path().join("worktrees").exists());
    daemon.stop();
}

#[test]
fn territory_task_creation_keeps_generated_and_explicit_titles_at_the_requested_hexes() {
    let mut daemon = ServiceFixture::new();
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
    let blank = task("blank", " \t ", [9, -3]);
    let mut omitted = task("omitted", "", [8, -3]);
    omitted
        .as_object_mut()
        .expect("task request")
        .remove("title");
    let generated = [&blank, &omitted].map(|operation| {
        let reply = client.call(operation);
        assert_eq!(reply["kind"], "mutation");
        let saved_task = &reply["change"]["todo"];
        let title = saved_task["title"].as_str().expect("generated title");
        let (adjective, animal) = title.split_once('-').expect("adjective-animal title");
        for word in [adjective, animal] {
            assert!(!word.is_empty() && word.bytes().all(|byte| byte.is_ascii_lowercase()));
        }
        assert_eq!(saved_task["objective"], "");
        assert_eq!(saved_task["status"], "todo");
        reply
    });

    daemon.stop();
    daemon.start();
    let mut client = daemon.client();
    assert_eq!(
        client.call(&blank),
        generated[0],
        "a retry keeps the generated title"
    );
    let snapshot = client.call(&request("snapshot", "after-restart"));
    let saved_tasks = snapshot["todos"].as_array().expect("saved tasks");
    assert_eq!(saved_tasks.len(), 3);
    assert!(saved_tasks.contains(&created["change"]["todo"]));
    for reply in &generated {
        assert!(saved_tasks.contains(&reply["change"]["todo"]));
    }
    assert_eq!(
        snapshot["cursor"], generated[1]["cursor"],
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
fn live_subscription_and_reconnect_replay_ordered_changes_without_gaps() {
    let mut daemon = ServiceFixture::new();
    daemon.start();
    let mut subscriber = daemon.client();
    let initial = subscriber.call(
        &json!({"version":PROTOCOL_VERSION,"request_id":"watch","kind":"subscribe","after":null}),
    );
    assert_eq!(initial["kind"], "snapshot");
    let create_response = daemon.client().call(&create(&daemon, "create"));
    let first = subscriber.receive();
    assert_eq!(first["kind"], "events");
    assert_eq!(first["events"][0]["payload"], create_response["change"]);
    assert_eq!(first["cursor"], create_response["cursor"]);
    drop(subscriber);
    let edit = json!({"version":PROTOCOL_VERSION,"request_id":"edit","kind":"update_todo", "id":create_response["change"]["todo"]["id"],"expected_revision":1,"draft":{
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
        &json!({"version":PROTOCOL_VERSION,"request_id":"reconnect","kind":"subscribe","after":first["cursor"]}),
    );
    assert_eq!(replay["events"].as_array().expect("replay events").len(), 1);
    assert_eq!(replay["events"][0]["event_type"], "WorkstreamUpdated");
    assert_eq!(replay["events"][0]["payload"], edited["change"]);
    assert_eq!(replay["cursor"], edited["cursor"]);
    assert_eq!(replay["more"], false);
    let reset = daemon.client().call(&json!({"version":PROTOCOL_VERSION,"request_id":"reset","kind":"subscribe","after":{"database_id":"other-database","sequence":999}}));
    assert_eq!(reset["kind"], "snapshot");
    assert_eq!(reset["todos"][0], edited["change"]["todo"]);
    daemon.stop();
}

#[test]
fn ipc_works_without_a_display() {
    let mut daemon = ServiceFixture::new();
    daemon.start();
    let output = daemon
        .cli(&request("ping", "without-display"))
        .wait_with_output()
        .expect("IPC client completed");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(frontend_stdout(&output.stdout)).expect("JSON reply");
    assert_eq!(value["kind"], "pong");
    assert_eq!(value["request_id"], "without-display");
    assert_eq!(
        value["pid"],
        std::process::id(),
        "the listener runs inside its owner"
    );
    assert!(value.get("mode").is_none(), "{value}");
    daemon.stop();
}

#[test]
fn concurrent_clients_have_one_authoritative_service() {
    let mut daemon = ServiceFixture::new();
    daemon.start();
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
        let value: Value =
            serde_json::from_slice(frontend_stdout(&output.stdout)).expect("JSON reply");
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
    let list: Value = serde_json::from_slice(frontend_stdout(&list.stdout)).expect("list JSON");
    assert_eq!(list["todos"].as_array().expect("Todos").len(), 1);
    let second = service_child(daemon.directory.path())
        .stdin(std::process::Stdio::null())
        .output()
        .expect("try a second process");
    assert!(
        !second.status.success(),
        "second process must refuse ownership"
    );
    assert!(String::from_utf8_lossy(&second.stderr).contains("cannot lock"));
    assert_eq!(
        daemon.client().call(&request("ping", "still-owned"))["pid"],
        pids[0]
    );
    daemon.stop();
}

#[test]
fn retired_ipc_shutdown_does_not_stop_the_desktop_service() {
    let mut fixture = ServiceFixture::new();
    fixture.start();
    let mut client = fixture.client();
    let reply = client.call(&request("shutdown", "do-not-stop"));
    assert_eq!(reply["code"], "invalid_request");
    assert_eq!(
        client.call(&request("ping", "still-running"))["kind"],
        "pong"
    );
    fixture.stop();
}

#[test]
fn legacy_owner_fences_startup_before_database_and_socket_changes() {
    let mut fixture = ServiceFixture::new();
    let app_data = fixture.app_data();
    let lock = app_data.root.join("run/mendad.lock");
    let legacy_lock = crate::app_data::private_file(&lock).expect("open the legacy lock file");
    FileExt::try_lock_exclusive(&legacy_lock).expect("act as the legacy owner");
    let old_socket = UnixListener::bind(app_data.socket()).expect("old service socket");
    let inode = |path: &std::path::Path| fs::metadata(path).expect("owner file exists").ino();
    let lock_inode = inode(&lock);
    let socket_inode = inode(&app_data.socket());

    let Err(error) = crate::service::LocalService::start(app_data.clone()) else {
        panic!("opened the desktop service while the legacy owner held the lock");
    };
    assert!(format!("{error:#}").contains("older mendad"));
    assert!(!app_data.root.join("menda.db").exists());
    assert_eq!(inode(&lock), lock_inode);
    assert_eq!(inode(&app_data.socket()), socket_inode);

    drop(old_socket);
    FileExt::unlock(&legacy_lock).expect("release the fixture's legacy lock");
    drop(legacy_lock);
    fixture.start();
    assert_eq!(inode(&lock), lock_inode);
    assert_eq!(
        fixture.client().call(&request("ping", "after-legacy"))["kind"],
        "pong"
    );
    fixture.stop();
}

#[test]
fn protocol_errors_bad_frames_and_stale_edits_do_not_mutate_state() {
    let mut daemon = ServiceFixture::new();
    daemon.start();
    let mut client = daemon.client();
    let mut bad_version = create(&daemon, "bad-version");
    bad_version["version"] = json!(9); // Prior to interactive executions.
    assert_eq!(client.call(&bad_version)["code"], "incompatible_version");
    assert_eq!(
        client.call(&json!({"version":PROTOCOL_VERSION,"request_id":"start","kind":"start"}))["code"],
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
    let mut daemon = ServiceFixture::new();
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
    for directory in ["", "run", "artifacts"] {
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
    let mut daemon = ServiceFixture::new();
    daemon.start();
    daemon.client().call(&request("ping", "ready"));
    let external = rusqlite::Connection::open(daemon.directory.path().join("menda.db"))
        .expect("fixture external database connection");
    external
        .execute_batch("BEGIN IMMEDIATE")
        .expect("hold write lock");
    let mut writer = daemon.client();
    writer.send(&create(&daemon, "waiting"));
    // Let the liveness check queue behind the blocked write. Neither job may
    // prevent the socket listener from accepting the next ping connection.
    std::thread::sleep(crate::service::LIVENESS_INTERVAL + Duration::from_millis(100));
    let start = Instant::now();
    assert_eq!(
        daemon.client().call(&request("ping", "responsive"))["kind"],
        "pong"
    );
    assert!(
        start.elapsed() < Duration::from_secs(1),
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
fn sqlite_liveness_fault_keeps_the_same_listener_and_recovers() {
    use std::process::{Command, Stdio};

    let mut fixture = ServiceFixture::new();
    let log = fixture.directory.path().join("liveness.log");
    fixture.start_worker_with_stderr(Stdio::from(
        fs::File::create(&log).expect("create test log"),
    ));
    let mut client = fixture.client();
    let owner = client.call(&request("ping", "before-maintenance"))["pid"].clone();
    let saved = client.call(&create(&fixture, "liveness-task"));
    let id = &saved["change"]["todo"]["id"];
    let mut terminal_owner = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .expect("start test-owned terminal owner");
    let launch = client.call(&json!({
        "version": PROTOCOL_VERSION,
        "request_id": "before-fault",
        "kind": "start_interactive",
        "id": id,
        "provider": "codex",
        "owner_pid": terminal_owner.id(),
    }));
    assert_eq!(launch["kind"], "interactive_launch", "{launch}");
    let external = rusqlite::Connection::open(fixture.directory.path().join("menda.db"))
        .expect("open fixture database externally");
    external
        .execute_batch("BEGIN IMMEDIATE")
        .expect("hold the SQLite writer lock");
    drop(terminal_owner.stdin.take());
    assert!(
        terminal_owner
            .wait()
            .expect("reap fixture terminal owner")
            .success()
    );

    let deadline = Instant::now() + crate::service::LIVENESS_INTERVAL * 2;
    loop {
        let log = fs::read_to_string(&log).expect("read service diagnostic");
        if log.contains("session liveness check failed: database is locked") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the liveness job must hit SQLITE_BUSY: {log}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        fixture.client().call(&request("ping", "after-fault"))["pid"],
        owner
    );
    external
        .execute_batch("ROLLBACK")
        .expect("release the SQLite writer lock");

    let deadline = Instant::now() + crate::service::LIVENESS_INTERVAL * 2;
    let execution = loop {
        let reply = client.call(&json!({
            "version": PROTOCOL_VERSION,
            "request_id": "after-retry",
            "kind": "get_execution",
            "id": id,
            "execution_id": launch["execution_id"],
        }));
        if reply["execution"]["phase"]["phase"] == "interrupted" {
            break reply;
        }
        assert!(
            Instant::now() < deadline,
            "the same service must retry liveness: {reply}"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(execution["execution"]["phase"]["stopped"], true);
    assert_eq!(
        fixture.client().call(&request("ping", "after-retry-owner"))["pid"],
        owner
    );
}

#[test]
fn incompatible_existing_daemon_is_reported_without_starting_another_writer() {
    let daemon = ServiceFixture::new();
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
            json!({"version":12,"request_id":request["request_id"],"kind":"pong","pid":123})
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
    assert!(
        error.contains(&format!(
            "incompatible Menda protocol (client {version}, service 12)"
        )),
        "{error}"
    );
    assert!(
        error.contains("Quit the older Menda or mendad process"),
        "{error}"
    );
    assert!(
        !daemon.directory.path().join("menda.db").exists(),
        "client must not start a second writer"
    );
    assert!(!run.join("mendad.lock").exists());
}

#[test]
fn disconnected_save_can_be_retried_without_duplicate_and_restart_after_crash_is_fenced() {
    let mut daemon = ServiceFixture::new();
    daemon.start_crash_worker();
    let mut client = daemon.client();
    client.send(&create(&daemon, "lost-reply"));
    drop(client);
    let saved = daemon.client().call(&create(&daemon, "lost-reply"));
    assert_eq!(saved["kind"], "mutation");
    // Kill only the process the fixture owns and retain its stale socket.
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
fn restart_recovers_an_interactive_launch_whose_owner_crashed() {
    let mut fixture = ServiceFixture::new();
    fixture.start_crash_worker();
    let mut client = fixture.client();
    let owner = client.call(&request("ping", "owner"))["pid"].clone();
    let saved = client.call(&create(&fixture, "task-before-crash"));
    let id = &saved["change"]["todo"]["id"];
    let launch = client.call(&json!({
        "version": PROTOCOL_VERSION,
        "request_id": "launch-before-crash",
        "kind": "start_interactive",
        "id": id,
        "provider": "codex",
        "owner_pid": owner,
    }));
    assert_eq!(launch["kind"], "interactive_launch", "{launch}");
    drop(client);

    fixture.crash();
    fixture.start();
    let reply = fixture.client().call(&json!({
        "version": PROTOCOL_VERSION,
        "request_id": "run-after-crash",
        "kind": "get_execution",
        "id": id,
        "execution_id": launch["execution_id"],
    }));
    assert_eq!(
        reply["execution"]["phase"]["phase"], "interrupted",
        "{reply}"
    );
    assert_eq!(reply["execution"]["phase"]["stopped"], true, "{reply}");
    fixture.stop();
}

#[test]
fn insecure_directories_and_symlink_database_are_rejected_before_services_start() {
    for symlink_database in [false, true] {
        let daemon = ServiceFixture::new();
        if symlink_database {
            let outside = tempfile::NamedTempFile::new().expect("unrelated file");
            fs::write(outside.path(), b"untouched").expect("fixture content");
            std::os::unix::fs::symlink(outside.path(), daemon.directory.path().join("menda.db"))
                .expect("database symlink");
            let Err(error) = crate::service::LocalService::start(daemon.app_data()) else {
                panic!("service accepted a symlink database");
            };
            assert!(format!("{error:#}").contains("regular file"));
            assert_eq!(
                fs::read(outside.path()).expect("preserved file"),
                b"untouched"
            );
        } else {
            fs::set_permissions(daemon.directory.path(), fs::Permissions::from_mode(0o755))
                .expect("insecure directory");
            let error = crate::app_data::AppData::prepare(daemon.directory.path())
                .expect_err("reject insecure permissions");
            assert!(error.to_string().contains("no group or other access"));
            assert!(!daemon.directory.path().join("menda.db").exists());
        }
        assert!(!daemon.socket().exists());
    }
}

#[test]
fn a_project_uses_its_exact_nested_folder_even_inside_git() {
    let mut daemon = ServiceFixture::new();
    let config = daemon.directory.path().join("menda.conf");
    fs::write(&config,"default_base_branch current\nagent codex command /missing/codex\nagent claude command /missing/claude\nmax_process_retries 0\nstep_timeout_seconds 25\nunattended_execution yes\n").expect("fixture config");
    let repo = std::path::PathBuf::from(daemon.repo_path());
    let git = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["init", "--quiet", "--initial-branch=main"])
        .output()
        .expect("create a Git root for the nested-folder test");
    assert!(
        git.status.success(),
        "{}",
        String::from_utf8_lossy(&git.stderr)
    );
    fs::write(repo.join("dirty.txt"), b"user changes").expect("dirty source");
    let nested = repo.join("nested");
    fs::create_dir(&nested).expect("repository subdirectory");
    let alias = daemon.directory.path().join("alias");
    std::os::unix::fs::symlink(&nested, &alias).expect("repository alias");
    daemon.start();
    let register = json!({"version":PROTOCOL_VERSION,"request_id":"register","kind":"register_project","repo_path":alias});
    let registered = daemon.client().call(&register);
    assert_eq!(registered["kind"], "project");
    assert_eq!(registered["project"]["repo_path"], json!(nested));
    assert_eq!(registered["project"]["name"], "nested");
    assert!(registered["project"].get("registration").is_none());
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
    assert!(saved["change"]["todo"].get("planned").is_none());
    assert_eq!(saved["change"]["todo"]["status"], "todo");
    let snapshot = daemon
        .client()
        .call(&request("snapshot", "registered-snapshot"));
    assert_eq!(snapshot["projects"].as_array().expect("projects").len(), 1);
    assert_eq!(snapshot["cursor"]["sequence"], 2);
    let initial = json!({"database_id":snapshot["cursor"]["database_id"],"sequence":0});
    let replay = daemon
        .client()
        .call(&json!({"version":PROTOCOL_VERSION,"request_id":"events","kind":"subscribe","after":initial}));
    assert_eq!(replay["events"][0]["event_type"], "ProjectRegistered");
    assert_eq!(replay["events"][0]["workstream_id"], Value::Null);
    assert_eq!(replay["events"][1]["event_type"], "WorkstreamCreated");
    assert_eq!(
        fs::read(repo.join("dirty.txt")).expect("source preserved"),
        b"user changes"
    );
    let launch = daemon.client().call(&json!({
        "version":PROTOCOL_VERSION,"request_id":"start","kind":"start_interactive",
        "id":saved["change"]["todo"]["id"],"provider":"codex","owner_pid":std::process::id()
    }));
    assert_eq!(launch["directory"], json!(nested));
    assert_eq!(launch["command"], "/missing/codex");
    daemon.stop();
}

#[test]
fn a_plain_folder_can_register_and_start_a_session() {
    let mut fixture = ServiceFixture::new();
    let folder = fixture.directory.path().join("Plain folder");
    fs::create_dir(&folder).expect("plain project folder");
    let folder = folder.canonicalize().expect("canonical project folder");
    let source = folder.join("notes.txt");
    fs::write(&source, "local file").expect("fixture file");
    fixture.start();
    let mut client = fixture.client();
    let mut register = request("register_project", "register");
    for (path, code) in [
        (json!("relative"), "validation"),
        (json!(folder.join("missing")), "folder"),
        (json!(source), "folder"),
    ] {
        register["repo_path"] = path;
        assert_eq!(client.call(&register)["code"], code);
    }
    register["repo_path"] = json!(folder);
    let registered = client.call(&register);
    assert_eq!(registered["kind"], "project", "{registered}");
    assert_eq!(registered["project"]["repo_path"], json!(folder));
    assert_eq!(registered["project"]["name"], "Plain folder");
    let mut draft = create(&fixture, "task");
    draft["draft"]["repo_path"] = json!(folder);
    let task = client.call(&draft);
    assert_eq!(task["kind"], "mutation", "{task}");
    let launch = client.call(&json!({
        "version":PROTOCOL_VERSION,"request_id":"start","kind":"start_interactive",
        "id":task["change"]["todo"]["id"],"provider":"codex","owner_pid":std::process::id()
    }));
    assert_eq!(launch["kind"], "interactive_launch", "{launch}");
    assert_eq!(launch["directory"], json!(folder));
    assert!(!folder.join(".git").exists());
    assert!(!folder.join("missing").exists());
    assert_eq!(
        fs::read_to_string(source).expect("source untouched"),
        "local file"
    );
    drop(client);
    fixture.stop();
}

#[test]
fn deletion_is_broadcast_replayed_and_durable_with_stale_confirmation_protection() {
    let mut daemon = ServiceFixture::new();
    daemon.start();
    let saved = daemon
        .client()
        .call(&create(&daemon, "create-delete-target"));
    let id = saved["change"]["todo"]["id"].clone();
    let mut subscriber = daemon.client();
    subscriber.call(&json!({"version":PROTOCOL_VERSION,"request_id":"watch-delete","kind":"subscribe","after":saved["cursor"]}));
    let mut edited = create(&daemon, "edit-before-delete");
    edited["kind"] = json!("update_todo");
    edited["id"] = id.clone();
    edited["expected_revision"] = json!(1);
    edited["draft"]["title"] = json!("Changed since confirmation");
    let edited = daemon.client().call(&edited);
    assert_eq!(edited["change"]["todo"]["revision"], 2);
    let update_event = subscriber.receive();
    assert_eq!(update_event["events"][0]["event_type"], "WorkstreamUpdated");
    let mut deletion = json!({"version":PROTOCOL_VERSION,"request_id":"delete-target","kind":"delete_todo","id":id,"expected_revision":1});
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
            .call(&json!({"version":PROTOCOL_VERSION,"request_id":"get-deleted","kind":"get_todo","id":id}))["code"],
        "not_found"
    );
    let snapshot = daemon.client().call(&request("snapshot", "after-delete"));
    assert!(snapshot["todos"].as_array().expect("Todos").is_empty());
    assert_eq!(snapshot["projects"].as_array().expect("projects").len(), 1);
    drop(subscriber);
    daemon.stop();
    daemon.start();
    assert_eq!(daemon.client().call(&deletion), deleted);
    let replay=daemon.client().call(&json!({"version":PROTOCOL_VERSION,"request_id":"replay-delete","kind":"subscribe","after":edited["cursor"]}));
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
fn retired_routes_are_unavailable_without_affecting_desktop_snapshots() {
    let mut daemon = ServiceFixture::new();
    daemon.start();
    let mut client = daemon.client();
    let saved = client.call(&create(&daemon, "save"));
    let task = &saved["change"]["todo"];
    let initial = client.call(&request("snapshot", "before"));
    assert_eq!(initial["kind"], "snapshot");
    assert_eq!(initial["todos"][0], *task);

    for operation in [
        json!({"kind":"move_layout","target":{"kind":"task","id":task["id"]},"expected_revision":1,"x":12,"y":40}),
        json!({"kind":"get_history","id":task["id"]}),
        json!({"kind":"get_main_session","id":task["id"]}),
        json!({"kind":"bind_main_session","id":task["id"],"expected_revision":task["revision"],
            "workspace":{"path":daemon.repo_path(),"device":0,"inode":0},
            "session_id":"01900000-0000-7000-8000-000000000001"}),
        json!({"kind":"read_snapshot","id":task["id"],"snapshot_id":"old-review","offset":0,"limit":1}),
        json!({"kind":"run","id":task["id"],"expected_revision":task["revision"],"prompt":"Do the work"}),
        json!({"kind":"stop","id":task["id"],"execution_id":"retired-run"}),
        json!({"kind":"start_fixture","id":task["id"],"expected_revision":task["revision"]}),
        json!({"kind":"prepare_legacy_fixture","id":task["id"],"expected_revision":task["revision"]}),
        json!({"kind":"cancel","id":task["id"],"expected_revision":task["revision"]}),
        json!({"kind":"read_preview","id":task["id"],"execution_id":"retired-run"}),
        json!({"kind":"read_log","execution_id":"retired-run","stream":"stdout","offset":0,"limit":1}),
        json!({"kind":"get_run_session","id":task["id"],"execution_id":"retired-run"}),
    ] {
        let mut frame = operation;
        frame["version"] = json!(PROTOCOL_VERSION);
        frame["request_id"] = json!("retired");
        assert_eq!(client.call(&frame)["code"], "invalid_request", "{frame}");
    }

    let after = client.call(&request("snapshot", "after"));
    assert_eq!(after["todos"], initial["todos"]);
    assert_eq!(after["cursor"], initial["cursor"]);
    daemon.stop();
}
