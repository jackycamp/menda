use std::process::Command;

#[test]
fn production_and_unknown_arguments_never_open_fixtures() {
    for args in [vec![], vec!["--unknown"], vec!["--demo", "--unknown"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_menda"))
            .args(args)
            .output()
            .expect("run frontend");
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("production mode is not implemented"));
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
