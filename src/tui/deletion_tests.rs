use super::*;

fn key(app: &mut App, code: KeyCode) {
    app.key(KeyEvent::new(code, KeyModifiers::NONE));
}

#[test]
fn deletion_requires_confirmation_from_board_and_started_details() {
    let mut app = App::demo();
    let count = app.source.tasks.len();
    key(&mut app, KeyCode::Char('d'));
    assert!(matches!(app.screen, Screen::Delete(_)));
    assert_eq!(app.source.tasks.len(), count);
    key(&mut app, KeyCode::Esc);
    assert!(matches!(app.screen, Screen::Map));
    assert_eq!(app.source.tasks.len(), count);
    key(&mut app, KeyCode::Delete);
    key(&mut app, KeyCode::Char('y'));
    assert_eq!(app.source.tasks.len(), count - 1);
    assert_eq!(app.selected(), None);
    key(&mut app, KeyCode::Tab);
    key(&mut app, KeyCode::Char('d'));
    assert!(matches!(app.screen, Screen::Delete(_)));
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Enter);
    assert!(matches!(app.screen, Screen::Details));
    key(&mut app, KeyCode::Char('d'));
    assert!(matches!(app.screen, Screen::Delete(_)));
    let count = app.source.tasks.len();
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.source.tasks.len(), count - 1);
}
