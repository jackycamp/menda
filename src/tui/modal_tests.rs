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
fn details_scroll_is_clamped_to_the_modal_after_resizing() {
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
    let mut app = App::demo();
    let index = app.selected().expect("selected task");
    app.source.tasks[index].draft.objective =
        (0..80).map(|n| format!("Objective line {n}\n")).collect();
    press(&mut app, KeyCode::Enter);
    for _ in 0..200 {
        press(&mut app, KeyCode::PageDown);
    }
    terminal
        .draw(|frame| view::render(frame, &mut app))
        .expect("scrolled modal");
    let footer: String = (20..24)
        .flat_map(|y| (0..80).map(move |x| (x, y)))
        .map(|position| terminal.backend().buffer()[position].symbol())
        .collect();
    assert!(footer.contains("Up/Down/PgUp/PgDn: scroll"));
    assert!(
        footer.contains("Esc: board"),
        "modal must leave dismissal controls visible"
    );
    let narrow_scroll = app.scroll;
    assert!(narrow_scroll > 0 && narrow_scroll < u16::MAX);
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(
        text.contains("confirm managed"),
        "last content line remains reachable"
    );
    terminal.backend_mut().resize(140, 40);
    terminal.autoresize().expect("larger terminal");
    terminal
        .draw(|frame| view::render(frame, &mut app))
        .expect("resized modal");
    assert!(
        app.scroll < narrow_scroll,
        "larger modal clamps the previous bottom offset"
    );
    press(&mut app, KeyCode::Home);
    assert_eq!(app.scroll, 0);
    terminal.backend_mut().resize(20, 14);
    terminal.autoresize().expect("narrow terminal");
    terminal
        .draw(|frame| view::render(frame, &mut app))
        .expect("narrow modal");
    let buffer = terminal.backend().buffer();
    assert_eq!(buffer[(2, 3)].symbol(), "┌");
    assert_eq!(buffer[(17, 8)].symbol(), "┘");
    terminal.backend_mut().resize(12, 5);
    terminal.autoresize().expect("tiny terminal");
    terminal
        .draw(|frame| view::render(frame, &mut app))
        .expect("tiny fallback");
    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.screen, Screen::Board));
    assert_eq!(app.scroll, 0);
}
