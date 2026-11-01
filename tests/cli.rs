use std::process::Command;

#[test]
fn production_and_unknown_arguments_never_open_fixtures() {
    for args in [vec!["--unknown"], vec!["--demo", "--unknown"]] {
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
