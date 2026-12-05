use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::app::terminal::pty::Terminal;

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
