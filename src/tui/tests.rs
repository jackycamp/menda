use super::*;
use ratatui::{Terminal, backend::TestBackend};

fn press(app: &mut App, code: KeyCode) {
    app.key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn save(app: &mut App) {
    app.key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
}

fn type_text(app: &mut App, text: &str) {
    for character in text.chars() {
        press(app, KeyCode::Char(character));
    }
}

#[test]
fn disconnected_save_keeps_the_form_editable_and_can_be_retried() {
    let mut app = App::demo();
    let initial_count = app.source.tasks.len();
    press(&mut app, KeyCode::Char('n'));
    for value in ["/demo/repository", "Title", "Objective"] {
        type_text(&mut app, value);
        press(&mut app, KeyCode::Tab);
    }
    app.connected = false;
    app.notice = "Restart the existing daemon.".into();
    save(&mut app);
    assert!(matches!(&app.screen, Screen::Form(form)
            if !form.saving && form.values[1] == "Title"
                && form.error.as_deref().is_some_and(|e| e.contains("Cannot save while disconnected"))));
    assert_eq!(app.source.tasks.len(), initial_count);
    type_text(&mut app, "Still editable");
    app.connected = true;
    save(&mut app);
    assert!(matches!(app.screen, Screen::Map));
    assert_eq!(app.source.tasks.len(), initial_count + 1);
    assert_eq!(
        app.source.tasks[app.selected().expect("saved task")]
            .draft
            .acceptance,
        "Still editable"
    );
}

#[test]
fn form_requires_repo_title_and_objective_before_saving() {
    let mut app = App::demo();
    let initial_count = app.source.tasks.len();
    press(&mut app, KeyCode::Char('n'));
    for value in ["/demo/repository", "Title", "Objective"] {
        save(&mut app);
        assert!(matches!(&app.screen, Screen::Form(form) if form.error.is_some()));
        assert_eq!(app.source.tasks.len(), initial_count);
        type_text(&mut app, value);
        press(&mut app, KeyCode::Tab);
    }
    save(&mut app);
    assert!(matches!(app.screen, Screen::Map));
    let task = &app.source.tasks[app.selected().expect("saved task is selected")];
    assert_eq!(task.status, Status::Todo);
    assert_eq!(task.draft.objective, "Objective");
    assert_eq!(task.draft.repo, "/demo/repository");
    assert!(task.history.is_empty());
    assert_eq!(task.step, None);
}

#[test]
fn edit_preserves_optional_notes_and_discard_leaves_saved_task_unchanged() {
    let mut app = App::demo();
    let original = app.source.tasks[0].draft.clone();
    press(&mut app, KeyCode::Char('e'));
    press(&mut app, KeyCode::Tab);
    type_text(&mut app, " edited 🦀");
    save(&mut app);
    assert_eq!(
        app.source.tasks[0].draft.title,
        format!("{} edited 🦀", original.title)
    );
    assert_eq!(app.source.tasks[0].draft.acceptance, original.acceptance);
    let saved = app.source.tasks[0].draft.clone();
    press(&mut app, KeyCode::Char('e'));
    type_text(&mut app, "discarded");
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.source.tasks[0].draft, saved);
}

#[test]
fn navigation_opens_running_details_and_read_only_review() {
    let mut app = App::demo();
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Enter);
    assert!(matches!(app.screen, Screen::Details));
    press(&mut app, KeyCode::Char('e'));
    assert!(matches!(app.screen, Screen::Details));
    press(&mut app, KeyCode::Esc);
    for _ in 0..2 {
        press(&mut app, KeyCode::Tab);
    }
    press(&mut app, KeyCode::Char('r'));
    assert!(matches!(app.screen, Screen::Review));
    assert_eq!(
        app.source.tasks[app.selected().expect("review selected")].status,
        Status::NeedsReview
    );
}

#[test]
fn empty_board_and_boundaries_have_no_phantom_selection() {
    let mut app = App::demo();
    app.source.tasks.clear();
    for code in [
        KeyCode::Up,
        KeyCode::Down,
        KeyCode::Enter,
        KeyCode::Char('e'),
        KeyCode::Char('r'),
    ] {
        press(&mut app, code);
    }
    assert_eq!(app.selected(), None);
    assert!(matches!(app.screen, Screen::Map));
    press(&mut app, KeyCode::Char('n'));
    assert!(matches!(app.screen, Screen::Form(_)));
}

#[test]
fn whitespace_is_invalid_and_running_task_cannot_be_overwritten() {
    let mut source = TaskCache::demo();
    let mut draft = source.tasks[0].draft.clone();
    draft.title = " \t ".into();
    assert!(source.save_demo(draft, None).is_err());
    let draft = source.tasks[0].draft.clone();
    assert!(source.save_demo(draft, Some(2)).is_err());
    assert_eq!(source.tasks[2].status, Status::Running);
}

#[test]
fn map_tab_navigation_keeps_all_task_states_selectable() {
    let mut app = App::demo();
    let mut visited = Vec::new();
    for _ in 0..app.source.tasks.len() {
        visited.push(app.source.tasks[app.selected().expect("selected task")].status);
        press(&mut app, KeyCode::Tab);
    }
    assert_eq!(
        visited,
        vec![
            Status::Todo,
            Status::Queued,
            Status::Running,
            Status::Paused,
            Status::NeedsReview,
            Status::Blocked,
            Status::Completed
        ]
    );
    assert_eq!(app.selected(), Some(0));
}

#[test]
fn board_is_compact_and_modal_shows_all_fields_together() {
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
    let mut app = App::demo();
    terminal
        .draw(|frame| view::render(frame, &mut app))
        .expect("board");
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    for label in ["Surveyor", "MINIMAP", "SELECTED TASK"] {
        assert!(text.contains(label), "map must show {label}");
    }
    assert!(
        !text.contains("In Progress ("),
        "the board must not remain in the map"
    );
    press(&mut app, KeyCode::Char('n'));
    for _ in 0..4 {
        terminal
            .draw(|frame| view::render(frame, &mut app))
            .expect("modal");
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        for label in [
            "Demo | New Todo",
            "Repository path *",
            "Title *",
            "Objective *",
            "Acceptance criteria",
            "Ctrl-S: save",
        ] {
            assert!(
                text.contains(label),
                "modal should show {label} at every focus position"
            );
        }
        assert!(!text.contains("Constraints"));
        press(&mut app, KeyCode::Tab);
    }
}

#[test]
fn screens_render_at_narrow_sizes_and_large_inputs_without_panicking() {
    for (width, height) in [(0, 0), (12, 5), (20, 10), (40, 15), (80, 24), (180, 40)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
        let mut app = App::demo();
        for index in 0..app.source.tasks.len() {
            app.spatial.selection = Some(app.source.tasks[index].key().to_owned());
            for screen in [Screen::Map, Screen::Details, Screen::Review] {
                app.screen = screen;
                terminal
                    .draw(|frame| view::render(frame, &mut app))
                    .expect("render fixture");
            }
        }
        let mut form = TaskForm::new(Draft::default(), None);
        form.values[0] = "🦀 long input\n".repeat(200);
        app.screen = Screen::Form(form);
        terminal
            .draw(|frame| view::render(frame, &mut app))
            .expect("render large form");
        app.screen = Screen::Map;
        app.source.tasks.clear();
        terminal
            .draw(|frame| view::render(frame, &mut app))
            .expect("render empty board");
    }
}

#[test]
fn map_focus_survives_empty_space_and_never_falls_back_to_another_deleted_task() {
    let mut app = App::demo();
    press(&mut app, KeyCode::Tab);
    let selected = app.spatial.selection.clone().expect("task focus");
    app.spatial.camera.x = -10_000.0;
    press(&mut app, KeyCode::Char('h'));
    assert!(
        app.selected().is_none(),
        "empty space has no actionable task"
    );
    press(&mut app, KeyCode::Home);
    assert_eq!(app.spatial.selection.as_deref(), Some(selected.as_str()));
    app.source.tasks.retain(|task| task.key() != selected);
    app.spatial.reconcile(&app.source);
    press(&mut app, KeyCode::Home);
    assert!(
        app.selected().is_none(),
        "deleted identity cannot select a neighbour"
    );
    press(&mut app, KeyCode::Enter);
    assert!(matches!(app.screen, Screen::Map));
}

#[test]
fn demo_map_moves_are_tentative_until_placed_and_do_not_change_task_lifecycle() {
    let mut app = App::demo();
    let mut terminal = Terminal::new(TestBackend::new(110, 38)).expect("terminal");
    terminal
        .draw(|frame| view::render(frame, &mut app))
        .expect("seed demo positions");
    press(&mut app, KeyCode::Tab);
    let key = app.spatial.selection.clone().expect("task");
    let before = app.source.tasks[app.selected().expect("selected")].status;
    let positions = app.source.placements.clone();
    press(&mut app, KeyCode::Char('g'));
    press(&mut app, KeyCode::Right);
    assert_eq!(app.source.placements, positions, "preview remains local");
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.source.placements, positions, "cancel has no write");
    press(&mut app, KeyCode::Char('g'));
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Char('g'));
    let old = positions
        .iter()
        .find(|p| p.target == crate::core::layout::Target::Task { id: key.clone() })
        .expect("initial");
    let new = app
        .source
        .placements
        .iter()
        .find(|p| p.target == old.target)
        .expect("moved");
    assert_eq!(
        (new.x, new.y, new.revision),
        (old.x + 5, old.y, old.revision + 1)
    );
    assert_eq!(
        app.source.tasks[app.selected().expect("same identity")].status,
        before
    );
}
