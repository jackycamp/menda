//! Exercise egui input through a real PTY with local programs, without providers.

use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{DroppedFile, Event, Key, Modifiers, MouseWheelUnit, Pos2, RawInput};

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
        let first_frame = terminal.input_id.is_none();
        egui::CentralPanel::default().show(ctx, |ui| terminal.show(ui, first_frame));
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
fn modified_enter_sends_a_newline_without_submitting_the_draft() {
    for modifiers in [
        Modifiers::CTRL,
        Modifiers::SHIFT,
        Modifiers::CTRL | Modifiers::SHIFT,
    ] {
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
                    enter(modifiers),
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
}

fn wheel(delta: f32, modifiers: Modifiers) -> RawInput {
    RawInput {
        modifiers,
        events: vec![
            Event::PointerMoved(Pos2::new(80.0, 80.0)),
            Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                delta: vec2(0.0, delta),
                modifiers,
            },
        ],
        ..Default::default()
    }
}

#[test]
fn small_trackpad_movements_scroll_history_in_both_directions() {
    let directory = tempfile::tempdir().expect("private terminal workspace");
    let ctx = egui::Context::default();
    let mut terminal = start(
        &ctx,
        directory.path(),
        "n=0; while [ $n -lt 100 ]; do printf 'history row %s\n' $n; n=$((n+1)); done; printf READY; read -r line",
    );
    wait_for(&mut terminal, |terminal| {
        terminal.test_text().contains("READY")
    });
    frame(&ctx, &mut terminal, wheel(0.0, Modifiers::NONE));
    for _ in 0..100 {
        frame(&ctx, &mut terminal, wheel(0.5, Modifiers::NONE));
    }
    assert!(terminal.grid.lock().grid().display_offset() > 0);
    assert!(!terminal.test_text().contains("READY"));
    for _ in 0..100 {
        frame(&ctx, &mut terminal, wheel(-0.5, Modifiers::NONE));
    }
    assert_eq!(terminal.grid.lock().grid().display_offset(), 0);
    assert!(terminal.test_text().contains("READY"));
}

#[test]
fn leaving_the_terminal_discards_partial_trackpad_movement() {
    let directory = tempfile::tempdir().expect("private terminal workspace");
    let ctx = egui::Context::default();
    let mut terminal = start(
        &ctx,
        directory.path(),
        "n=0; while [ $n -lt 100 ]; do printf 'history row %s\\n' $n; n=$((n+1)); done; printf READY; read -r line",
    );
    wait_for(&mut terminal, |terminal| {
        terminal.test_text().contains("READY")
    });
    frame(&ctx, &mut terminal, wheel(0.0, Modifiers::NONE));
    let line_height = ctx.fonts(|fonts| fonts.row_height(&FontId::monospace(13.0)).ceil());
    frame(
        &ctx,
        &mut terminal,
        wheel(line_height * 0.75, Modifiers::NONE),
    );
    assert_eq!(terminal.grid.lock().grid().display_offset(), 0);
    frame(
        &ctx,
        &mut terminal,
        RawInput {
            events: vec![Event::PointerMoved(Pos2::new(700.0, 500.0))],
            ..Default::default()
        },
    );
    frame(
        &ctx,
        &mut terminal,
        wheel(line_height * 0.75, Modifiers::NONE),
    );
    assert_eq!(terminal.grid.lock().grid().display_offset(), 0);
    frame(
        &ctx,
        &mut terminal,
        wheel(line_height * 0.25, Modifiers::NONE),
    );
    assert_eq!(terminal.grid.lock().grid().display_offset(), 1);
}

#[test]
fn finished_mouse_aware_sessions_keep_scrolling_local() {
    let directory = tempfile::tempdir().expect("private terminal workspace");
    let ctx = egui::Context::default();
    let mut terminal = start(
        &ctx,
        directory.path(),
        "n=0; while [ $n -lt 100 ]; do printf 'history row %s\\n' $n; n=$((n+1)); done; printf '\\033[?1000h\\033[?1006hREADY'",
    );
    wait_for(&mut terminal, Terminal::ended);
    assert!(terminal.test_text().contains("READY"));
    assert!(terminal.grid.lock().mode().intersects(TermMode::MOUSE_MODE));
    frame(&ctx, &mut terminal, wheel(0.0, Modifiers::NONE));
    frame(&ctx, &mut terminal, wheel(64.0, Modifiers::NONE));
    assert!(terminal.grid.lock().grid().display_offset() > 0);
}

#[test]
fn a_mouse_aware_child_receives_wheel_reports_instead_of_history_keys() {
    let directory = tempfile::tempdir().expect("private terminal workspace");
    let ctx = egui::Context::default();
    let mut terminal = start(
        &ctx,
        directory.path(),
        r"stty raw -echo; printf '\033[?1049h\033[?1000h\033[?1006hREADY'; dd bs=1 of=input.bin 2>/dev/null",
    );
    wait_for(&mut terminal, |terminal| {
        terminal.test_text().contains("READY")
    });
    frame(&ctx, &mut terminal, wheel(0.0, Modifiers::NONE));
    frame(&ctx, &mut terminal, wheel(32.0, Modifiers::NONE));
    let input = directory.path().join("input.bin");
    wait_for(&mut terminal, |_| {
        fs::read(&input).is_ok_and(|bytes| bytes.ends_with(b"M"))
    });
    let up = fs::read_to_string(&input).expect("upward mouse reports");
    assert!(
        up.split_terminator('M')
            .all(|report| report.starts_with("\x1b[<64;"))
    );
    assert_eq!(terminal.grid.lock().grid().display_offset(), 0);
    frame(&ctx, &mut terminal, wheel(-32.0, Modifiers::NONE));
    // Wait for a marker queued after all normal wheel reports, rather than
    // sampling while the child is still writing those reports byte by byte.
    terminal.write(b"BEFORE".to_vec());
    wait_for(&mut terminal, |_| {
        fs::read(&input).is_ok_and(|bytes| bytes.ends_with(b"BEFORE"))
    });
    let before_shift = fs::read(&input).expect("mouse reports");
    assert!(before_shift.windows(6).any(|bytes| bytes == b"\x1b[<65;"));
    frame(&ctx, &mut terminal, wheel(64.0, Modifiers::SHIFT));
    // An input marker travels behind any incorrectly forwarded Shift+wheel bytes.
    terminal.write(b"MARKER".to_vec());
    wait_for(&mut terminal, |_| {
        fs::read(&input).is_ok_and(|bytes| bytes.ends_with(b"MARKER"))
    });
    assert_eq!(
        fs::read(input).expect("local scroll override"),
        [before_shift, b"MARKER".to_vec()].concat()
    );
}

#[test]
fn alternate_screen_scroll_uses_the_childs_cursor_key_mode() {
    for (mode, arrow) in [("l", b"\x1b[A"), ("h", b"\x1bOA")] {
        let directory = tempfile::tempdir().expect("private terminal workspace");
        let ctx = egui::Context::default();
        let mut terminal = start(
            &ctx,
            directory.path(),
            &format!(
                "stty raw -echo; printf '\\033[?1049h\\033[?1{mode}READY'; dd bs=1 of=input.bin 2>/dev/null"
            ),
        );
        wait_for(&mut terminal, |terminal| {
            terminal.test_text().contains("READY")
        });
        frame(&ctx, &mut terminal, wheel(0.0, Modifiers::NONE));
        frame(&ctx, &mut terminal, wheel(32.0, Modifiers::NONE));
        let input = directory.path().join("input.bin");
        wait_for(&mut terminal, |_| {
            fs::read(&input).is_ok_and(|bytes| bytes.len() >= 3)
        });
        let bytes = fs::read(input).expect("alternate scroll keys");
        assert!(bytes.chunks_exact(3).all(|bytes| bytes == arrow));
    }
}

#[test]
fn alternate_scroll_can_be_disabled_or_overridden_with_shift() {
    for (escape, modifiers) in [(r"\033[?1007l", Modifiers::NONE), ("", Modifiers::SHIFT)] {
        let directory = tempfile::tempdir().expect("private terminal workspace");
        let ctx = egui::Context::default();
        let mut terminal = start(
            &ctx,
            directory.path(),
            &format!(
                "stty raw -echo; printf '\\033[?1049h{escape}READY'; dd bs=1 of=input.bin 2>/dev/null"
            ),
        );
        wait_for(&mut terminal, |terminal| {
            terminal.test_text().contains("READY")
        });
        frame(&ctx, &mut terminal, wheel(0.0, Modifiers::NONE));
        frame(&ctx, &mut terminal, wheel(64.0, modifiers));
        terminal.write(b"MARKER".to_vec());
        let input = directory.path().join("input.bin");
        wait_for(&mut terminal, |_| {
            fs::read(&input).is_ok_and(|bytes| bytes.ends_with(b"MARKER"))
        });
        assert_eq!(
            fs::read(input).expect("local alternate scroll"),
            b"MARKER",
            "local scrolling must not forward input to the child"
        );
    }
}

#[test]
fn file_drops_paste_literal_paths_without_submitting_or_repeating() {
    for bracketed in [false, true] {
        let directory = tempfile::tempdir().expect("private terminal workspace");
        let ctx = egui::Context::default();
        let enable = if bracketed { r"\033[?2004h" } else { "" };
        let mut terminal = start(
            &ctx,
            directory.path(),
            &format!("stty raw -echo; printf '{enable}READY'; dd bs=1 of=input.bin 2>/dev/null"),
        );
        wait_for(&mut terminal, |terminal| {
            terminal.test_text().contains("READY")
        });
        frame(&ctx, &mut terminal, RawInput::default());
        let image = directory.path().join("test image.png");
        let file = directory.path().join("Jack's café.txt");
        fs::write(&image, []).expect("fixture image");
        fs::write(&file, []).expect("fixture file");
        let dropped_files = [image.clone(), file.clone()]
            .into_iter()
            .map(|path| DroppedFile {
                path: Some(path),
                ..Default::default()
            })
            .collect();
        frame(
            &ctx,
            &mut terminal,
            RawInput {
                // macOS can deliver a native drop without a pointer position.
                focused: false,
                events: vec![Event::PointerGone],
                dropped_files,
                ..Default::default()
            },
        );
        let text = format!(
            "'{}' '{}' ",
            image.display(),
            file.display().to_string().replace('\'', "'\\''")
        );
        let mut expected = if bracketed {
            format!("\x1b[200~{text}\x1b[201~").into_bytes()
        } else {
            text.into_bytes()
        };
        let input = directory.path().join("input.bin");
        wait_for(&mut terminal, |_| {
            fs::read(&input).is_ok_and(|bytes| bytes.len() == expected.len())
        });
        assert_eq!(fs::read(&input).expect("dropped path bytes"), expected);
        assert!(!expected.contains(&b'\r'));
        assert!(!expected.contains(&b'\n'));
        // A later frame must not paste the same files a second time.
        frame(&ctx, &mut terminal, RawInput::default());
        frame(
            &ctx,
            &mut terminal,
            RawInput {
                events: vec![enter(Modifiers::NONE)],
                ..Default::default()
            },
        );
        expected.push(b'\r');
        wait_for(&mut terminal, |_| {
            fs::read(&input).is_ok_and(|bytes| bytes.ends_with(b"\r"))
        });
        assert_eq!(
            fs::read(input).expect("single paste and explicit submit"),
            expected
        );
    }
}

#[test]
fn drops_outside_the_terminal_do_not_enter_the_pty() {
    let directory = tempfile::tempdir().expect("private terminal workspace");
    let ctx = egui::Context::default();
    let mut terminal = start(
        &ctx,
        directory.path(),
        "stty raw -echo; printf READY; dd bs=1 of=input.bin 2>/dev/null",
    );
    wait_for(&mut terminal, |terminal| {
        terminal.test_text().contains("READY")
    });
    frame(&ctx, &mut terminal, RawInput::default());
    frame(
        &ctx,
        &mut terminal,
        RawInput {
            events: vec![Event::PointerMoved(Pos2::new(1.0, 1.0))],
            dropped_files: vec![DroppedFile {
                path: Some("/tmp/outside.txt".into()),
                ..Default::default()
            }],
            ..Default::default()
        },
    );
    frame(
        &ctx,
        &mut terminal,
        RawInput {
            events: vec![Event::Text("MARKER".into())],
            ..Default::default()
        },
    );
    let input = directory.path().join("input.bin");
    wait_for(&mut terminal, |_| {
        fs::read(&input).is_ok_and(|bytes| bytes.ends_with(b"MARKER"))
    });
    assert_eq!(
        fs::read(input).expect("input after outside drop"),
        b"MARKER"
    );
}
