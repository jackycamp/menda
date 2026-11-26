use super::*;
use ratatui::{Terminal, backend::TestBackend};

fn press(app: &mut App, code: KeyCode) {
    app.key(KeyEvent::new(code, KeyModifiers::NONE));
}

#[test]
fn details_overlay_keeps_board_visible_and_escape_preserves_selection() {
    let mut terminal = Terminal::new(TestBackend::new(140, 40)).expect("test terminal");
    let mut app = App::demo();
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Tab);
    let selected = app.selected();
    let selection = app.spatial.selection.clone();
    terminal
        .draw(|frame| view::render(frame, &mut app))
        .expect("board");
    let board = terminal.backend().buffer().clone();
    press(&mut app, KeyCode::Enter);
    terminal
        .draw(|frame| view::render(frame, &mut app))
        .expect("details overlay");
    let overlay = terminal.backend().buffer();
    assert_eq!(overlay[(20, 7)].symbol(), "┌");
    assert_eq!(overlay[(119, 32)].symbol(), "┘");
    assert_eq!(
        overlay[(118, 9)].symbol(),
        " ",
        "modal clears background cells"
    );
    for y in 2..36 {
        for x in 0..140 {
            if !(20..120).contains(&x) || !(7..33).contains(&y) {
                assert_eq!(
                    overlay[(x, y)].symbol(),
                    board[(x, y)].symbol(),
                    "board remains behind modal at {x},{y}"
                );
                assert!(
                    overlay[(x, y)]
                        .modifier
                        .contains(ratatui::style::Modifier::DIM),
                    "background board must be dim at {x},{y}"
                );
            }
        }
    }
    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.screen, Screen::Map));
    assert_eq!(app.spatial.selection, selection);
    assert_eq!(app.selected(), selected);
    terminal
        .draw(|frame| view::render(frame, &mut app))
        .expect("dismissed board");
    assert_eq!(terminal.backend().buffer(), &board);
}

#[test]
fn graph_navigation_preserves_board_selection_and_results_during_resize() {
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
    let mut app = App::demo();
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Tab);
    let selected = app.selected();
    press(&mut app, KeyCode::Enter);
    terminal
        .draw(|frame| view::render(frame, &mut app))
        .expect("graph modal");
    let text = buffer_text(&terminal);
    for label in [
        "Add greeting function",
        "Running",
        "Plan",
        "Implement",
        "Open",
        "Results:",
        "PR: —",
        "Branch: —",
    ] {
        assert!(text.contains(label), "graph modal must show {label}");
    }
    for removed in [
        "Current pass",
        "Execution history",
        "Logs /",
        "Objective",
        "stdout",
    ] {
        assert!(!text.contains(removed), "graph modal must omit {removed}");
    }
    press(&mut app, KeyCode::Right);
    assert_eq!(
        app.graph_node,
        Some(task_graph::NodeKey::Role(
            crate::core::workflow::Step::Implement
        ))
    );
    assert_eq!(app.selected(), selected);
    press(&mut app, KeyCode::Char('o'));
    assert!(matches!(app.screen, Screen::Details));
    assert_eq!(
        app.graph_node,
        Some(task_graph::NodeKey::Role(
            crate::core::workflow::Step::Implement
        )),
        "disabled Open must not change selection or launch work"
    );
    for code in [
        KeyCode::Char('['),
        KeyCode::Char(']'),
        KeyCode::Char('/'),
        KeyCode::PageDown,
    ] {
        press(&mut app, code);
    }
    assert_eq!(
        app.graph_node,
        Some(task_graph::NodeKey::Role(
            crate::core::workflow::Step::Implement
        ))
    );
    for (width, height) in [(40, 15), (20, 14), (12, 5), (140, 40)] {
        terminal.backend_mut().resize(width, height);
        terminal.autoresize().expect("resize");
        terminal
            .draw(|frame| view::render(frame, &mut app))
            .expect("resized graph");
        if width >= 20 {
            let text = buffer_text(&terminal);
            for label in ["Results:", "PR: —", "Branch: —", "Open", "Esc"] {
                assert!(text.contains(label), "{width}x{height} must retain {label}");
            }
        }
    }
    assert!(buffer_text(&terminal).contains("Results:"));
    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.screen, Screen::Map));
    assert_eq!(app.selected(), selected);
    press(&mut app, KeyCode::Enter);
    assert_eq!(
        app.graph_node,
        Some(task_graph::NodeKey::Role(
            crate::core::workflow::Step::Implement
        )),
        "reopening keeps the inspected graph node"
    );
}

fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
    terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

#[test]
fn task_graph_uses_the_expected_spatial_layout_in_actual_terminal_frames() {
    for (width, height) in [(110, 38), (140, 40), (80, 24)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        let mut app = App::demo();
        app.spatial.selection = Some(app.source.tasks[6].key().to_owned());
        press(&mut app, KeyCode::Enter);
        terminal
            .draw(|frame| view::render(frame, &mut app))
            .expect("task graph");
        let buffer = terminal.backend().buffer();
        let position = |label: &str| {
            (0..height)
                .find_map(|y| {
                    let row: String = (0..width).map(|x| buffer[(x, y)].symbol()).collect();
                    row.find(label)
                        .map(|index| (row[..index].chars().count(), usize::from(y)))
                })
                .unwrap_or_else(|| panic!("{width}x{height} must show the complete {label} label"))
        };
        let (plan, implementation, review, assessment) = (
            position("Plan"),
            position("Implement"),
            position("Review"),
            position("Assess findings"),
        );
        assert_eq!(plan.1, implementation.1);
        assert!(implementation.0 > plan.0);
        if width == 80 {
            assert_eq!(review.0, implementation.0);
            assert_eq!(assessment.0, plan.0);
            assert_eq!(review.1, assessment.1);
            assert!(review.1 > plan.1);
        } else {
            assert_eq!(review.1, plan.1);
            assert_eq!(assessment.0, review.0);
            assert!(assessment.1 > review.1);
        }
        for (x, y) in [plan, implementation, review, assessment] {
            assert_eq!(
                buffer[((x - 2) as u16, (y - 1) as u16)].symbol(),
                "┌",
                "each label must sit inside a real box"
            );
        }
        press(&mut app, KeyCode::Right);
        assert_eq!(
            app.graph_node,
            Some(task_graph::NodeKey::Role(
                crate::core::workflow::Step::Implement
            ))
        );
        press(
            &mut app,
            if width == 80 {
                KeyCode::Down
            } else {
                KeyCode::Right
            },
        );
        assert_eq!(
            app.graph_node,
            Some(task_graph::NodeKey::Role(
                crate::core::workflow::Step::Review
            ))
        );
    }
}
