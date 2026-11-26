use std::process::Command;

#[test]
fn production_and_unknown_arguments_never_open_fixtures() {
    for args in [
        vec!["--unknown"],
        vec!["--demo", "--unknown"],
        vec!["--demo-large", "--unknown"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_menda"))
            .args(args)
            .output()
            .expect("run frontend");
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("usage: menda"));
        assert!(
            !output.stdout.contains(&0x1b),
            "must not enter alternate screen"
        );
    }
}

#[test]
fn demo_requires_a_terminal_and_invalid_daemon_args_do_not_start() {
    let output = Command::new(env!("CARGO_BIN_EXE_menda"))
        .arg("--demo")
        .output()
        .expect("run demo without TTY");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("interactive terminal"));
    let output = Command::new(env!("CARGO_BIN_EXE_mendad"))
        .arg("--unknown")
        .output()
        .expect("run daemon placeholder");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("usage: mendad"));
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
fn large_demo_requires_a_terminal_without_creating_application_state() {
    let directory = tempfile::tempdir().expect("isolated demo root");
    let output = Command::new(env!("CARGO_BIN_EXE_menda"))
        .arg("--demo-large")
        .current_dir(directory.path())
        .env("HOME", directory.path())
        .output()
        .expect("large demo without TTY");
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("--demo-large requires an interactive terminal")
    );
    assert!(!output.stdout.contains(&0x1b));
    assert_eq!(
        std::fs::read_dir(directory.path()).expect("root").count(),
        0
    );
}
