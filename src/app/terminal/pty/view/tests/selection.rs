//! Selection, clipboard output, and interrupt delivery through the native view.

use std::fs;

use alacritty_terminal::grid::{Dimensions, Scroll};
use eframe::egui::{
    self, Event, FontId, FullOutput, Key, Modifiers, OutputCommand, PointerButton, Pos2, RawInput,
    Rect, Vec2, vec2,
};

use crate::app::terminal::pty::Terminal;
use crate::app::terminal::pty::tests::{shell, wait_for};
use crate::app::terminal::pty::view::SELECTION_BG;

fn frame(
    ctx: &egui::Context,
    terminal: &mut Terminal,
    input: RawInput,
) -> (FullOutput, Rect, Vec2) {
    let mut rect = Rect::NOTHING;
    let mut step = Vec2::ZERO;
    let first_frame = terminal.input_id.is_none();
    let output = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(680.0, 400.0))),
            ..input
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                rect = ui.available_rect_before_wrap().shrink(6.0);
                step = ui.fonts(|fonts| {
                    let font = FontId::monospace(13.0);
                    vec2(
                        fonts.glyph_width(&font, 'M').ceil(),
                        fonts.row_height(&font).ceil(),
                    )
                });
                terminal.show(ui, first_frame);
            });
        },
    );
    (output, rect, step)
}

fn button(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn drag(ctx: &egui::Context, terminal: &mut Terminal, from: Pos2, to: Pos2) {
    frame(
        ctx,
        terminal,
        RawInput {
            events: vec![Event::PointerMoved(from), button(from, true)],
            ..Default::default()
        },
    );
    // The final move and release arrive together, as they can in the native app.
    frame(
        ctx,
        terminal,
        RawInput {
            events: vec![Event::PointerMoved(to), button(to, false)],
            ..Default::default()
        },
    );
}

fn command() -> Modifiers {
    Modifiers {
        mac_cmd: true,
        command: true,
        ..Modifiers::NONE
    }
}

fn copied(output: FullOutput) -> Option<String> {
    output
        .platform_output
        .commands
        .into_iter()
        .find_map(|command| match command {
            OutputCommand::CopyText(text) => Some(text),
            _ => None,
        })
}

#[test]
fn drag_selects_and_copies_multiple_lines_in_both_directions() {
    for reverse in [false, true] {
        let directory = tempfile::tempdir().expect("private workspace");
        let ctx = egui::Context::default();
        let mut terminal = shell(
            &ctx,
            directory.path(),
            r"stty raw -echo; printf 'alpha beta\r\nsecond line\r\nREADY'; dd bs=1 of=input.bin 2>/dev/null",
        );
        wait_for(&mut terminal, "the terminal fixture", |terminal| {
            terminal.test_text().contains("READY")
        });
        let (_, rect, step) = frame(&ctx, &mut terminal, RawInput::default());
        let from = rect.min + vec2(0.1 * step.x, 0.5 * step.y);
        let to = rect.min + vec2(6.1 * step.x, 1.5 * step.y);
        let (from, to) = if reverse { (to, from) } else { (from, to) };
        drag(&ctx, &mut terminal, from, to);
        assert_eq!(
            terminal.grid.lock().selection_to_string().as_deref(),
            Some("alpha beta\nsecond")
        );
        assert!(
            terminal
                .visible_cells()
                .0
                .iter()
                .any(|cell| cell.bg == SELECTION_BG)
        );
        let (output, _, _) = frame(
            &ctx,
            &mut terminal,
            RawInput {
                modifiers: command(),
                events: vec![Event::Copy],
                ..Default::default()
            },
        );
        assert_eq!(copied(output).as_deref(), Some("alpha beta\nsecond"));
        let input = directory.path().join("input.bin");
        terminal.write(b"MARKER".to_vec());
        wait_for(&mut terminal, "the terminal fixture", |_| {
            fs::read(&input).is_ok_and(|bytes| bytes.ends_with(b"MARKER"))
        });
        assert_eq!(
            fs::read(input).expect("bytes after copy"),
            b"MARKER",
            "copy must not send an interrupt or pasted text"
        );
    }
}

#[test]
fn a_drag_within_one_frame_keeps_its_original_anchor() {
    let directory = tempfile::tempdir().expect("private workspace");
    let ctx = egui::Context::default();
    let mut terminal = shell(&ctx, directory.path(), "printf 'alpha beta'; read -r line");
    wait_for(&mut terminal, "the terminal fixture", |terminal| {
        terminal.test_text().contains("alpha beta")
    });
    let (_, rect, step) = frame(&ctx, &mut terminal, RawInput::default());
    let from = rect.min + step * 0.1;
    let to = rect.min + vec2(step.x * 5.1, step.y * 0.1);
    frame(
        &ctx,
        &mut terminal,
        RawInput {
            events: vec![
                Event::PointerMoved(from),
                button(from, true),
                Event::PointerMoved(to),
                button(to, false),
            ],
            ..Default::default()
        },
    );
    assert_eq!(
        terminal.grid.lock().selection_to_string().as_deref(),
        Some("alpha")
    );
}

#[test]
fn context_menu_copy_restores_keyboard_focus_for_paste() {
    let directory = tempfile::tempdir().expect("private workspace");
    let ctx = egui::Context::default();
    let mut terminal = shell(
        &ctx,
        directory.path(),
        r"stty raw -echo; printf 'alpha beta'; dd bs=1 of=input.bin 2>/dev/null",
    );
    wait_for(&mut terminal, "the terminal fixture", |terminal| {
        terminal.test_text().contains("alpha beta")
    });
    let (_, rect, step) = frame(&ctx, &mut terminal, RawInput::default());
    drag(
        &ctx,
        &mut terminal,
        rect.min + step * 0.1,
        rect.min + vec2(step.x * 5.1, step.y * 0.1),
    );
    let at = rect.min + vec2(50.0, 40.0);
    for pressed in [true, false] {
        frame(
            &ctx,
            &mut terminal,
            RawInput {
                events: vec![
                    Event::PointerMoved(at),
                    Event::PointerButton {
                        pos: at,
                        button: PointerButton::Secondary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
        );
    }
    let (output, _, _) = frame(&ctx, &mut terminal, RawInput::default());
    let copy_at = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Copy" => {
                Some(text.pos + text.galley.size() * 0.5)
            }
            _ => None,
        })
        .expect("visible Copy menu item");
    let mut clipboard = None;
    for pressed in [true, false] {
        let (output, _, _) = frame(
            &ctx,
            &mut terminal,
            RawInput {
                events: vec![Event::PointerMoved(copy_at), button(copy_at, pressed)],
                ..Default::default()
            },
        );
        clipboard = copied(output).or(clipboard);
    }
    assert_eq!(clipboard.as_deref(), Some("alpha"));
    assert!(terminal.has_keyboard_focus(&ctx));
    frame(
        &ctx,
        &mut terminal,
        RawInput {
            events: vec![Event::Paste("pasted".into())],
            ..Default::default()
        },
    );
    let input = directory.path().join("input.bin");
    wait_for(&mut terminal, "the terminal fixture", |_| {
        fs::read(&input).is_ok_and(|bytes| bytes == b"pasted")
    });
}

#[test]
fn copy_from_scrollback_keeps_the_view_at_its_current_position() {
    let directory = tempfile::tempdir().expect("private workspace");
    let ctx = egui::Context::default();
    let mut terminal = shell(
        &ctx,
        directory.path(),
        "n=0; while [ $n -lt 100 ]; do printf 'history row %s\n' $n; n=$((n+1)); done; printf READY; read -r line",
    );
    wait_for(&mut terminal, "the terminal fixture", |terminal| {
        terminal.test_text().contains("READY")
    });
    let (_, rect, step) = frame(&ctx, &mut terminal, RawInput::default());
    terminal.grid.lock().scroll_display(Scroll::Top);
    let offset = terminal.grid.lock().grid().display_offset();
    assert!(offset > 0);
    let from = rect.min + vec2(0.1 * step.x, 0.5 * step.y);
    let to = rect.min + vec2(13.1 * step.x, 0.5 * step.y);
    drag(&ctx, &mut terminal, from, to);
    let copy = Event::Key {
        key: Key::C,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::CTRL | Modifiers::SHIFT,
    };
    let (output, _, _) = frame(
        &ctx,
        &mut terminal,
        RawInput {
            events: vec![copy],
            ..Default::default()
        },
    );
    assert_eq!(copied(output).as_deref(), Some("history row 0"));
    assert_eq!(terminal.grid.lock().grid().display_offset(), offset);
}

#[test]
fn plain_control_c_reaches_the_child_even_with_selected_text() {
    let directory = tempfile::tempdir().expect("private workspace");
    let ctx = egui::Context::default();
    let mut terminal = shell(
        &ctx,
        directory.path(),
        r"stty raw -echo; printf READY; dd bs=1 count=1 of=input.bin 2>/dev/null",
    );
    wait_for(&mut terminal, "the terminal fixture", |terminal| {
        terminal.test_text().contains("READY")
    });
    let (_, rect, step) = frame(&ctx, &mut terminal, RawInput::default());
    drag(
        &ctx,
        &mut terminal,
        rect.min + step * 0.1,
        rect.min + vec2(step.x * 5.1, step.y * 0.1),
    );
    assert_eq!(
        terminal.grid.lock().selection_to_string().as_deref(),
        Some("READY")
    );
    let event = Event::Key {
        key: Key::C,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::CTRL,
    };
    let (output, _, _) = frame(
        &ctx,
        &mut terminal,
        RawInput {
            events: vec![event],
            ..Default::default()
        },
    );
    assert_eq!(copied(output), None);
    let input = directory.path().join("input.bin");
    wait_for(&mut terminal, "the terminal fixture", |_| {
        fs::read(&input).is_ok_and(|bytes| bytes == [3])
    });
    assert!(terminal.grid.lock().selection.is_none());
}

#[test]
fn exited_terminals_still_allow_selection_and_copy() {
    let directory = tempfile::tempdir().expect("private workspace");
    let ctx = egui::Context::default();
    let mut terminal = shell(&ctx, directory.path(), "printf 'retained output'");
    wait_for(&mut terminal, "the terminal fixture", Terminal::ended);
    let (_, rect, step) = frame(&ctx, &mut terminal, RawInput::default());
    drag(
        &ctx,
        &mut terminal,
        rect.min + step * 0.1,
        rect.min + vec2(step.x * 15.1, step.y * 0.1),
    );
    let (output, _, _) = frame(
        &ctx,
        &mut terminal,
        RawInput {
            events: vec![Event::Copy],
            ..Default::default()
        },
    );
    assert_eq!(copied(output).as_deref(), Some("retained output"));
}

#[test]
fn double_and_triple_click_select_a_word_and_a_line() {
    let directory = tempfile::tempdir().expect("private workspace");
    let ctx = egui::Context::default();
    let mut terminal = shell(&ctx, directory.path(), "printf 'alpha beta'; read -r line");
    wait_for(&mut terminal, "the terminal fixture", |terminal| {
        terminal.test_text().contains("alpha beta")
    });
    let (_, rect, step) = frame(
        &ctx,
        &mut terminal,
        RawInput {
            time: Some(0.0),
            ..Default::default()
        },
    );
    let at = rect.min + vec2(step.x * 7.1, step.y * 0.5);
    for click in 1..=3 {
        let time = f64::from(click) * 0.1;
        frame(
            &ctx,
            &mut terminal,
            RawInput {
                time: Some(time),
                events: vec![Event::PointerMoved(at), button(at, true)],
                ..Default::default()
            },
        );
        frame(
            &ctx,
            &mut terminal,
            RawInput {
                time: Some(time + 0.01),
                events: vec![button(at, false)],
                ..Default::default()
            },
        );
        if click == 2 {
            assert_eq!(
                terminal.grid.lock().selection_to_string().as_deref(),
                Some("beta")
            );
        }
    }
    let (output, _, _) = frame(
        &ctx,
        &mut terminal,
        RawInput {
            time: Some(0.32),
            events: vec![Event::Copy],
            ..Default::default()
        },
    );
    assert_eq!(copied(output).as_deref(), Some("alpha beta\n"));
}

#[test]
fn selection_preserves_wide_combining_and_soft_wrapped_text() {
    let directory = tempfile::tempdir().expect("private workspace");
    let ctx = egui::Context::default();
    let wrapped = "x".repeat(95);
    let mut terminal = shell(
        &ctx,
        directory.path(),
        &format!("printf '界 café\\r\\n{wrapped}\\r\\nREADY'; read -r line"),
    );
    wait_for(&mut terminal, "the terminal fixture", |terminal| {
        terminal.test_text().contains("READY")
    });
    let (_, rect, step) = frame(&ctx, &mut terminal, RawInput::default());
    // Start on the second cell of the wide character.
    drag(
        &ctx,
        &mut terminal,
        rect.min + vec2(step.x * 1.1, step.y * 0.5),
        rect.min + vec2(step.x * 2.1, step.y * 0.5),
    );
    assert_eq!(
        terminal.grid.lock().selection_to_string().as_deref(),
        Some("界")
    );
    assert!(
        terminal
            .visible_cells()
            .0
            .iter()
            .any(|cell| cell.col == 0 && cell.wide && cell.bg == SELECTION_BG)
    );
    drag(
        &ctx,
        &mut terminal,
        rect.min + vec2(step.x * 3.1, step.y * 0.5),
        rect.min + vec2(step.x * 7.1, step.y * 0.5),
    );
    assert_eq!(
        terminal.grid.lock().selection_to_string().as_deref(),
        Some("café")
    );
    let columns = terminal.grid.lock().columns();
    drag(
        &ctx,
        &mut terminal,
        rect.min + vec2(step.x * 0.1, step.y * 1.5),
        rect.min + vec2(step.x * ((95 - columns) as f32 + 0.1), step.y * 2.5),
    );
    let (output, _, _) = frame(
        &ctx,
        &mut terminal,
        RawInput {
            events: vec![Event::Copy],
            ..Default::default()
        },
    );
    assert_eq!(copied(output), Some(wrapped));
}

#[test]
fn dragging_past_the_top_edge_scrolls_into_history() {
    let directory = tempfile::tempdir().expect("private workspace");
    let ctx = egui::Context::default();
    let mut terminal = shell(
        &ctx,
        directory.path(),
        "n=0; while [ $n -lt 100 ]; do printf 'history row %s\n' $n; n=$((n+1)); done; printf READY; read -r line",
    );
    wait_for(&mut terminal, "the terminal fixture", |terminal| {
        terminal.test_text().contains("READY")
    });
    let (_, rect, step) = frame(
        &ctx,
        &mut terminal,
        RawInput {
            time: Some(0.0),
            ..Default::default()
        },
    );
    let from = rect.min + step * 0.5;
    frame(
        &ctx,
        &mut terminal,
        RawInput {
            time: Some(0.1),
            events: vec![Event::PointerMoved(from), button(from, true)],
            ..Default::default()
        },
    );
    let to = Pos2::new(from.x, rect.top() - 1.0);
    frame(
        &ctx,
        &mut terminal,
        RawInput {
            time: Some(0.2),
            events: vec![Event::PointerMoved(to)],
            ..Default::default()
        },
    );
    assert_eq!(terminal.grid.lock().grid().display_offset(), 1);
    frame(
        &ctx,
        &mut terminal,
        RawInput {
            time: Some(0.21),
            events: vec![button(to, false)],
            ..Default::default()
        },
    );
    assert!(
        terminal
            .grid
            .lock()
            .selection_to_string()
            .is_some_and(|text| !text.is_empty())
    );
}

#[cfg(target_os = "linux")]
#[test]
fn only_plain_linux_ctrl_copy_interrupts_the_focused_pty() {
    let directory = tempfile::tempdir().expect("private fixture workspace");
    let ctx = egui::Context::default();
    let mut terminal = shell(
        &ctx,
        directory.path(),
        r#"trap 'printf "LOCAL INTERRUPT\n"; exit 42' INT
stty -echo
printf 'LOCAL FIXTURE READY\n'
while IFS= read -r line; do printf 'REPLY:%s\n' "$line"; done"#,
    );
    wait_for(&mut terminal, "local fixture startup", |terminal| {
        terminal.test_text().contains("LOCAL FIXTURE READY")
    });
    let frame = |terminal: &mut Terminal, modifiers, events| {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(680.0, 400.0))),
                modifiers,
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| terminal.show(ui, true));
            },
        );
    };
    let ctrl = egui::Modifiers {
        ctrl: true,
        command: true,
        ..egui::Modifiers::NONE
    };
    for modifiers in [
        egui::Modifiers::NONE,
        egui::Modifiers {
            shift: true,
            ..ctrl
        },
    ] {
        frame(
            &mut terminal,
            modifiers,
            vec![egui::Event::Copy, egui::Event::Cut],
        );
    }
    frame(
        &mut terminal,
        egui::Modifiers::NONE,
        vec![
            egui::Event::Text("still running".into()),
            egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    wait_for(
        &mut terminal,
        "input after clipboard commands",
        |terminal| terminal.test_text().contains("REPLY:still running"),
    );
    assert!(
        !terminal.ended(),
        "copy commands must not interrupt the child"
    );

    frame(&mut terminal, ctrl, vec![egui::Event::Copy]);
    wait_for(&mut terminal, "the PTY interrupt", |terminal| {
        terminal.ended()
            && terminal.exit_code == Some(42)
            && terminal.test_text().contains("LOCAL INTERRUPT")
    });
}
