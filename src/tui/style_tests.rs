use super::*;
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer, style::Color};

fn render(app: &mut App, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    terminal
        .draw(|frame| view::render(frame, app))
        .expect("render screen");
    terminal.backend().buffer().clone()
}
fn assert_terminal_colors(app: &mut App, width: u16, height: u16) {
    let buffer = render(app, width, height);
    for (index, cell) in buffer.content.iter().enumerate() {
        assert_eq!(
            (cell.fg, cell.bg),
            (Color::Reset, Color::Reset),
            "screen {:?} cell {},{} must use terminal-default colors",
            app.screen,
            index % usize::from(width),
            index / usize::from(width)
        );
    }
}
#[test]
fn all_tui_states_use_terminal_default_colors() {
    for (width, height) in [(80, 24), (110, 38), (140, 40)] {
        let mut app = App::demo();
        for index in 0..app.source.tasks.len() {
            app.spatial
                .focus(&app.source, app.source.tasks[index].key());
            for screen in [Screen::Map, Screen::Details, Screen::Review] {
                app.screen = screen;
                assert_terminal_colors(&mut app, width, height);
            }
        }
        for repository_only in [false, true] {
            let mut form = TaskForm::new(Draft::default(), None);
            form.repository_only = repository_only;
            if repository_only {
                form.values.truncate(1);
            }
            app.screen = Screen::Form(form);
            assert_terminal_colors(&mut app, width, height);
        }
        app.screen = Screen::Delete(DeleteDialog {
            title: "Delete this task".into(),
            target: Target::Demo(0),
            pending: false,
            error: Some("Retained task error".into()),
        });
        assert_terminal_colors(&mut app, width, height);
        for action in [
            WorkflowAction::Start { scenario: 0 },
            WorkflowAction::CheckoutStart(Default::default()),
            WorkflowAction::FixtureStart { scenario: 0 },
            WorkflowAction::CancelExec,
            WorkflowAction::ApproveSnapshot {
                snapshot_id: "saved-snapshot".into(),
            },
            WorkflowAction::NativeFeedback,
        ] {
            app.screen = Screen::Workflow(WorkflowDialog {
                id: "task".into(),
                revision: 1,
                title: "Task action".into(),
                action,
                text: "Feedback".into(),
                pending: false,
                error: None,
            });
            assert_terminal_colors(&mut app, width, height);
        }
    }
}
#[test]
fn map_has_no_decorative_dots_and_preserves_content_punctuation() {
    let mut app = App::demo();
    let buffer = render(&mut app, 110, 38);
    assert!(
        buffer.content.iter().all(|cell| cell.symbol() != "·"),
        "empty map background has no grid dots"
    );
    app.source.tasks[0].draft.title = "Notes · punctuation".into();
    app.spatial.focus(&app.source, app.source.tasks[0].key());
    app.spatial.camera.zoom = 8;
    let buffer = render(&mut app, 110, 38);
    assert!(
        buffer.content.iter().any(|cell| cell.symbol() == "·"),
        "actual task punctuation remains visible"
    );
}

#[test]
fn selected_task_context_and_blocked_reason_stay_in_existing_chrome() {
    let mut app = App::demo();
    let blocked = app
        .source
        .tasks
        .iter()
        .find(|task| task.status == Status::Blocked)
        .expect("blocked fixture");
    let key = blocked.key().to_owned();
    let title = blocked.draft.title.clone();
    let reason = super::task_graph::blocked_reason(blocked)
        .expect("blocked question")
        .to_owned();
    app.spatial.focus(&app.source, &key);
    let buffer = render(&mut app, 110, 38);
    let context: String = (0..110).map(|x| buffer[(x, 1)].symbol()).collect();
    for text in ["SELECTED TASK", title.as_str(), "Blocked", reason.as_str()] {
        assert!(context.contains(text), "header must retain {text}");
    }
    app.screen = Screen::Details;
    let buffer = render(&mut app, 110, 38);
    let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
    assert!(
        text.contains(reason.as_str()),
        "full blocked question remains available through details"
    );
}
