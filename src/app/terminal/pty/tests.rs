use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::vec2;
use rustix::process::{Pid, getpgid, test_kill_process};

use super::*;

#[test]
fn mouse_points_use_logical_cells_and_stay_inside_the_grid() {
    let size = Size {
        cols: 4,
        rows: 3,
        width: 16,
        height: 32,
    };
    let rect = Rect::from_min_size(egui::Pos2::new(10.0, 20.0), vec2(32.0, 48.0));
    let step = vec2(8.0, 16.0);
    for (pointer, expected) in [
        ((10.0, 20.0), Point::new(Line(0), Column(0))),
        ((17.9, 35.9), Point::new(Line(0), Column(0))),
        ((18.0, 36.0), Point::new(Line(1), Column(1))),
        ((41.9, 67.9), Point::new(Line(2), Column(3))),
        ((-4.0, -2.0), Point::new(Line(0), Column(0))),
        ((1000.0, 1000.0), Point::new(Line(2), Column(3))),
    ] {
        let pointer = egui::Pos2::from(pointer);
        assert_eq!(
            size.point_at(pointer, rect, step),
            expected,
            "pointer {pointer:?}"
        );
    }
}

pub(crate) fn shell(ctx: &egui::Context, workspace: &Path, script: &str) -> Terminal {
    Terminal::start(
        ctx,
        "/bin/sh".into(),
        vec!["-c".into(), script.into()],
        workspace,
    )
    .expect("start local PTY fixture")
}

pub(crate) fn wait_for(
    terminal: &mut Terminal,
    description: &str,
    done: impl Fn(&Terminal) -> bool,
) {
    let deadline = Instant::now() + crate::app::TEST_DEADLINE;
    loop {
        terminal.update();
        if done(terminal) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {description}"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn pid(terminal: &Terminal) -> Pid {
    terminal.io.as_ref().expect("PTY worker").child
}

#[test]
fn a_missing_workspace_never_runs_the_agent_in_the_inherited_directory() {
    let directory = tempfile::tempdir().expect("private fixture workspace");
    let marker = directory.path().join("agent-ran");
    let cwd = directory.path().join("removed-workspace");
    std::fs::create_dir(&cwd).expect("make a workspace");
    std::fs::remove_dir(&cwd).expect("remove the workspace before PTY launch");
    let ctx = egui::Context::default();
    let mut terminal = Terminal::start(
        &ctx,
        "/usr/bin/touch".into(),
        vec![marker.to_str().expect("fixture path").into()],
        &cwd,
    )
    .expect("start the checked launcher");
    wait_for(&mut terminal, "the checked launcher exit", Terminal::ended);
    assert_eq!(terminal.exit_code, Some(125));
    assert!(
        !marker.exists(),
        "the agent must not run after a failed chdir"
    );
}

#[test]
fn dropping_the_terminal_reaps_a_child_that_ignores_hangup() {
    let directory = tempfile::tempdir().expect("private fixture workspace");
    let ctx = egui::Context::default();
    let mut terminal = shell(
        &ctx,
        directory.path(),
        "trap '' HUP; printf 'LOCAL FIXTURE READY\n'; while IFS= read -r line; do :; done",
    );
    wait_for(&mut terminal, "local fixture startup", |terminal| {
        terminal.test_text().contains("LOCAL FIXTURE READY")
    });
    let child = pid(&terminal);
    drop(terminal);
    assert_eq!(test_kill_process(child), Err(rustix::io::Errno::SRCH));
}

#[cfg(target_os = "macos")]
#[test]
fn closing_a_pty_drains_output_written_during_hangup() {
    const PROBE: &str = "MENDA_TEST_CLOSE_PTY_DRAIN";
    if std::env::var_os(PROBE).is_none() {
        let mut probe = Command::new(std::env::current_exe().expect("test executable"))
            .args([
                "--exact",
                concat!(
                    module_path!(),
                    "::closing_a_pty_drains_output_written_during_hangup"
                )
                .split_once("::")
                .expect("crate-qualified test name")
                .1,
            ])
            .env(PROBE, "1")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("start independent close probe");
        let deadline = Instant::now() + crate::app::TEST_DEADLINE;
        while probe.try_wait().expect("close probe status").is_none() {
            if Instant::now() >= deadline {
                probe.kill().expect("stop the test-owned close probe");
                probe.wait().expect("reap close probe after deadline");
                panic!("closing the full PTY did not reap its leader");
            }
            thread::sleep(Duration::from_millis(10));
        }
        let result = probe.wait_with_output().expect("read close probe");
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }

    let directory = tempfile::tempdir().expect("private fixture workspace");
    let ctx = egui::Context::default();
    // A foreground program can write a final screen during HUP handling.
    // On macOS, even KILL cannot finish until the master drains the full tty queue.
    let mut terminal = Terminal::start(
        &ctx,
        "python3".into(),
        vec![
            "-c".into(),
            "import os,signal; signal.signal(signal.SIGHUP, lambda *_: os.write(1,b'x'*1048576)); print('HANGUP FIXTURE READY',flush=True); signal.pause()".into(),
        ],
        directory.path(),
    )
    .expect("start the full PTY fixture");
    wait_for(&mut terminal, "full PTY fixture startup", |terminal| {
        terminal.test_text().contains("HANGUP FIXTURE READY")
    });
    let child = pid(&terminal);
    drop(terminal);
    assert_eq!(test_kill_process(child), Err(rustix::io::Errno::SRCH));
}

fn helper_is_alive(pid: Pid) -> bool {
    let output = Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &pid.as_raw_nonzero().get().to_string()])
        .output()
        .expect("inspect the fixture helper state");
    let status = String::from_utf8_lossy(&output.stdout);
    let status = status.trim();
    !status.is_empty() && !status.starts_with('Z')
}

#[test]
fn the_pty_stops_its_group_when_the_leader_exits_first() {
    for natural_exit in [false, true] {
        let directory = tempfile::tempdir().expect("private fixture workspace");
        let ctx = egui::Context::default();
        let mut terminal = shell(
            &ctx,
            directory.path(),
            r#"trap 'exit 0' HUP
(
    trap '' HUP
    : > helper-ready
    exec /bin/sleep 15
) &
helper=$!
while [ ! -f helper-ready ]; do /bin/sleep 0.01; done
printf '%s\n' "$helper" > helper-pid
printf 'HELPER READY\n'
while IFS= read -r line; do
    if [ "$line" = exit ]; then
        printf 'FINAL OUTPUT\n'
        exit 23
    fi
done"#,
        );
        wait_for(&mut terminal, "same-group helper startup", |terminal| {
            terminal.test_text().contains("HELPER READY")
        });
        let child = pid(&terminal);
        let helper =
            std::fs::read_to_string(directory.path().join("helper-pid")).expect("helper PID file");
        let helper = Pid::from_raw(helper.trim().parse().expect("helper PID integer"))
            .expect("positive helper PID");
        assert_eq!(getpgid(Some(helper)).expect("helper group"), child);
        assert!(helper_is_alive(helper), "test helper must still be alive");
        if natural_exit {
            terminal.write(b"exit\r".to_vec());
            wait_for(&mut terminal, "natural exit and final output", |terminal| {
                terminal.ended()
                    && terminal.exit_code == Some(23)
                    && terminal.test_text().contains("FINAL OUTPUT")
            });
            assert_eq!(test_kill_process(child), Err(rustix::io::Errno::SRCH));
        }
        drop(terminal);
        let deadline = Instant::now() + Duration::from_secs(2);
        while helper_is_alive(helper) {
            assert!(
                Instant::now() < deadline,
                "unreaped group member survived close"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(test_kill_process(child), Err(rustix::io::Errno::SRCH));
    }
}

#[test]
fn synchronized_output_becomes_visible_without_more_pty_bytes() {
    let directory = tempfile::tempdir().expect("private fixture workspace");
    let ctx = egui::Context::default();
    let mut terminal = shell(
        &ctx,
        directory.path(),
        r"printf '\033[?2026hSYNC TIMEOUT TEXT\n'; while IFS= read -r line; do :; done",
    );
    wait_for(
        &mut terminal,
        "the synchronized output timeout",
        |terminal| terminal.test_text().contains("SYNC TIMEOUT TEXT"),
    );
    assert!(!terminal.ended(), "the process is still waiting for input");
}
