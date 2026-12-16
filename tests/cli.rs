use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

#[test]
fn offline_task_reports_fail_without_output_or_application_data() {
    let directory = tempfile::tempdir().expect("isolated HOME");
    let run = "01900000-0000-7000-8000-000000000002";
    let socket = directory.path().join("missing.sock");
    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_menda"));
        command
            .current_dir(directory.path())
            .env("HOME", directory.path())
            .env("MENDA_SOCKET", &socket)
            .env("MENDA_EXECUTION_ID", run);
        command
    };
    for (kind, message) in [
        ("update", "Should the choice be \"Ω\" or $default?"),
        ("blocked", "-h"),
        ("update", "--"),
        ("blocked", "--literal value"),
        ("create", "--literal value"),
    ] {
        let result = command()
            .args(["task", kind, message])
            .output()
            .expect("run task report command");
        assert!(!result.status.success(), "{kind}");
        assert!(result.stdout.is_empty(), "no stdout record for {kind}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("Menda desktop is unavailable"),
            "{:?}",
            result.stderr
        );
    }
    let result = command()
        .env_remove("MENDA_SOCKET")
        .args(["task", "update", "A result."])
        .output()
        .expect("reject report without a socket");
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("MENDA_SOCKET is not set"));
    assert!(result.stdout.is_empty());
    for message in [" ".into(), "line\nbreak".into(), "Ω".repeat(257)] {
        let result = command()
            .args(["task", "update", &message])
            .output()
            .expect("reject invalid report");
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(
            !String::from_utf8_lossy(&result.stderr).contains("desktop is unavailable"),
            "validation happens before delivery"
        );
    }
    let result = command()
        .env_remove("MENDA_EXECUTION_ID")
        .args(["task", "blocked", "A reason."])
        .output()
        .expect("reject report outside a session");
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("from a Menda agent session"));
    assert!(result.stdout.is_empty());
    assert_eq!(
        directory
            .path()
            .read_dir()
            .expect("inspect test directory")
            .count(),
        0
    );
}

#[test]
fn unknown_arguments_do_not_open_the_desktop() {
    let directory = tempfile::tempdir().expect("isolated data directory");
    let data = directory.path().join("data");
    let path = data.to_str().expect("UTF-8 temp path");
    for (args, expected_error) in [
        (vec!["--data-dir", path, "--unknown"], "Usage: menda"),
        (vec!["--data-dir", path, "--text"], "Usage: menda"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_menda"))
            .args(&args)
            .current_dir(directory.path())
            .env_remove("HOME")
            .output()
            .expect("run frontend");
        assert!(!output.status.success(), "{args:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains(expected_error), "{args:?}: {error}");
        assert!(output.stdout.is_empty());
    }
    assert_eq!(
        directory
            .path()
            .read_dir()
            .expect("inspect fixture")
            .count(),
        0
    );
}

#[test]
fn a_bare_separator_is_rejected_before_dispatch_or_reading_stdin() {
    let directory = tempfile::tempdir().expect("isolated HOME");
    let data = directory.path().join("data");
    let path = data.to_str().expect("UTF-8 temp path");
    for args in [
        vec!["--"],
        vec!["--data-dir", path, "--"],
        vec!["config", "validate", "--"],
        vec!["ipc", "--"],
        vec!["task", "update", "hello", "--"],
        vec!["task", "set-workflow", "--"],
        vec!["task", "step", "--", "--"],
        vec!["task", "output", "file", "--", "--"],
        vec!["session", "event", "working", "--"],
        vec!["session", "event", "idle", "--bind-session", "--"],
        vec!["session", "event", "idle", "--unless-background", "--"],
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_menda"))
            .args(&args)
            .env("HOME", directory.path())
            .env("MENDA_SOCKET", directory.path().join("missing.sock"))
            .env("MENDA_EXECUTION_ID", "01900000-0000-7000-8000-000000000002")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("try the invalid command");
        // Leave stdin open and empty. A dispatched stdin reader cannot reach EOF.
        let stdin = child.stdin.take().expect("child stdin");
        let deadline = Instant::now() + Duration::from_secs(5);
        while child.try_wait().expect("inspect the process").is_none() {
            if Instant::now() >= deadline {
                child.kill().expect("stop the test process");
                child.wait().expect("reap the test process");
                panic!("{args:?} waited for stdin or opened the desktop");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().expect("read syntax error");
        drop(stdin);
        assert!(!output.status.success(), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("unexpected argument '--'"),
            "{args:?}: {error}"
        );
    }
    assert_eq!(
        directory
            .path()
            .read_dir()
            .expect("inspect fixture")
            .count(),
        0
    );
}

#[test]
fn old_demo_flags_are_unlisted_and_do_not_open_the_desktop() {
    let directory = tempfile::tempdir().expect("isolated HOME");
    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_menda"));
        command
            .current_dir(directory.path())
            .env("HOME", directory.path());
        command
    };

    let help = command().arg("--help").output().expect("get CLI help");
    assert!(help.status.success());
    let help = String::from_utf8(help.stdout).expect("UTF-8 help");
    assert!(!help.contains("--demo"));
    assert!(!help.contains("--fixture-execution"));

    for flag in [
        "--demo",
        "--demo-large",
        "--simulate",
        "--fixture-execution",
    ] {
        let mut child = command()
            .arg(flag)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("try the removed demo flag");
        let deadline = Instant::now() + Duration::from_secs(5);
        while child
            .try_wait()
            .expect("inspect the test process")
            .is_none()
        {
            if Instant::now() >= deadline {
                child.kill().expect("stop the test process");
                child.wait().expect("reap the test process");
                panic!("removed flag {flag} did not return");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().expect("read flag rejection");
        assert!(!output.status.success(), "{flag} opened successfully");
        assert!(String::from_utf8_lossy(&output.stderr).contains("Usage: menda"));
        assert!(
            output.stdout.is_empty(),
            "{flag} unexpectedly wrote to stdout"
        );
    }
    assert!(!directory.path().join(".menda").exists());
}

#[test]
fn ipc_does_not_start_a_service() {
    let directory = tempfile::Builder::new()
        .prefix("menda-cli-")
        .tempdir_in("/tmp")
        .expect("isolated data directory");
    let root = directory.path().join("data");
    let mut child = Command::new(env!("CARGO_BIN_EXE_menda"))
        .arg("--data-dir")
        .arg(&root)
        .arg("ipc")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run IPC without a desktop");
    writeln!(
        child.stdin.take().expect("IPC stdin"),
        "{{\"version\":{},\"request_id\":\"offline\",\"kind\":\"ping\"}}",
        menda::PROTOCOL_VERSION
    )
    .expect("write a valid request");
    let output = child.wait_with_output().expect("receive IPC error");
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Open the Menda desktop"));
    assert!(!root.exists(), "client created application state");
}

#[test]
fn config_validate_reports_path_and_line_without_starting_a_service() {
    let directory = tempfile::tempdir().expect("isolated config");
    let path = directory.path().join("menda.conf");
    std::fs::write(&path, "# heading\nstep_timeout_seconds 0\n").expect("invalid config");
    let output = Command::new(env!("CARGO_BIN_EXE_menda"))
        .arg("--data-dir")
        .arg(directory.path())
        .args(["config", "validate"])
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .output()
        .expect("validate");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains(&format!("{}:2:", path.display())));
    assert!(!directory.path().join("run").exists());
    std::fs::write(
        &path,
        "agent codex command /missing/provider\nmax_process_retries 0\nstep_timeout_seconds 1800\n",
    )
    .expect("valid unavailable command");
    let output = Command::new(env!("CARGO_BIN_EXE_menda"))
        .arg("--data-dir")
        .arg(directory.path())
        .args(["config", "validate"])
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .output()
        .expect("validate without credentials");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("valid (codex: /missing/provider / claude: claude)"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let warnings = String::from_utf8_lossy(&output.stderr);
    assert!(warnings.contains("Menda ignores retired settings"));
    assert!(warnings.contains("max_process_retries"));
    assert!(warnings.contains("step_timeout_seconds"));
    assert!(!directory.path().join("run").exists());
}

#[test]
fn task_output_rejects_invalid_references_without_creating_app_data() {
    let directory = tempfile::tempdir().expect("isolated HOME");
    std::fs::write(directory.path().join("notes.txt"), "plain file").expect("fixture file");
    for args in [
        vec!["pr", "file:///tmp/unsafe"],
        vec!["pr", "https://user:secret@example.test/repo/pull/1"],
        vec!["pr", "https:example.test/repo/pull/1"],
        vec!["file", "notes.txt", "0"],
        vec!["file", "notes.txt", "+2"],
        vec!["file", "notes.txt", "4294967296"],
        vec!["file", "."],
        vec!["file", "missing.txt", "2"],
        vec!["branch", " \n "],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_menda"))
            .current_dir(directory.path())
            .env("HOME", directory.path())
            .env("MENDA_SOCKET", directory.path().join("missing.sock"))
            .env("MENDA_EXECUTION_ID", "01900000-0000-7000-8000-000000000002")
            .args(["task", "output"])
            .args(&args)
            .output()
            .expect("run output report command");
        assert!(!result.status.success(), "{args:?}");
        assert!(result.stdout.is_empty(), "{args:?}");
        assert!(
            !String::from_utf8_lossy(&result.stderr).contains("Menda desktop is unavailable"),
            "{args:?} reached report delivery"
        );
    }
    assert!(!directory.path().join(".menda").exists());
}

#[test]
fn task_instructions_are_checked_before_the_session_and_delivery() {
    let directory = tempfile::tempdir().expect("isolated HOME");
    let create = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_menda"))
            .current_dir(directory.path())
            .env("HOME", directory.path())
            .env("MENDA_SOCKET", directory.path().join("missing.sock"))
            .env("MENDA_EXECUTION_ID", "01900000-0000-7000-8000-000000000002")
            .args(["task", "create"])
            .args(args)
            .output()
            .expect("run task create")
    };
    for args in [
        ["Fix bug", "--instructions", "- Read src/a.rs\n\tFix it.\n"],
        ["--instructions", "-x", "Fix bug"],
    ] {
        let result = create(&args);
        assert!(!result.status.success(), "{args:?}");
        assert!(result.stdout.is_empty(), "{args:?}");
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains("Menda desktop is unavailable"), "{error}");
    }
    let oversized = "a".repeat(4097);
    for (instructions, expected) in [
        ("Fix \u{1b}[31mit", "control characters"),
        ("Fix\r\nit", "control characters"),
        (" \n ", "must not be blank"),
        (oversized.as_str(), "at most 4096 bytes"),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_menda"))
            .current_dir(directory.path())
            .env("HOME", directory.path())
            .env_remove("MENDA_EXECUTION_ID")
            .env_remove("MENDA_SOCKET")
            .args(["task", "create", "Fix bug", "--instructions", instructions])
            .output()
            .expect("run task create outside a session");
        assert!(!result.status.success(), "{expected}");
        assert!(result.stdout.is_empty(), "{expected}");
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains(expected), "{error}");
    }
    let missing = create(&["Fix bug", "--instructions"]);
    assert!(!missing.status.success());
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("a value is required"),
        "{:?}",
        missing.stderr
    );
    assert_eq!(
        directory
            .path()
            .read_dir()
            .expect("inspect test directory")
            .count(),
        0
    );
}

#[test]
fn task_set_workflow_reads_one_bounded_strict_document() {
    let directory = tempfile::tempdir().expect("isolated HOME");
    let run = "01900000-0000-7000-8000-000000000002";
    let socket = directory.path().join("missing.sock");
    let command = |document: &str| -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_menda"))
            .current_dir(directory.path())
            .env("HOME", directory.path())
            .env("MENDA_SOCKET", &socket)
            .env("MENDA_EXECUTION_ID", run)
            .args(["task", "set-workflow"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start the plan command");
        child
            .stdin
            .take()
            .expect("plan stdin")
            .write_all(document.as_bytes())
            .expect("send the plan document");
        child.wait_with_output().expect("read the plan result")
    };
    // A valid document reaches delivery. The service tests cover the saved plan.
    let unavailable = |result: &Output| {
        String::from_utf8_lossy(&result.stderr).contains("Menda desktop is unavailable")
    };
    for valid in [
        r#"{"steps":[{"id":"check","name":"Ω Review","depends_on":["run"]},{"id":"run","name":"Run checks"}]}"#,
        r#"{"steps":[]}"#,
    ] {
        let result = command(valid);
        assert!(!result.status.success(), "{valid}");
        assert!(result.stdout.is_empty(), "{valid}");
        assert!(unavailable(&result), "{valid}: {:?}", result.stderr);
    }

    let oversized = " ".repeat(4097);
    for invalid in [
        "",
        r#"{"steps":[],"unrecognized":true}"#,
        r#"{"steps":[{"id":"one","name":"First","started":true}]}"#,
        r#"{"steps":[{"id":"one","name":"First"},{"id":"one","name":"Second"}]}"#,
        r#"{"steps":[{"id":"one","name":"First","depends_on":["unknown"]}]}"#,
        r#"{"steps":[{"id":"one","name":"First","depends_on":["two","two"]},{"id":"two","name":"Second"}]}"#,
        r#"{"steps":[{"id":"one","name":"First","depends_on":["one"]}]}"#,
        r#"{"steps":[{"id":"one","name":"First","depends_on":["two"]},{"id":"two","name":"Second","depends_on":["one"]}]}"#,
        r#"{"steps":[{"id":"one","name":" "}]}"#,
        r#"{"steps":[]} {"steps":[]}"#,
        &oversized,
    ] {
        let result = command(invalid);
        assert!(!result.status.success(), "{invalid:?}");
        assert!(result.stdout.is_empty(), "{invalid:?}");
        assert!(
            !unavailable(&result),
            "{invalid:?} is rejected before delivery"
        );
    }
    assert_eq!(
        directory
            .path()
            .read_dir()
            .expect("inspect test directory")
            .count(),
        0
    );
}
