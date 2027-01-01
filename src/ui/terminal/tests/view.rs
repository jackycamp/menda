mod interaction {
    use std::fs;

    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::term::TermMode;
    use eframe::egui::{
        self, DroppedFile, Event, FontId, Key, Modifiers, MouseWheelUnit, Pos2, RawInput, Rect,
        vec2,
    };

    use crate::ui::terminal::agent_keys::AgentKeys;
    use crate::ui::terminal::pty::Terminal;
    use crate::ui::terminal::tests::support::{shell, wait_for};
    use crate::ui::tests::support::typed;

    fn frame(ctx: &egui::Context, terminal: &mut Terminal, mut input: RawInput) -> bool {
        let mut viewing_latest = false;
        input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(680.0, 400.0)));
        let _ = ctx.run(input, |ctx| {
            let first_frame = terminal.input_id.is_none();
            viewing_latest = egui::CentralPanel::default()
                .show(ctx, |ui| terminal.show(ui, first_frame))
                .inner
                .viewing_latest;
        });
        viewing_latest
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
            let mut terminal = shell(
                &ctx,
                directory.path(),
                "stty raw -echo; printf READY; dd bs=1 count=13 of=input.bin 2>/dev/null; printf RECEIVED",
            );
            wait_for(&mut terminal, "the terminal fixture", |terminal| {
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
            wait_for(&mut terminal, "the terminal fixture", |_| {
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
            wait_for(&mut terminal, "the terminal fixture", |terminal| {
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
        let mut terminal = shell(
            &ctx,
            directory.path(),
            "n=0; while [ $n -lt 100 ]; do printf 'history row %s\n' $n; n=$((n+1)); done; printf READY; read -r line",
        );
        wait_for(&mut terminal, "the terminal fixture", |terminal| {
            terminal.test_text().contains("READY")
        });
        frame(&ctx, &mut terminal, wheel(0.0, Modifiers::NONE));
        for _ in 0..100 {
            frame(&ctx, &mut terminal, wheel(0.5, Modifiers::NONE));
        }
        assert!(terminal.grid.lock().grid().display_offset() > 0);
        assert!(!terminal.test_text().contains("READY"));
        assert!(!frame(&ctx, &mut terminal, RawInput::default()));
        for _ in 0..100 {
            frame(&ctx, &mut terminal, wheel(-0.5, Modifiers::NONE));
        }
        assert_eq!(terminal.grid.lock().grid().display_offset(), 0);
        assert!(terminal.test_text().contains("READY"));
        assert!(frame(&ctx, &mut terminal, RawInput::default()));
    }

    #[test]
    fn agent_flushes_j_on_an_idle_frame_and_when_focus_leaves() {
        let directory = tempfile::tempdir().expect("private terminal workspace");
        let ctx = egui::Context::default();
        let mut terminal = shell(
            &ctx,
            directory.path(),
            "stty raw -echo; printf READY; dd bs=1 of=input.bin 2>/dev/null",
        );
        terminal.agent_keys = Some(AgentKeys::new(std::time::Duration::from_secs(1)));
        wait_for(&mut terminal, "the terminal fixture", |terminal| {
            terminal.test_text().contains("READY")
        });
        let input = directory.path().join("input.bin");
        let at = |time, events, focused| RawInput {
            time: Some(time),
            events,
            focused,
            ..Default::default()
        };
        frame(&ctx, &mut terminal, at(1.0, typed("j"), true));
        frame(&ctx, &mut terminal, at(1.2, vec![], true));
        wait_for(&mut terminal, "lone j", |_| {
            fs::read(&input).is_ok_and(|bytes| bytes == b"j")
        });
        frame(&ctx, &mut terminal, at(2.0, typed("j"), true));
        frame(&ctx, &mut terminal, at(2.05, vec![], false));
        wait_for(&mut terminal, "j on focus loss", |_| {
            fs::read(&input).is_ok_and(|bytes| bytes == b"jj")
        });
        let mut events = typed("jk");
        events.push(Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        frame(&ctx, &mut terminal, at(3.0, events, true));
        wait_for(&mut terminal, "Escape in Normal mode", |_| {
            fs::read(&input).is_ok_and(|bytes| bytes == b"jj\x1b")
        });
    }

    #[test]
    fn agent_ctrl_keys_scroll_history_instead_of_reaching_the_child() {
        let directory = tempfile::tempdir().expect("private terminal workspace");
        let ctx = egui::Context::default();
        let mut terminal = shell(
            &ctx,
            directory.path(),
            "n=0; while [ $n -lt 100 ]; do printf 'history row %s\\n' $n; n=$((n+1)); done; stty raw -echo; printf READY; dd bs=1 of=input.bin 2>/dev/null",
        );
        wait_for(&mut terminal, "the terminal fixture", |terminal| {
            terminal.test_text().contains("READY")
        });
        let ctrl = |keys: &[Key]| RawInput {
            modifiers: Modifiers::CTRL,
            events: keys
                .iter()
                .map(|&key| Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::CTRL,
                })
                .collect(),
            ..Default::default()
        };
        let offset = |terminal: &Terminal| terminal.grid.lock().grid().display_offset();
        frame(&ctx, &mut terminal, ctrl(&[Key::U]));
        assert_eq!(offset(&terminal), 0);
        terminal.agent_keys = Some(AgentKeys::new(std::time::Duration::from_secs(1)));
        let half = terminal.grid.lock().screen_lines() / 2;
        frame(&ctx, &mut terminal, ctrl(&[Key::K, Key::K]));
        assert_eq!(offset(&terminal), 2);
        frame(&ctx, &mut terminal, ctrl(&[Key::U]));
        assert_eq!(offset(&terminal), 2 + half);
        frame(&ctx, &mut terminal, ctrl(&[Key::D, Key::J, Key::J]));
        assert_eq!(offset(&terminal), 0);
        terminal.write(b"MARKER".to_vec());
        let input = directory.path().join("input.bin");
        wait_for(&mut terminal, "the terminal fixture", |_| {
            fs::read(&input).is_ok_and(|bytes| bytes.ends_with(b"MARKER"))
        });
        assert_eq!(fs::read(input).expect("child input"), b"\x15MARKER");
    }

    #[test]
    fn leaving_the_terminal_discards_partial_trackpad_movement() {
        let directory = tempfile::tempdir().expect("private terminal workspace");
        let ctx = egui::Context::default();
        let mut terminal = shell(
            &ctx,
            directory.path(),
            "n=0; while [ $n -lt 100 ]; do printf 'history row %s\\n' $n; n=$((n+1)); done; printf READY; read -r line",
        );
        wait_for(&mut terminal, "the terminal fixture", |terminal| {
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
        let mut terminal = shell(
            &ctx,
            directory.path(),
            "n=0; while [ $n -lt 100 ]; do printf 'history row %s\\n' $n; n=$((n+1)); done; printf '\\033[?1000h\\033[?1006hREADY'",
        );
        wait_for(&mut terminal, "the terminal fixture", Terminal::ended);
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
        let mut terminal = shell(
            &ctx,
            directory.path(),
            r"stty raw -echo; printf '\033[?1049h\033[?1000h\033[?1006hREADY'; dd bs=1 of=input.bin 2>/dev/null",
        );
        wait_for(&mut terminal, "the terminal fixture", |terminal| {
            terminal.test_text().contains("READY")
        });
        frame(&ctx, &mut terminal, wheel(0.0, Modifiers::NONE));
        frame(&ctx, &mut terminal, wheel(32.0, Modifiers::NONE));
        let input = directory.path().join("input.bin");
        wait_for(&mut terminal, "the terminal fixture", |_| {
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
        wait_for(&mut terminal, "the terminal fixture", |_| {
            fs::read(&input).is_ok_and(|bytes| bytes.ends_with(b"BEFORE"))
        });
        let before_shift = fs::read(&input).expect("mouse reports");
        assert!(before_shift.windows(6).any(|bytes| bytes == b"\x1b[<65;"));
        frame(&ctx, &mut terminal, wheel(64.0, Modifiers::SHIFT));
        // An input marker travels behind any incorrectly forwarded Shift+wheel bytes.
        terminal.write(b"MARKER".to_vec());
        wait_for(&mut terminal, "the terminal fixture", |_| {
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
            let mut terminal = shell(
                &ctx,
                directory.path(),
                &format!(
                    "stty raw -echo; printf '\\033[?1049h\\033[?1{mode}READY'; dd bs=1 of=input.bin 2>/dev/null"
                ),
            );
            wait_for(&mut terminal, "the terminal fixture", |terminal| {
                terminal.test_text().contains("READY")
            });
            terminal.agent_keys = Some(AgentKeys::new(std::time::Duration::from_secs(1)));
            frame(
                &ctx,
                &mut terminal,
                RawInput {
                    events: typed("j"),
                    ..wheel(0.0, Modifiers::NONE)
                },
            );
            frame(&ctx, &mut terminal, wheel(32.0, Modifiers::NONE));
            let input = directory.path().join("input.bin");
            terminal.write(b"END".to_vec());
            wait_for(&mut terminal, "wheel and marker", |_| {
                fs::read(&input).is_ok_and(|bytes| bytes.ends_with(b"END"))
            });
            let bytes = fs::read(input).expect("alternate scroll keys");
            assert_eq!(bytes[0], b'j', "pending text precedes wheel input");
            let arrows = &bytes[1..bytes.len() - 3];
            assert!(!arrows.is_empty());
            assert!(arrows.chunks(3).all(|bytes| bytes == arrow));
        }
    }

    #[test]
    fn alternate_scroll_can_be_disabled_or_overridden_with_shift() {
        for (escape, modifiers) in [(r"\033[?1007l", Modifiers::NONE), ("", Modifiers::SHIFT)] {
            let directory = tempfile::tempdir().expect("private terminal workspace");
            let ctx = egui::Context::default();
            let mut terminal = shell(
                &ctx,
                directory.path(),
                &format!(
                    "stty raw -echo; printf '\\033[?1049h{escape}READY'; dd bs=1 of=input.bin 2>/dev/null"
                ),
            );
            wait_for(&mut terminal, "the terminal fixture", |terminal| {
                terminal.test_text().contains("READY")
            });
            frame(&ctx, &mut terminal, wheel(0.0, Modifiers::NONE));
            frame(&ctx, &mut terminal, wheel(64.0, modifiers));
            terminal.write(b"MARKER".to_vec());
            let input = directory.path().join("input.bin");
            wait_for(&mut terminal, "the terminal fixture", |_| {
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
            let mut terminal = shell(
                &ctx,
                directory.path(),
                &format!(
                    "stty raw -echo; printf '{enable}READY'; dd bs=1 of=input.bin 2>/dev/null"
                ),
            );
            wait_for(&mut terminal, "the terminal fixture", |terminal| {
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
            wait_for(&mut terminal, "the terminal fixture", |_| {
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
            wait_for(&mut terminal, "the terminal fixture", |_| {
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
        let mut terminal = shell(
            &ctx,
            directory.path(),
            "stty raw -echo; printf READY; dd bs=1 of=input.bin 2>/dev/null",
        );
        wait_for(&mut terminal, "the terminal fixture", |terminal| {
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
        wait_for(&mut terminal, "the terminal fixture", |_| {
            fs::read(&input).is_ok_and(|bytes| bytes.ends_with(b"MARKER"))
        });
        assert_eq!(
            fs::read(input).expect("input after outside drop"),
            b"MARKER"
        );
    }
}

mod selection {
    use std::fs;

    use alacritty_terminal::grid::{Dimensions, Scroll};
    use eframe::egui::{
        self, Event, FontId, FullOutput, Key, Modifiers, OutputCommand, PointerButton, Pos2,
        RawInput, Rect, Vec2, vec2,
    };

    use crate::ui::terminal::agent_keys::AgentKeys;
    use crate::ui::terminal::pty::Terminal;
    use crate::ui::terminal::tests::support::{shell, wait_for};
    use crate::ui::terminal::view::SELECTION_BG;
    use crate::ui::tests::support::typed;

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
        terminal.agent_keys = Some(AgentKeys::new(std::time::Duration::from_secs(1)));
        let (_, rect, step) = frame(
            &ctx,
            &mut terminal,
            RawInput {
                events: typed("j"),
                time: Some(1.0),
                ..Default::default()
            },
        );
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
        // Advancing past the jk deadline must not clear the new selection.
        frame(
            &ctx,
            &mut terminal,
            RawInput {
                time: Some(1.5),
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
}
