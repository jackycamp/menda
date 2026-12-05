use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::app::terminal::pty::Terminal;

pub(super) fn start(ctx: &egui::Context, directory: &Path, script: &str) -> Terminal {
    Terminal::start(
        ctx,
        "/bin/sh".into(),
        vec!["-c".into(), script.into()],
        directory,
    )
    .expect("start local terminal fixture")
}

pub(super) fn wait_for(terminal: &mut Terminal, done: impl Fn(&Terminal) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        terminal.update();
        if done(terminal) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "terminal fixture did not respond"
        );
        thread::sleep(Duration::from_millis(5));
    }
}
