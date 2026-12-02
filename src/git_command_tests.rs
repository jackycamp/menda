use super::*;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;

#[test]
fn large_input_to_a_stalled_reader_obeys_deadline_and_cleans_up() {
    let root = tempfile::tempdir().expect("isolated Git wrapper");
    let bin = root.path().join("bin");
    let captures = root.path().join("captures");
    fs::create_dir(&bin).expect("wrapper directory");
    fs::create_dir(&captures).expect("capture directory");
    let wrapper = bin.join("git");
    fs::write(
        &wrapper,
        "#!/bin/sh\nprintf '%s' \"$$\" > \"$MENDA_TEST_PIDFILE\"\nexec /bin/sleep 60\n",
    )
    .expect("stalled wrapper");
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).expect("executable wrapper");
    let pidfile = root.path().join("child.pid");
    let mut probe = Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--ignored",
            "--exact",
            "git_command::tests::stalled_reader_probe",
            "--nocapture",
        ])
        .env("PATH", &bin)
        .env("TMPDIR", &captures)
        .env("MENDA_TEST_GIT_ROOT", root.path())
        .env("MENDA_TEST_PIDFILE", &pidfile)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .expect("owned subprocess probe");
    let deadline = Instant::now() + TIME_LIMIT + Duration::from_secs(5);
    loop {
        if probe.try_wait().expect("probe wait").is_some() {
            break;
        }
        if Instant::now() >= deadline {
            let group = rustix::process::Pid::from_raw(probe.id() as i32).expect("owned group");
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            let _ = probe.wait();
            panic!("Git helper blocked beyond its deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = probe.wait_with_output().expect("probe output");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let child_pid = fs::read_to_string(pidfile)
        .expect("spawned Git pid")
        .parse::<i32>()
        .expect("pid");
    let child_pid = rustix::process::Pid::from_raw(child_pid).expect("child PID");
    assert_eq!(
        rustix::process::test_kill_process(child_pid),
        Err(rustix::io::Errno::SRCH),
        "Git child must be killed and reaped"
    );
    assert_eq!(
        fs::read_dir(&captures).expect("temporary captures").count(),
        0,
        "private input and output captures must be removed"
    );
}

#[test]
#[ignore = "subprocess probe with isolated PATH, invoked by the deadline regression"]
fn stalled_reader_probe() {
    let root = std::env::var_os("MENDA_TEST_GIT_ROOT").expect("isolated probe root");
    let started = Instant::now();
    let failure = bytes_input(
        Path::new(&root),
        &["hash-object", "--stdin"],
        &vec![b'x'; OUTPUT_LIMIT as usize],
    )
    .expect_err("stalled reader times out");
    assert!(failure.message.contains("timed out"), "{}", failure.message);
    assert!(started.elapsed() < TIME_LIMIT + Duration::from_secs(3));
}

#[test]
fn git_runs_with_the_c_locale() {
    let root = tempfile::tempdir().expect("isolated directory");
    let locale = text(
        root.path(),
        &["-c", "alias.menda-locale=!printenv LC_ALL", "menda-locale"],
    )
    .expect("Git alias reports its locale");
    assert_eq!(locale, "C");
}
