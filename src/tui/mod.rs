mod task_form;
mod view;

use std::io;

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::demo::DemoSource;
use crate::model::{Draft, Status};
use task_form::TaskForm;

const COLUMNS: [&str; 3] = ["Todo", "In Progress", "Done"];

#[derive(Debug)]
enum Screen {
    Board,
    Form(TaskForm),
    Details,
    Review,
}

#[derive(Debug)]
struct App {
    source: DemoSource,
    screen: Screen,
    column: usize,
    row: usize,
    scroll: u16,
    notice: &'static str,
}

impl App {
    fn demo() -> Self {
        Self {
            source: DemoSource::fixtures(),
            screen: Screen::Board,
            column: 0,
            row: 0,
            scroll: 0,
            notice: "In-memory fixtures. All changes are lost on exit.",
        }
    }

    fn column_tasks(&self, column: usize) -> Vec<usize> {
        self.source
            .tasks
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                (match t.status {
                    Status::Todo => 0,
                    Status::Completed => 2,
                    _ => 1,
                } == column)
                    .then_some(i)
            })
            .collect()
    }

    fn selected(&self) -> Option<usize> {
        self.column_tasks(self.column).get(self.row).copied()
    }

    /// Returns true only when the user requests exit.
    fn key(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return true;
        }
        if let Screen::Form(form) = &mut self.screen {
            if key.code == KeyCode::Esc {
                self.screen = Screen::Board;
            } else if key.code == KeyCode::Char('s')
                && key.modifiers.contains(KeyModifiers::CONTROL)
            {
                match self.source.save(form.draft(), form.editing) {
                    Ok(index) => {
                        self.column = 0;
                        self.row = self
                            .column_tasks(0)
                            .iter()
                            .position(|i| *i == index)
                            .unwrap_or(0);
                        self.screen = Screen::Board;
                        self.notice = "Saved demo Todo in memory. No execution was started.";
                    }
                    Err(message) => form.error = Some(message),
                }
            } else {
                form.input(key);
            }
            return false;
        }
        if key.code == KeyCode::Char('q') {
            return true;
        }
        match (&self.screen, key.code) {
            (Screen::Board, KeyCode::Left | KeyCode::Char('h')) => {
                self.column = self.column.saturating_sub(1);
                self.row = 0;
            }
            (Screen::Board, KeyCode::Right | KeyCode::Char('l') | KeyCode::Tab) => {
                self.column = (self.column + 1).min(COLUMNS.len() - 1);
                self.row = 0;
            }
            (Screen::Board, KeyCode::Down | KeyCode::Char('j')) => {
                self.row =
                    (self.row + 1).min(self.column_tasks(self.column).len().saturating_sub(1));
            }
            (Screen::Board, KeyCode::Up | KeyCode::Char('k')) => {
                self.row = self.row.saturating_sub(1)
            }
            (Screen::Board, KeyCode::Char('n')) => {
                self.screen = Screen::Form(TaskForm::new(Draft::default(), None));
            }
            (_, KeyCode::Char('e')) => {
                if let Some(index) = self.selected() {
                    if self.source.tasks[index].status == Status::Todo {
                        self.screen = Screen::Form(TaskForm::new(
                            self.source.tasks[index].draft.clone(),
                            Some(index),
                        ));
                    } else {
                        self.notice = "Only Todo tasks can be edited. Execution controls are not implemented.";
                    }
                }
            }
            (Screen::Board, KeyCode::Enter) if self.selected().is_some() => {
                self.screen = Screen::Details;
                self.scroll = 0;
            }
            (_, KeyCode::Char('r'))
                if self
                    .selected()
                    .is_some_and(|i| self.source.tasks[i].status == Status::NeedsReview) =>
            {
                self.screen = Screen::Review;
                self.scroll = 0;
            }
            (Screen::Details | Screen::Review, KeyCode::Esc) => {
                self.screen = Screen::Board;
                self.scroll = 0;
            }
            (Screen::Details | Screen::Review, KeyCode::Down | KeyCode::Char('j')) => {
                self.scroll = self.scroll.saturating_add(1)
            }
            (Screen::Details | Screen::Review, KeyCode::Up | KeyCode::Char('k')) => {
                self.scroll = self.scroll.saturating_sub(1)
            }
            (Screen::Details | Screen::Review, KeyCode::PageDown) => {
                self.scroll = self.scroll.saturating_add(10)
            }
            (Screen::Details | Screen::Review, KeyCode::PageUp) => {
                self.scroll = self.scroll.saturating_sub(10)
            }
            (Screen::Details | Screen::Review, KeyCode::Home) => self.scroll = 0,
            _ => {}
        }
        false
    }
}

pub(crate) fn run_demo() -> io::Result<()> {
    // Ratatui restores raw mode, cursor, and alternate screen on return and panic.
    ratatui::run(|terminal| {
        let mut app = App::demo();
        loop {
            terminal.draw(|frame| view::render(frame, &mut app))?;
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press && app.key(key) => {
                    return Ok(());
                }
                Event::Resize(_, _) => {}
                _ => {}
            }
        }
    })
}

#[cfg(test)]
mod tests {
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
        assert!(matches!(app.screen, Screen::Board));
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
        press(&mut app, KeyCode::Right);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.screen, Screen::Details));
        press(&mut app, KeyCode::Char('e'));
        assert!(matches!(app.screen, Screen::Details));
        press(&mut app, KeyCode::Esc);
        for _ in 0..2 {
            press(&mut app, KeyCode::Down);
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
        assert!(matches!(app.screen, Screen::Board));
        press(&mut app, KeyCode::Char('n'));
        assert!(matches!(app.screen, Screen::Form(_)));
    }

    #[test]
    fn whitespace_is_invalid_and_running_task_cannot_be_overwritten() {
        let mut source = DemoSource::fixtures();
        let mut draft = source.tasks[0].draft.clone();
        draft.title = " \t ".into();
        assert!(source.save(draft, None).is_err());
        let draft = source.tasks[0].draft.clone();
        assert!(source.save(draft, Some(2)).is_err());
        assert_eq!(source.tasks[2].status, Status::Running);
    }

    #[test]
    fn grouped_board_keeps_all_active_states_selectable() {
        let mut app = App::demo();
        assert_eq!(app.column_tasks(0), vec![0]);
        assert_eq!(app.column_tasks(2), vec![6]);
        press(&mut app, KeyCode::Right);
        let mut visited = Vec::new();
        for _ in 0..5 {
            visited.push(app.source.tasks[app.selected().expect("active task")].status);
            press(&mut app, KeyCode::Down);
        }
        assert_eq!(
            visited,
            vec![
                Status::Queued,
                Status::Running,
                Status::Paused,
                Status::NeedsReview,
                Status::Blocked
            ]
        );
        assert_eq!(app.row, 4, "down stops at the final grouped task");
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
        for label in [
            "Todo (1)",
            "In Progress (5)",
            "Done (1)",
            "Repo: /demo/menda",
            "Status: Todo",
            "Time:",
        ] {
            assert!(text.contains(label), "board should show {label}");
        }
        for label in ["Agent:", "Activity:", "Attention:", "Step:"] {
            assert!(!text.contains(label), "card should omit {label}");
        }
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
            let mut terminal =
                Terminal::new(TestBackend::new(width, height)).expect("test terminal");
            let mut app = App::demo();
            for column in 0..COLUMNS.len() {
                app.column = column;
                for screen in [Screen::Board, Screen::Details, Screen::Review] {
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
            app.screen = Screen::Board;
            app.source.tasks.clear();
            terminal
                .draw(|frame| view::render(frame, &mut app))
                .expect("render empty board");
        }
    }
}
