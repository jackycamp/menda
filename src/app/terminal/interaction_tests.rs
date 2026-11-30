//! Exercise egui input through a real PTY with local programs, without providers.

use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{Event, Key, Modifiers, Pos2, RawInput};

use super::*;

fn start(ctx: &egui::Context, directory: &Path, script: &str) -> Terminal {
    Terminal::start(
        ctx,
        "/bin/sh".into(),
        vec!["-c".into(), script.into()],
        directory,
    )
    .expect("start local terminal fixture")
}

fn frame(ctx: &egui::Context, terminal: &mut Terminal, mut input: RawInput) {
    input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(680.0, 400.0)));
    let _ = ctx.run(input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| terminal.show(ui, true));
    });
}

fn wait_for(terminal: &mut Terminal, done: impl Fn(&Terminal) -> bool) {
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

fn enter(modifiers: Modifiers) -> Event {
    Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn control_enter_sends_a_newline_without_submitting_the_draft() {
    let directory = tempfile::tempdir().expect("private terminal workspace");
    let ctx = egui::Context::default();
    let mut terminal = start(
        &ctx,
        directory.path(),
        "stty raw -echo; printf READY; dd bs=1 count=13 of=input.bin 2>/dev/null; printf RECEIVED",
    );
    wait_for(&mut terminal, |terminal| {
        terminal.test_text().contains("READY")
    });
    frame(
        &ctx,
        &mut terminal,
        RawInput {
            events: vec![
                Event::Text("first".into()),
                enter(Modifiers::CTRL),
                Event::Text("second".into()),
            ],
            ..Default::default()
        },
    );
    let input = directory.path().join("input.bin");
    wait_for(&mut terminal, |_| {
        fs::read(&input).is_ok_and(|bytes| bytes.len() == 12)
    });
    assert_eq!(fs::read(&input).expect("draft bytes"), b"first\nsecond");
    assert!(!terminal.test_text().contains("RECEIVED"));
    frame(
        &ctx,
        &mut terminal,
        RawInput {
            events: vec![enter(Modifiers::NONE)],
            ..Default::default()
        },
    );
    wait_for(&mut terminal, |terminal| {
        terminal.test_text().contains("RECEIVED")
    });
    assert_eq!(
        fs::read(input).expect("submitted bytes"),
        b"first\nsecond\r"
    );
}
