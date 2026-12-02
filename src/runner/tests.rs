use super::*;
use crate::core::execution::{FixtureScenario, Phase, Spec};
use std::fs;
use std::os::unix::fs::PermissionsExt;

fn specification(root: &std::path::Path) -> Execution {
    let cwd = root.join("workspace with spaces");
    fs::create_dir(&cwd).expect("fixture cwd");
    let executable = root.join("fixture script.sh");
    fs::write(&executable,r#"#!/bin/sh
printf '%s' "$1" > argv.txt
cat > fixture-prompt.json
printf 'fixture subprocess wrote this file\n' > fixture-output.txt
printf 'fixture stdout\n'
printf 'fixture stderr\n' >&2
printf '{"fixture":true,"execution_id":"%s","launch_token":"%s","summary":"verified local fixture","verification_passed":true}' "$MENDA_EXECUTION_ID" "$MENDA_LAUNCH_TOKEN" > "$2"
"#).expect("fixture executable");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).expect("executable");
    let artifacts = root.join("artifacts/task/executions/run");
    Execution {
        id: "run".into(),
        workstream_id: "task".into(),
        launch_token: "token".into(),
        fixture: true,
        kind: Default::default(),
        parent_execution_id: None,
        scenario: Some(FixtureScenario::Happy),
        lead: None,
        spec: Spec {
            executable: "/bin/sh".into(),
            arguments: vec![
                executable.to_string_lossy().into_owned(),
                "$HOME $(touch escaped) ; * space".into(),
                artifacts
                    .join("fixture-result.json")
                    .to_string_lossy()
                    .into_owned(),
            ],
            directory: cwd,
            prompt: "{\"prompt\":\"spaces, Unicode ✓ and \\\"quotes\\\"\"}".into(),
            timeout_seconds: 5,
            output_limit: 65536,
            artifacts,
            permission: "local test fixture".into(),
        },
        phase: Phase::LaunchIntended,
        process: None,
        cancellation_requested: false,
        intended_at: 1,
        finished_at: None,
        observation_failures: 0,
        reset: None,
    }
}
fn apply(execution: &mut Execution, update: Update) -> Result<Execution, String> {
    if let Update::Started(process) = update {
        execution.phase = Phase::Running;
        execution.process = Some(process);
    }
    Ok(execution.clone())
}
#[test]
fn explicit_argv_cwd_prompt_and_both_streams_round_trip_without_shell_interpolation() {
    let root = tempfile::tempdir().expect("isolated application");
    let execution = specification(root.path());
    let mut observed = execution.clone();
    let outcome = run(
        execution.clone(),
        std::path::Path::new("/unused"),
        Arc::new(AtomicU8::new(0)),
        |update| apply(&mut observed, update),
    );
    assert!(outcome.success, "{outcome:?}");
    assert!(outcome.stopped);
    assert_eq!(
        fs::read_to_string(execution.spec.directory.join("argv.txt")).expect("argv"),
        execution.spec.arguments[1]
    );
    assert!(!execution.spec.directory.join("escaped").exists());
    assert_eq!(
        fs::read_to_string(execution.spec.directory.join("fixture-prompt.json")).expect("prompt"),
        execution.spec.prompt
    );
    for stream in ["stdout", "stderr"] {
        assert!(
            fs::read_to_string(execution.spec.artifacts.join(format!("{stream}.log")))
                .expect("log")
                .contains(stream)
        );
    }
}
#[test]
fn retained_log_failure_prevents_spawn_and_never_follows_an_artifact_directory_alias() {
    let root = tempfile::tempdir().expect("isolated application");
    let execution = specification(root.path());
    fs::create_dir(root.path().join("artifacts")).expect("artifact root");
    fs::set_permissions(
        root.path().join("artifacts"),
        fs::Permissions::from_mode(0o700),
    )
    .expect("root private");
    let outside = tempfile::tempdir().expect("outside");
    std::os::unix::fs::symlink(outside.path(), root.path().join("artifacts/task")).expect("alias");
    let mut observed = execution.clone();
    let outcome = run(
        execution.clone(),
        std::path::Path::new("/unused"),
        Arc::new(AtomicU8::new(0)),
        |update| apply(&mut observed, update),
    );
    assert!(!outcome.success);
    assert!(outcome.stopped);
    assert!(observed.process.is_none());
    assert_eq!(
        fs::read_dir(outside.path())
            .expect("outside untouched")
            .count(),
        0
    );
    assert!(!execution.spec.directory.join("argv.txt").exists());
}

#[test]
fn native_descendant_outside_the_leader_group_keeps_termination_uncertain() {
    let root = tempfile::tempdir().expect("isolated native-lifetime fixture");
    let mut execution = specification(root.path());
    let child_pid = root.path().join("child.pid");
    let ticks = root.path().join("ticks");
    let script = root.path().join("separate-group.py");
    fs::write(&script,r#"import os,pathlib,subprocess,sys,time
child=subprocess.Popen([sys.executable,'-c',"import signal,time; signal.signal(signal.SIGINT,signal.SIG_IGN); time.sleep(60)"],start_new_session=True,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
pathlib.Path(sys.argv[1]).write_text(str(child.pid))
while True: time.sleep(.1)
"#).expect("test-owned provider script");
    let workspace =
        crate::worktrees::identity(&execution.spec.directory).expect("fixture identity");
    execution.lead = Some(crate::core::execution::Lead {
        provider: crate::core::settings::Provider::Codex,
        workspace,
        session_id: None,
        start: None,
    });
    execution.fixture = false;
    execution.scenario = None;
    execution.spec.executable = "python3".into();
    execution.spec.arguments = vec![
        script.to_string_lossy().into_owned(),
        child_pid.to_string_lossy().into_owned(),
        ticks.to_string_lossy().into_owned(),
    ];
    let stop = Arc::new(AtomicU8::new(0));
    let runner_stop = stop.clone();
    let worker = std::thread::spawn(move || {
        let mut observed = execution.clone();
        run(
            execution,
            std::path::Path::new("/unused"),
            runner_stop,
            |update| apply(&mut observed, update),
        )
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !child_pid.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    stop.store(CANCEL, std::sync::atomic::Ordering::SeqCst);
    let outcome = worker.join().expect("runner completion");
    let pid = fs::read_to_string(child_pid)
        .expect("test-owned child marker")
        .parse::<i32>()
        .expect("child PID");
    let pid = rustix::process::Pid::from_raw(pid).expect("child PID");
    let live = rustix::process::test_kill_process(pid).is_ok();
    let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    assert!(
        live,
        "fixture must retain a child outside the signalled leader group"
    );
    assert!(
        !outcome.stopped,
        "unconfirmed native descendant must retain ownership: {outcome:?}"
    );
    assert!(!outcome.success);
}

fn native_exit_with_helper(
    root: &std::path::Path,
    delay: &str,
    turn_end: &str,
) -> (Execution, Outcome) {
    let mut execution = specification(root);
    execution.lead = Some(crate::core::execution::Lead {
        provider: crate::core::settings::Provider::Codex,
        workspace: crate::worktrees::identity(&execution.spec.directory).expect("fixture identity"),
        session_id: None,
        start: None,
    });
    execution.fixture = false;
    execution.scenario = None;
    execution.spec.arguments = vec![
        "-c".into(),
        r#"cat >/dev/null
printf '%s\n' '{"type":"thread.started","thread_id":"01900000-0000-7000-8000-000000000001"}' '{"type":"turn.started"}'
printf '{"type":"%s"}\n' "$2"
(
    /bin/sleep "$1"
    printf 'helper output after leader exit\n' >&2
) &
exit 0
"#.into(),
        "native fixture".into(),
        delay.into(),
        turn_end.into(),
    ];
    let mut observed = execution.clone();
    let outcome = run(
        execution.clone(),
        std::path::Path::new("/unused"),
        Arc::new(AtomicU8::new(0)),
        |update| apply(&mut observed, update),
    );
    (execution, outcome)
}

#[test]
fn native_exit_allows_a_short_helper_to_finish_and_drains_its_output() {
    let root = tempfile::tempdir().expect("isolated native-lifetime fixture");
    let (execution, outcome) = native_exit_with_helper(root.path(), "0.35", "turn.completed");
    assert!(outcome.success, "{outcome:?}");
    assert!(outcome.stopped, "{outcome:?}");
    assert_eq!(outcome.exit_code, Some(0));
    assert_eq!(
        fs::read_to_string(execution.spec.artifacts.join("stderr.log")).expect("retained stderr"),
        "helper output after leader exit\n"
    );
}

#[test]
fn a_completed_native_run_stays_successful_after_proven_helper_cleanup() {
    let root = tempfile::tempdir().expect("isolated native-lifetime fixture");
    let (execution, outcome) = native_exit_with_helper(root.path(), "60", "turn.completed");
    assert!(outcome.success, "{outcome:?}");
    assert!(outcome.stopped, "{outcome:?}");
    assert_eq!(outcome.exit_code, Some(0));
    assert_eq!(outcome.reason, "Codex turn finished after process cleanup.");
    assert!(
        fs::read(execution.spec.artifacts.join("stderr.log"))
            .expect("retained stderr")
            .is_empty()
    );
}

#[test]
fn helper_cleanup_does_not_make_a_failed_native_turn_successful() {
    let root = tempfile::tempdir().expect("isolated native-lifetime fixture");
    let (_, outcome) = native_exit_with_helper(root.path(), "60", "turn.failed");
    assert!(!outcome.success, "{outcome:?}");
    assert!(outcome.stopped, "{outcome:?}");
    assert_eq!(outcome.exit_code, Some(0));
}

/// Answers process observations from a shared script, then succeeds.
struct Scripted {
    failures: Arc<std::sync::Mutex<std::collections::VecDeque<bool>>>,
    delay: std::time::Duration,
}
impl Scripted {
    fn new(script: &[bool], delay_ms: u64) -> Self {
        Self {
            failures: Arc::new(std::sync::Mutex::new(script.iter().copied().collect())),
            delay: std::time::Duration::from_millis(delay_ms),
        }
    }
}
impl Observe for Scripted {
    fn table(&mut self) -> Result<process::Table, String> {
        let succeed = self
            .failures
            .lock()
            .expect("script lock")
            .pop_front()
            .unwrap_or(true);
        if succeed {
            process::table()
        } else {
            Err("scripted observation failure".into())
        }
    }

    fn base_delay(&self) -> std::time::Duration {
        self.delay
    }
}

fn observed_run(
    execution: Execution,
    observer: &mut Scripted,
    stop: Arc<AtomicU8>,
) -> (Outcome, Vec<u8>) {
    observed_run_notifying(execution, observer, stop, None)
}

/// Runs with a scripted observer and sends a message once the process started.
fn observed_run_notifying(
    execution: Execution,
    observer: &mut Scripted,
    stop: Arc<AtomicU8>,
    started: Option<std::sync::mpsc::Sender<()>>,
) -> (Outcome, Vec<u8>) {
    let mut record = execution.clone();
    let mut failures = Vec::new();
    let outcome = run_observed(
        execution,
        std::path::Path::new("/unused"),
        stop,
        |update| {
            match &update {
                Update::Observation { failures: count } => failures.push(*count),
                Update::Started(_) => {
                    if let Some(started) = &started {
                        let _ = started.send(());
                    }
                }
                _ => {}
            }
            apply(&mut record, update)
        },
        observer,
    );
    (outcome, failures)
}

/// Starts a scripted run on a worker thread and returns once its process started.
fn started_run(
    execution: Execution,
    mut observer: Scripted,
    stop: Arc<AtomicU8>,
) -> std::thread::JoinHandle<(Outcome, Vec<u8>)> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        observed_run_notifying(execution, &mut observer, stop, Some(sender))
    });
    receiver
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the run reports its process");
    worker
}

fn native(root: &std::path::Path, script: &str) -> Execution {
    let mut execution = specification(root);
    execution.lead = Some(crate::core::execution::Lead {
        provider: crate::core::settings::Provider::Codex,
        workspace: crate::worktrees::identity(&execution.spec.directory).expect("fixture identity"),
        session_id: None,
        start: None,
    });
    execution.fixture = false;
    execution.scenario = None;
    execution.spec.arguments = vec!["-c".into(), script.into()];
    execution
}

#[test]
fn backoff_doubles_each_delay_and_gives_up_on_the_fifth_failure() {
    let base = std::time::Duration::from_secs(1);
    let start = std::time::Instant::now();
    let mut backoff = process::Backoff::default();
    assert!(backoff.ready(start));
    assert!(!backoff.succeed(), "a first success changes nothing");
    let mut now = start;
    for (count, wait) in [(1, 1), (2, 2), (3, 4), (4, 8)] {
        let failure = backoff.fail(now, base);
        assert_eq!(failure, process::Failure { count, lost: false });
        assert!(backoff.retry_pending());
        let retry = now + std::time::Duration::from_secs(wait);
        assert!(!backoff.ready(retry - std::time::Duration::from_millis(1)));
        assert!(backoff.ready(retry));
        now = retry;
    }
    assert_eq!(
        backoff.fail(now, base),
        process::Failure {
            count: 5,
            lost: true
        }
    );
    assert!(!backoff.retry_pending());
    assert!(!backoff.ready(now + std::time::Duration::from_secs(60)));

    let mut recovered = process::Backoff::default();
    recovered.fail(start, base);
    assert!(recovered.succeed(), "a success after a failure is a change");
    assert!(recovered.ready(start));
    assert_eq!(
        recovered.fail(start, base).count,
        1,
        "success resets the count"
    );
}

#[test]
fn a_snapshot_without_a_known_descendant_proves_that_it_stopped() {
    let mut descendants = process::Descendants::default();
    // A failed observation leaves no state. The next complete snapshot decides.
    assert!(!descendants.observe_table(&process::Table::with_member(20, 10, 20), 10));
    assert!(descendants.observe_table(&process::Table::default(), 10));
}

#[test]
fn failed_observations_retry_and_a_success_proves_the_stop() {
    let root = tempfile::tempdir().expect("isolated application");
    let mut observer = Scripted::new(&[false, false], 20);
    let (outcome, failures) = observed_run(
        specification(root.path()),
        &mut observer,
        Arc::new(AtomicU8::new(0)),
    );
    assert!(outcome.success, "{outcome:?}");
    assert!(outcome.stopped, "{outcome:?}");
    assert_eq!(failures, [1, 2, 0]);
}

#[test]
fn intermittent_failures_below_the_limit_never_lose_the_connection() {
    let root = tempfile::tempdir().expect("isolated application");
    let execution = native(root.path(), "cat >/dev/null; /bin/sleep 1.5; exit 0");
    let mut observer = Scripted::new(&[false, false, true, false, false, false, false], 10);
    let (outcome, failures) = observed_run(execution, &mut observer, Arc::new(AtomicU8::new(0)));
    assert!(outcome.stopped, "{outcome:?}");
    assert!(!outcome.reason.contains("Connection to the agent was lost"));
    assert_eq!(failures, [1, 2, 0, 1, 2, 3, 4, 0]);
}

#[test]
fn five_consecutive_failures_lose_the_connection_and_keep_ownership() {
    let root = tempfile::tempdir().expect("isolated application");
    let mut observer = Scripted::new(&[false; 64], 10);
    let (outcome, failures) = observed_run(
        specification(root.path()),
        &mut observer,
        Arc::new(AtomicU8::new(0)),
    );
    assert!(!outcome.stopped, "{outcome:?}");
    assert!(!outcome.success);
    assert!(
        outcome.reason.contains(
            "Connection to the agent was lost: Menda could not check its processes after 5 attempts (last error: scripted observation failure)."
        ),
        "{outcome:?}"
    );
    assert!(
        outcome
            .reason
            .ends_with("Termination is unproven. Menda kept ownership.")
    );
    assert_eq!(failures, [1, 2, 3, 4, 5]);
}

#[test]
fn a_stop_during_backoff_waits_for_the_retry_and_proves_the_stop() {
    let root = tempfile::tempdir().expect("isolated application");
    let execution = native(root.path(), "cat >/dev/null; exec /bin/sleep 60");
    let observer = Scripted::new(&[], 200);
    let script = observer.failures.clone();
    let stop = Arc::new(AtomicU8::new(0));
    let worker = started_run(execution, observer, stop.clone());
    script.lock().expect("script lock").extend([false, false]);
    stop.store(CANCEL, std::sync::atomic::Ordering::SeqCst);
    let (outcome, failures) = worker.join().expect("runner completion");
    assert!(outcome.stopped, "{outcome:?}");
    assert_eq!(failures, [1, 2, 0]);
}

#[test]
fn a_retry_after_the_stop_limit_still_proves_the_stop() {
    let root = tempfile::tempdir().expect("isolated application");
    let mut execution = specification(root.path());
    execution.spec.arguments = vec!["-c".into(), "exec /bin/sleep 60".into()];
    // Retries at about 2 s and 6 s fall after the 3 s stop limit of a fixture run.
    let observer = Scripted::new(&[false, false], 2000);
    let stop = Arc::new(AtomicU8::new(0));
    let worker = started_run(execution, observer, stop.clone());
    stop.store(CANCEL, std::sync::atomic::Ordering::SeqCst);
    let started = std::time::Instant::now();
    let (outcome, failures) = worker.join().expect("runner completion");
    assert!(
        started.elapsed() > STOP_LIMIT,
        "the proof arrived after the stop limit"
    );
    assert!(outcome.stopped, "{outcome:?}");
    assert_eq!(failures, [1, 2, 0]);
}

#[test]
fn group_members_reads_a_live_group_and_nothing_after_it_stops() {
    let root = tempfile::tempdir().expect("isolated directory");
    let mut child = Command::new("/bin/sleep")
        .arg("60")
        .process_group(0)
        .spawn()
        .expect("test-owned process");
    let group = child.id();
    let members = group_members(group, root.path()).expect("process check");
    fs::write(root.path().join(test_hooks::FAIL_OBSERVATION), "").expect("test hook marker");
    let hooked = group_members(group, root.path());
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(members, [group]);
    assert!(hooked.is_err(), "the marker makes the check fail");
    fs::remove_file(root.path().join(test_hooks::FAIL_OBSERVATION)).expect("remove marker");
    assert!(
        group_members(group, root.path())
            .expect("process check")
            .is_empty()
    );
}
