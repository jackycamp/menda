use super::*;
use ratatui::{Terminal, backend::TestBackend};

fn press(app: &mut App, code: KeyCode) {
    app.key(KeyEvent::new(code, KeyModifiers::NONE));
}

#[test]
fn details_overlay_keeps_board_visible_and_escape_preserves_selection() {
    let mut terminal = Terminal::new(TestBackend::new(140, 40)).expect("test terminal");
    let mut app = App::demo();
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Down);
    let selected = app.selected();
    let selection = (app.column, app.row);
    terminal
        .draw(|frame| view::render(frame, &mut app))
        .expect("board");
    let board = terminal.backend().buffer().clone();
    press(&mut app, KeyCode::Enter);
    terminal
        .draw(|frame| view::render(frame, &mut app))
        .expect("details overlay");
    let overlay = terminal.backend().buffer();
    assert_eq!(overlay[(20, 4)].symbol(), "┌");
    assert_eq!(overlay[(119, 33)].symbol(), "┘");
    assert_eq!(
        overlay[(118, 6)].symbol(),
        " ",
        "modal clears background cells"
    );
    for y in 2..36 {
        for x in 0..140 {
            if !(20..120).contains(&x) || !(4..34).contains(&y) {
                assert_eq!(
                    overlay[(x, y)],
                    board[(x, y)],
                    "board remains behind modal at {x},{y}"
                );
            }
        }
    }
    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.screen, Screen::Board));
    assert_eq!((app.column, app.row), selection);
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
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Down);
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
    press(&mut app, KeyCode::Down);
    assert_eq!(app.graph_node, Some(crate::core::workflow::Step::Implement));
    assert_eq!(app.selected(), selected);
    press(&mut app, KeyCode::Char('o'));
    assert!(matches!(app.screen, Screen::Details));
    assert_eq!(
        app.graph_node,
        Some(crate::core::workflow::Step::Implement),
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
    assert_eq!(app.graph_node, Some(crate::core::workflow::Step::Implement));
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
    assert!(matches!(app.screen, Screen::Board));
    assert_eq!(app.selected(), selected);
    press(&mut app, KeyCode::Enter);
    assert_eq!(
        app.graph_node, None,
        "reopening resets only graph selection"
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
