use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

#[test]
fn task_reports_write_one_record_without_opening_application_data() {
    let directory = tempfile::tempdir().expect("isolated HOME");
    let run = "01900000-0000-7000-8000-000000000002";
    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_menda"));
        command
            .current_dir(directory.path())
            .env("HOME", directory.path())
            .env_remove("MENDA_SOCKET")
            .env_remove("MENDA_REPORT_MAILBOX")
            .env("MENDA_EXECUTION_ID", run);
        command
    };
    for kind in ["update", "blocked"] {
        let message = "Should the choice be \"Ω\" or $default?";
        let result = command()
            .args(["task", kind, message])
            .output()
            .expect("run task report command");
        assert!(result.status.success(), "{:?}", result.stderr);
        assert!(result.stderr.is_empty());
        let output = String::from_utf8(result.stdout).expect("UTF-8 report output");
        assert_eq!(output.lines().count(), 1);
        assert!(output.ends_with('\n'));
        let record: serde_json::Value = serde_json::from_str(
            output
                .strip_prefix("MENDA_TASK_REPORT ")
                .expect("marked report"),
        )
        .expect("structured report record");
        assert_eq!(
            record,
            serde_json::json!({"version":1,"execution_id":run,"report":{"kind":kind,"message":message}})
        );
    }
    for message in [" ".into(), "line\nbreak".into(), "Ω".repeat(257)] {
        let result = command()
            .args(["task", "update", &message])
            .output()
            .expect("reject invalid report");
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
    }
    let result = command()
        .env_remove("MENDA_EXECUTION_ID")
        .args(["task", "blocked", "A reason."])
        .output()
        .expect("reject report outside run");
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("from a Menda agent run"));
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
        (vec!["--data-dir", path, "--unknown"], "usage: menda"),
        (vec!["--data-dir", path, "--text"], "usage: menda"),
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

    for flag in ["--demo", "--demo-large", "--simulate"] {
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
        assert!(String::from_utf8_lossy(&output.stderr).contains("usage: menda"));
        assert!(
            output.stdout.is_empty(),
            "{flag} unexpectedly wrote to stdout"
        );
    }
    assert!(!directory.path().join(".menda").exists());
}

#[test]
fn invalid_daemon_args_do_not_start_it() {
    let directory = tempfile::tempdir().expect("isolated data directory");
    let data = directory.path().join("data");
    let output = Command::new(env!("CARGO_BIN_EXE_mendad"))
        .arg("--data-dir")
        .arg(&data)
        .arg("--unknown")
        .current_dir(directory.path())
        .env_remove("HOME")
        .output()
        .expect("run daemon with invalid arguments");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("usage: mendad"));
    assert!(!data.exists(), "no application state should be created");
}

#[test]
fn config_validate_reports_path_and_line_without_starting_a_daemon() {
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
    assert!(!directory.path().join("run").exists());
}

#[test]
fn fixture_execution_requires_an_explicit_isolated_directory() {
    let directory = tempfile::tempdir().expect("isolated HOME");
    for args in [
        vec!["--fixture-execution".to_owned()],
        vec![
            "--fixture-execution".to_owned(),
            "--data-dir".into(),
            directory
                .path()
                .join(".menda")
                .to_string_lossy()
                .into_owned(),
            "ipc".into(),
        ],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_menda"))
            .args(args)
            .env("HOME", directory.path())
            .stdin(std::process::Stdio::null())
            .output()
            .expect("fixture CLI rejects unsafe data selection");
        assert!(!output.status.success());
    }
    assert!(!directory.path().join(".menda").exists());
}

#[test]
fn fixture_mode_does_not_open_the_desktop() {
    let directory = tempfile::tempdir().expect("isolated data directory");
    let data = directory.path().join("no-command");
    {
        let output = Command::new(env!("CARGO_BIN_EXE_menda"))
            .args(["--fixture-execution", "--data-dir"])
            .arg(&data)
            .current_dir(directory.path())
            .env_remove("HOME")
            .output()
            .expect("run isolated mode without a command");
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("requires the ipc command"));
        assert!(!data.exists(), "no application state should be created");
    }
}

#[cfg(not(feature = "desktop"))]
#[test]
fn headless_build_rejects_desktop_sources_without_creating_state() {
    let directory = tempfile::tempdir().expect("isolated data directory");
    let data = directory.path().join("no-desktop");
    let path = data.to_str().expect("UTF-8 temp path");
    let output = Command::new(env!("CARGO_BIN_EXE_menda"))
        .args(["--data-dir", path])
        .current_dir(directory.path())
        .env_remove("HOME")
        .output()
        .expect("run headless build");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("does not include the desktop app"));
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
fn task_output_rejects_invalid_references_without_creating_app_data() {
    let directory = tempfile::tempdir().expect("isolated HOME");
    std::fs::write(directory.path().join("notes.txt"), "outside a worktree").expect("fixture file");
    for args in [
        vec!["pr", "file:///tmp/unsafe"],
        vec!["pr", "https://user:secret@example.test/repo/pull/1"],
        vec!["pr", "https:example.test/repo/pull/1"],
        vec!["file", "notes.txt", "0"],
        vec!["file", "notes.txt", "+2"],
        vec!["file", "notes.txt", "4294967296"],
        vec!["file", "notes.txt"],
        vec!["file", "missing.txt", "2"],
        vec!["branch", " \n "],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_menda"))
            .current_dir(directory.path())
            .env("HOME", directory.path())
            .env_remove("MENDA_SOCKET")
            .env_remove("MENDA_REPORT_MAILBOX")
            .env("MENDA_EXECUTION_ID", "01900000-0000-7000-8000-000000000002")
            .args(["task", "output"])
            .args(&args)
            .output()
            .expect("run output report command");
        assert!(!result.status.success(), "{args:?}");
        assert!(result.stdout.is_empty(), "{args:?}");
    }
    assert!(!directory.path().join(".menda").exists());
}

#[test]
fn task_set_workflow_reads_one_bounded_strict_document() {
    let directory = tempfile::tempdir().expect("isolated HOME");
    let run = "01900000-0000-7000-8000-000000000002";
    let command = |document: &str| -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_menda"))
            .current_dir(directory.path())
            .env("HOME", directory.path())
            .env_remove("MENDA_SOCKET")
            .env_remove("MENDA_REPORT_MAILBOX")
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
    let planned = command(
        r#"{"steps":[{"id":"check","name":"Ω Review","depends_on":["run"]},{"id":"run","name":"Run checks"}]}"#,
    );
    assert!(planned.status.success(), "{:?}", planned.stderr);
    let stdout = std::str::from_utf8(&planned.stdout).expect("report is UTF-8");
    assert_eq!(stdout.lines().count(), 1);
    let record: serde_json::Value = serde_json::from_str(
        stdout
            .strip_prefix("MENDA_TASK_REPORT ")
            .expect("marked report"),
    )
    .expect("structured report record");
    assert_eq!(
        record,
        serde_json::json!({
            "version":1,"execution_id":run,
            "report":{"kind":"set_workflow","steps":[
                {"id":"check","name":"Ω Review","depends_on":["run"]},
                {"id":"run","name":"Run checks","depends_on":[]},
            ]}
        })
    );
    assert!(command(r#"{"steps":[]}"#).status.success());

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
