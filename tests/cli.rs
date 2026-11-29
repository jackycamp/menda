use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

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

    for flag in ["--demo", "--demo-large"] {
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
fn simulation_requires_explicit_isolated_data_and_never_opens_the_normal_directory() {
    let directory = tempfile::tempdir().expect("isolated HOME");
    let output = Command::new(env!("CARGO_BIN_EXE_menda"))
        .arg("--simulate")
        .env("HOME", directory.path())
        .output()
        .expect("missing explicit path");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("requires an explicit --data-dir"));
    let mut child = Command::new(env!("CARGO_BIN_EXE_menda"))
        .args(["--simulate", "--data-dir"])
        .arg(directory.path().join(".menda"))
        .arg("ipc")
        .env("HOME", directory.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("simulation against normal directory");
    use std::io::Write;
    writeln!(
        child.stdin.take().expect("stdin"),
        "{{\"version\":8,\"kind\":\"ping\",\"request_id\":\"check\"}}"
    )
    .expect("ping request");
    let output = child.wait_with_output().expect("rejected normal directory");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot use the normal"));
    assert!(!directory.path().join(".menda").exists());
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
fn fixture_and_simulation_do_not_open_the_desktop() {
    let directory = tempfile::tempdir().expect("isolated data directory");
    let data = directory.path().join("no-command");
    for flag in ["--simulate", "--fixture-execution"] {
        let output = Command::new(env!("CARGO_BIN_EXE_menda"))
            .args([flag, "--data-dir"])
            .arg(&data)
            .current_dir(directory.path())
            .env_remove("HOME")
            .output()
            .expect("run isolated mode without a command");
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("require the ipc command"));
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
