mod delete_dialog;
mod live;
mod source;
mod task_form;
mod view;
mod workflow_dialog;
mod workflow_view;

use std::io;

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::ipc::{Operation, ResponseBody, TodoDraft};
use crate::model::{Draft, Status};
use delete_dialog::{DeleteDialog, Target};
use live::{Live, Update};
use source::BoardCache;
use task_form::TaskForm;
use workflow_dialog::{Action as WorkflowAction, WorkflowDialog};

const COLUMNS: [&str; 3] = ["Todo", "In Progress", "Done"];

#[derive(Debug)]
enum Screen {
    Board,
    Form(TaskForm),
    Details,
    Review,
    Delete(DeleteDialog),
    Workflow(WorkflowDialog),
}

#[derive(Debug)]
struct App {
    source: BoardCache,
    live: Option<Live>,
    config: Option<crate::config::Config>,
    connected: bool,
    simulation: bool,
    histories: std::collections::HashMap<String, Vec<crate::core::models::Attempt>>,
    screen: Screen,
    column: usize,
    row: usize,
    scroll: u16,
    notice: String,
}

impl App {
    fn demo() -> Self {
        Self {
            source: BoardCache::demo(),
            live: None,
            config: None,
            connected: true,
            simulation: false,
            histories: std::collections::HashMap::new(),
            screen: Screen::Board,
            column: 0,
            row: 0,
            scroll: 0,
            notice: "In-memory fixtures. All changes are lost on exit.".into(),
        }
    }

    fn production(paths: crate::paths::AppPaths) -> Self {
        Self {
            source: BoardCache::default(),
            simulation: paths.mode == crate::core::models::ExecutionMode::Simulation,
            histories: std::collections::HashMap::new(),
            live: Some(Live::start(paths)),
            config: None,
            connected: false,
            screen: Screen::Board,
            column: 0,
            row: 0,
            scroll: 0,
            notice: "Connecting to local daemon…".into(),
        }
    }

    fn form(&self, draft: Draft, editing: Option<usize>) -> TaskForm {
        let mut form = TaskForm::new(draft, editing);
        if self.live.is_some() {
            let record = editing
                .and_then(|i| self.source.tasks.get(i))
                .and_then(|t| t.record.as_ref());
            form.record = record.map(|r| (r.id.clone(), r.revision));
            let base = record
                .and_then(|r| r.planned.as_ref())
                .map(|p| p.base_branch_choice.clone())
                .or_else(|| self.config.as_ref().map(|c| c.default_base_branch.clone()))
                .unwrap_or_else(|| "auto".into());
            form.values.push(base);
        }
        form
    }

    fn updates(&mut self) -> bool {
        let mut dirty = false;
        loop {
            let update = self
                .live
                .as_mut()
                .and_then(|live| live.updates.try_recv().ok());
            let Some(update) = update else {
                break;
            };
            dirty = true;
            match update {
                Update::Connection { connected, message } => {
                    self.connected = connected;
                    if !connected
                        && let Screen::Form(form) = &mut self.screen
                        && form.saving
                    {
                        form.error = Some(format!(
                            "Waiting for daemon reconnect; this save will retry automatically. {message}"
                        ));
                    }
                    self.notice = message;
                }
                Update::Data(ResponseBody::Config { config }) => self.config = Some(*config),
                Update::Data(body) => self.apply(body),
                Update::Result(ResponseBody::Error { code, message }) => {
                    self.notice = format!("{code}: {message}");
                    match &mut self.screen {
                        Screen::Form(form) => {
                            form.saving = false;
                            form.error = Some(self.notice.clone());
                        }
                        Screen::Workflow(dialog) => {
                            dialog.pending = false;
                            dialog.error = Some(self.notice.clone());
                        }
                        Screen::Delete(dialog) => {
                            dialog.pending = false;
                            dialog.error = Some(self.notice.clone());
                        }
                        _ => {}
                    }
                }
                Update::Result(ResponseBody::History { id, attempts }) => {
                    self.histories.insert(id, attempts);
                }
                Update::Result(body) => {
                    let deleting = matches!(body, ResponseBody::Deleted { .. });
                    let id = match &body {
                        ResponseBody::Mutation { change, .. } => Some(change.todo.id.clone()),
                        _ => None,
                    };
                    self.apply(body);
                    self.screen = Screen::Board;
                    self.column = id
                        .as_ref()
                        .and_then(|id| {
                            self.source
                                .tasks
                                .iter()
                                .find(|task| task.record.as_ref().is_some_and(|r| &r.id == id))
                        })
                        .map(|task| match task.status {
                            Status::Todo => 0,
                            Status::Completed => 2,
                            _ => 1,
                        })
                        .unwrap_or(0);
                    if let Some(id) = id {
                        self.row = self
                            .column_tasks(self.column)
                            .iter()
                            .position(|i| {
                                self.source.tasks[*i]
                                    .record
                                    .as_ref()
                                    .is_some_and(|r| r.id == id)
                            })
                            .unwrap_or(0);
                    }
                    self.notice = if deleting {
                        "Todo deleted. Repository files are unchanged."
                    } else {
                        if self.simulation {
                            "Simulation state saved in daemon."
                        } else {
                            "Saved in daemon. Todo only; no execution started."
                        }
                    }
                    .into();
                }
            }
        }
        dirty
    }

    fn apply(&mut self, body: ResponseBody) {
        let selected = self
            .selected()
            .and_then(|i| self.source.tasks[i].record.as_ref().map(|r| r.id.clone()));
        self.source.apply(body);
        if selected.as_ref().is_some_and(|id| {
            !self
                .source
                .tasks
                .iter()
                .any(|task| task.record.as_ref().is_some_and(|r| &r.id == id))
        }) && matches!(self.screen, Screen::Details | Screen::Review)
        {
            self.screen = Screen::Board;
        }
        if let Some(id) = selected
            && let Some(task) = self
                .source
                .tasks
                .iter()
                .find(|task| task.record.as_ref().is_some_and(|r| r.id == id))
        {
            self.column = match task.status {
                Status::Todo => 0,
                Status::Completed => 2,
                _ => 1,
            };
            if let Some(row) = self.column_tasks(self.column).iter().position(|i| {
                self.source.tasks[*i]
                    .record
                    .as_ref()
                    .is_some_and(|r| r.id == id)
            }) {
                self.row = row;
            }
        }
        self.row = self
            .row
            .min(self.column_tasks(self.column).len().saturating_sub(1));
    }

    fn load_history(&mut self) {
        if let Some(live) = &self.live
            && let Some(record) = self
                .selected()
                .and_then(|i| self.source.tasks[i].record.as_ref())
            && let Err(error) = live.request(Operation::GetHistory {
                id: record.id.clone(),
            })
        {
            self.notice = error.to_string();
        }
    }

    fn repository_path(value: &str) -> anyhow::Result<String> {
        anyhow::ensure!(!value.is_empty(), "Repository path is required");
        let path = if let Some(rest) = value.strip_prefix("~/") {
            std::path::PathBuf::from(
                std::env::var_os("HOME").ok_or_else(|| anyhow::anyhow!("HOME is not set"))?,
            )
            .join(rest)
        } else {
            std::path::PathBuf::from(value)
        };
        let path = if path.is_absolute() {
            path
        } else {
            std::env::current_dir()?.join(path)
        };
        path.to_str()
            .map(str::to_owned)
            .ok_or_else(|| anyhow::anyhow!("repository path must be UTF-8"))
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
        if let Screen::Workflow(dialog) = &mut self.screen {
            if key.code == KeyCode::Esc && !dialog.pending {
                self.screen = Screen::Board;
                return false;
            }
            if dialog.pending {
                return false;
            }
            let submit = match dialog.action {
                WorkflowAction::Start { .. } | WorkflowAction::Approve { .. } => {
                    key.code == KeyCode::Enter
                }
                _ => {
                    key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL)
                }
            };
            if submit {
                let operation = match &dialog.action {
                    WorkflowAction::Start { scenario } => Operation::Start {
                        id: dialog.id.clone(),
                        expected_revision: dialog.revision,
                        scenario: crate::core::workflow::Scenario::ALL[*scenario],
                    },
                    WorkflowAction::Feedback => Operation::RequestChanges {
                        id: dialog.id.clone(),
                        expected_revision: dialog.revision,
                        feedback: dialog.text.clone(),
                    },
                    WorkflowAction::Clarification => Operation::Respond {
                        id: dialog.id.clone(),
                        expected_revision: dialog.revision,
                        response: dialog.text.clone(),
                    },
                    WorkflowAction::Approve { review_token } => Operation::Approve {
                        id: dialog.id.clone(),
                        expected_revision: dialog.revision,
                        review_token: review_token.clone(),
                    },
                };
                if let Some(live) = &self.live {
                    match live.request(operation) {
                        Ok(()) => dialog.pending = true,
                        Err(error) => dialog.error = Some(error.to_string()),
                    }
                }
            } else {
                match &mut dialog.action {
                    WorkflowAction::Start { scenario } => match key.code {
                        KeyCode::Tab | KeyCode::Down => {
                            *scenario = (*scenario + 1) % crate::core::workflow::Scenario::ALL.len()
                        }
                        KeyCode::BackTab | KeyCode::Up => {
                            *scenario = (*scenario + crate::core::workflow::Scenario::ALL.len() - 1)
                                % crate::core::workflow::Scenario::ALL.len()
                        }
                        _ => {}
                    },
                    WorkflowAction::Feedback | WorkflowAction::Clarification => match key.code {
                        KeyCode::Backspace => {
                            dialog.text.pop();
                        }
                        KeyCode::Enter => dialog.text.push('\n'),
                        KeyCode::Char(c)
                            if !key
                                .modifiers
                                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                        {
                            dialog.text.push(c)
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            return false;
        }
        if let Screen::Delete(dialog) = &mut self.screen {
            match key.code {
                KeyCode::Char('q') => return true,
                KeyCode::Esc | KeyCode::Char('n') if !dialog.pending => self.screen = Screen::Board,
                KeyCode::Char('y') | KeyCode::Enter if !dialog.pending => match &dialog.target {
                    Target::Persistent { id, revision } => {
                        if let Some(live) = &self.live {
                            match live.request(Operation::DeleteTodo {
                                id: id.clone(),
                                expected_revision: *revision,
                            }) {
                                Ok(()) => {
                                    dialog.pending = true;
                                    dialog.error = None;
                                }
                                Err(error) => dialog.error = Some(error.to_string()),
                            }
                        }
                    }
                    Target::Demo(index) => match self.source.delete_demo(*index) {
                        Ok(()) => {
                            self.screen = Screen::Board;
                            self.row = self
                                .row
                                .min(self.column_tasks(self.column).len().saturating_sub(1));
                            self.notice = "Demo Todo deleted from memory.".into();
                        }
                        Err(error) => dialog.error = Some(error.into()),
                    },
                },
                _ => {}
            }
            return false;
        }
        if let Screen::Form(form) = &mut self.screen {
            if key.code == KeyCode::Esc && !form.saving {
                self.screen = Screen::Board;
            } else if key.code == KeyCode::Char('s')
                && key.modifiers.contains(KeyModifiers::CONTROL)
            {
                if form.saving {
                    return false;
                }
                if !self.connected {
                    form.error = Some(format!(
                        "Cannot save while disconnected. Your input is retained; retry Ctrl-S after reconnecting. {}",
                        self.notice
                    ));
                    return false;
                }
                if let Some(live) = &self.live {
                    let repo_path = match Self::repository_path(&form.values[0]) {
                        Ok(path) => path,
                        Err(error) => {
                            form.error = Some(error.to_string());
                            return false;
                        }
                    };
                    let operation = if form.repository_only {
                        Operation::RegisterProject {
                            repo_path: repo_path.clone(),
                        }
                    } else {
                        if let Err(error) = form.draft().validate() {
                            form.error = Some(error.into());
                            return false;
                        }
                        let draft = TodoDraft {
                            repo_path: repo_path.clone(),
                            title: form.values[1].clone(),
                            objective: form.values[2].clone(),
                            acceptance: form.values[3].clone(),
                            base_branch: form.values.get(4).filter(|s| !s.is_empty()).cloned(),
                        };
                        if let Some((id, revision)) = &form.record {
                            Operation::UpdateTodo {
                                id: id.clone(),
                                expected_revision: *revision,
                                draft,
                            }
                        } else {
                            Operation::CreateTodo { draft }
                        }
                    };
                    match live.request(operation) {
                        Ok(()) => {
                            form.saving = true;
                            form.error = Some("Saving through daemon…".into());
                        }
                        Err(error) => form.error = Some(error.to_string()),
                    }
                    return false;
                }
                match self.source.save_demo(form.draft(), form.editing) {
                    Ok(index) => {
                        self.column = 0;
                        self.row = self
                            .column_tasks(0)
                            .iter()
                            .position(|i| *i == index)
                            .unwrap_or(0);
                        self.screen = Screen::Board;
                        self.notice = "Saved demo Todo in memory. No execution was started.".into();
                    }
                    Err(message) => form.error = Some(message.into()),
                }
            } else if !form.saving {
                form.input(key);
            }
            return false;
        }
        if key.code == KeyCode::Char('q') {
            return true;
        }
        match (&self.screen, key.code) {
            (
                Screen::Board | Screen::Details | Screen::Review,
                KeyCode::Char('s') | KeyCode::Char('a') | KeyCode::Char('f'),
            ) => {
                if !self.simulation {
                    self.notice="Real execution is not implemented. Use --simulate --data-dir with an isolated directory.".into();
                    return false;
                }
                if let Some(record) = self
                    .selected()
                    .and_then(|i| self.source.tasks[i].record.as_ref())
                {
                    let action = match key.code {
                        KeyCode::Char('s') if record.workflow.is_none() => {
                            Some(WorkflowAction::Start { scenario: 0 })
                        }
                        KeyCode::Char('s')
                            if record.status == crate::ipc::protocol::TodoStatus::Blocked =>
                        {
                            if let Some(live) = &self.live
                                && let Err(error) = live.request(Operation::Resume {
                                    id: record.id.clone(),
                                    expected_revision: record.revision,
                                })
                            {
                                self.notice = error.to_string();
                            }
                            None
                        }
                        KeyCode::Char('a') => {
                            record.workflow.as_ref().and_then(|wf| match &wf.phase {
                                crate::core::workflow::Phase::NeedsReview { review_token } => {
                                    Some(WorkflowAction::Approve {
                                        review_token: review_token.clone(),
                                    })
                                }
                                _ => None,
                            })
                        }
                        KeyCode::Char('f')
                            if record.status == crate::ipc::protocol::TodoStatus::NeedsReview =>
                        {
                            Some(WorkflowAction::Feedback)
                        }
                        KeyCode::Char('f')
                            if record.status == crate::ipc::protocol::TodoStatus::Blocked =>
                        {
                            Some(WorkflowAction::Clarification)
                        }
                        _ => None,
                    };
                    if let Some(action) = action {
                        self.screen = Screen::Workflow(WorkflowDialog {
                            id: record.id.clone(),
                            revision: record.revision,
                            title: record.title.clone(),
                            action,
                            text: String::new(),
                            pending: false,
                            error: None,
                        });
                    }
                }
            }
            (Screen::Details | Screen::Review, KeyCode::Char('h')) => self.load_history(),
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
                let mut draft = Draft::default();
                if self.live.is_some() {
                    draft.repo = self
                        .source
                        .projects
                        .last()
                        .map(|p| p.repo_path.clone())
                        .unwrap_or_default();
                }
                self.screen = Screen::Form(self.form(draft, None));
            }
            (Screen::Board, KeyCode::Char('p')) if self.live.is_some() => {
                let mut form = TaskForm::new(Draft::default(), None);
                form.repository_only = true;
                form.values.truncate(1);
                self.screen = Screen::Form(form);
            }
            (Screen::Board | Screen::Details, KeyCode::Char('d') | KeyCode::Delete) => {
                if let Some(index) = self.selected() {
                    let task = &self.source.tasks[index];
                    if task.status != Status::Todo
                        || task.step.is_some()
                        || !task.history.is_empty()
                    {
                        self.notice = "Only unstarted Todo tasks can be deleted.".into();
                    } else {
                        let target = task
                            .record
                            .as_ref()
                            .map(|r| Target::Persistent {
                                id: r.id.clone(),
                                revision: r.revision,
                            })
                            .unwrap_or(Target::Demo(index));
                        self.screen = Screen::Delete(DeleteDialog {
                            title: task.draft.title.clone(),
                            target,
                            pending: false,
                            error: None,
                        });
                    }
                }
            }
            (_, KeyCode::Char('e')) => {
                if let Some(index) = self.selected() {
                    if self.source.tasks[index].status == Status::Todo {
                        self.screen = Screen::Form(
                            self.form(self.source.tasks[index].draft.clone(), Some(index)),
                        );
                    } else {
                        self.notice = "Only Todo tasks can be edited. Execution controls are not implemented.".into();
                    }
                }
            }
            (Screen::Board, KeyCode::Enter) if self.selected().is_some() => {
                self.screen = Screen::Details;
                self.scroll = 0;
                self.load_history();
            }
            (_, KeyCode::Char('r'))
                if self
                    .selected()
                    .is_some_and(|i| self.source.tasks[i].status == Status::NeedsReview) =>
            {
                self.screen = Screen::Review;
                self.scroll = 0;
                self.load_history();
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
    run(App::demo())
}
pub(crate) fn run_live(paths: crate::paths::AppPaths) -> io::Result<()> {
    run(App::production(paths))
}

fn run(mut app: App) -> io::Result<()> {
    ratatui::run(|terminal| {
        let mut dirty = true;
        loop {
            dirty |= app.updates();
            if dirty {
                terminal.draw(|frame| view::render(frame, &mut app))?;
                dirty = false;
            }
            if event::poll(std::time::Duration::from_millis(50))? {
                match event::read()? {
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        if app.key(key) {
                            return Ok(());
                        }
                        dirty = true;
                    }
                    Event::Resize(_, _) => dirty = true,
                    _ => {}
                }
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
        assert!(matches!(app.screen, Screen::Board));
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
        let mut source = BoardCache::demo();
        let mut draft = source.tasks[0].draft.clone();
        draft.title = " \t ".into();
        assert!(source.save_demo(draft, None).is_err());
        let draft = source.tasks[0].draft.clone();
        assert!(source.save_demo(draft, Some(2)).is_err());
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

#[cfg(test)]
mod deletion_tests {
    use super::*;

    fn key(app: &mut App, code: KeyCode) {
        app.key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn deletion_needs_confirmation_and_only_unstarted_todos_are_eligible() {
        let mut app = App::demo();
        let count = app.source.tasks.len();
        key(&mut app, KeyCode::Char('d'));
        assert!(matches!(app.screen, Screen::Delete(_)));
        assert_eq!(app.source.tasks.len(), count);
        key(&mut app, KeyCode::Esc);
        assert!(matches!(app.screen, Screen::Board));
        assert_eq!(app.source.tasks.len(), count);
        key(&mut app, KeyCode::Delete);
        key(&mut app, KeyCode::Char('y'));
        assert_eq!(app.source.tasks.len(), count - 1);
        assert_eq!(app.selected(), None);
        key(&mut app, KeyCode::Right);
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Char('d'));
        assert!(matches!(app.screen, Screen::Board));
        assert!(app.notice.contains("unstarted"));
    }
}
