mod checkout_view;
mod delete_dialog;
mod exec_view;
mod kitty_grid;
mod live;
mod snapshot_view;
mod source;
mod spatial;
mod style;
mod task_form;
mod task_graph;
mod view;
mod workflow_controls;
mod workflow_dialog;
mod workflow_view;

use std::io;

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::ipc::{Operation, ResponseBody, TodoDraft};
use crate::model::{Draft, Status};
use delete_dialog::{DeleteDialog, Target};
use live::{Live, Update};
use source::TaskCache;
use task_form::TaskForm;
use workflow_dialog::{Action as WorkflowAction, WorkflowDialog};

#[derive(Debug)]
enum Screen {
    Map,
    Form(TaskForm),
    Details,
    Review,
    Delete(DeleteDialog),
    Workflow(WorkflowDialog),
}

#[derive(Debug)]
struct App {
    source: TaskCache,
    live: Option<Live>,
    config: Option<crate::config::Config>,
    connected: bool,
    simulation: bool,
    fixture_execution: bool,
    large_demo: bool,
    main_session_pending: bool,
    graph_node: Option<task_graph::NodeKey>,
    graph_area: ratatui::layout::Rect,
    histories: std::collections::HashMap<String, Vec<crate::core::models::Attempt>>,
    executions: std::collections::HashMap<String, Vec<crate::core::execution::Execution>>,
    review: snapshot_view::View,
    screen: Screen,
    spatial: spatial::State,
    scroll: u16,
    notice: String,
}

impl App {
    fn demo() -> Self {
        let source = TaskCache::demo();
        let mut spatial = spatial::State::default();
        spatial.selection = source.tasks.first().map(|task| task.key().to_owned());
        Self {
            source,
            live: None,
            config: None,
            connected: true,
            simulation: false,
            fixture_execution: false,
            large_demo: false,
            main_session_pending: false,
            graph_node: None,
            graph_area: ratatui::layout::Rect::default(),
            histories: std::collections::HashMap::new(),
            executions: Default::default(),
            review: Default::default(),
            screen: Screen::Map,
            spatial,
            scroll: 0,
            notice: "In-memory fixtures. All changes are lost on exit.".into(),
        }
    }

    fn demo_large() -> Self {
        let mut app = Self::demo();
        app.source = TaskCache::demo_large();
        app.large_demo = true;
        app.spatial.selection = app.source.tasks.first().map(|task| task.key().to_owned());
        app.notice =
            "Large Demo: 24 projects, 480 tasks; every graph and session is fictional.".into();
        app
    }
    fn live(paths: crate::paths::AppPaths) -> Self {
        Self {
            source: TaskCache::default(),
            simulation: paths.mode == crate::core::models::ExecutionMode::Simulation,
            fixture_execution: paths.mode == crate::core::models::ExecutionMode::FixtureExecution,
            large_demo: false,
            main_session_pending: false,
            graph_node: None,
            graph_area: ratatui::layout::Rect::default(),
            histories: std::collections::HashMap::new(),
            executions: Default::default(),
            review: Default::default(),
            live: Some(Live::start(paths)),
            config: None,
            connected: false,
            screen: Screen::Map,
            spatial: spatial::State::default(),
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
            if self.simulation || self.fixture_execution {
                form.values.push(base);
            }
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
                    if connected && !self.connected {
                        self.spatial.history_revision.clear();
                    }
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
                Update::Data(ResponseBody::Config { config, .. }) => self.config = Some(*config),
                Update::Data(body) => self.apply(body),
                Update::MainSession(result) => {
                    self.main_session_pending = false;
                    self.notice = match result {
                        Ok(session) => {
                            let (cols, rows) = crossterm::terminal::size().unwrap_or((100, 32));
                            match kitty_grid::session_window::open_saved(
                                &session.id,
                                session.workspace,
                                [cols, rows],
                            ) {
                                Ok(()) => "Main session opened in Kitty.".into(),
                                Err(error) => format!("Session is saved. {error}"),
                            }
                        }
                        Err(error) => error,
                    };
                }
                Update::Result(ResponseBody::Error { code, message }) => {
                    self.spatial.pending_move = None;
                    self.spatial.history_revision.clear();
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
                Update::Result(
                    body @ (ResponseBody::Layout { .. }
                    | ResponseBody::Placements { .. }
                    | ResponseBody::Preview { .. }),
                ) => {
                    if matches!(body, ResponseBody::Layout { .. }) {
                        self.spatial.pending_move = None;
                        self.notice = "Map position saved.".into();
                    }
                    self.spatial.accept(&body);
                    self.apply(body);
                }
                Update::Result(ResponseBody::StartOptions { id, preview }) => {
                    if let Screen::Workflow(dialog) = &mut self.screen
                        && dialog.id == id
                        && let WorkflowAction::CheckoutStart(options) = &mut dialog.action
                    {
                        options.receive(preview);
                    }
                }
                Update::Result(ResponseBody::ReviewPage { id, page }) => {
                    let selected = self
                        .selected()
                        .and_then(|i| self.source.tasks[i].record.as_ref())
                        .and_then(|t| snapshot_view::snapshot(t).map(|s| (t.id.as_str(), s)));
                    self.review.accept(selected, id, page);
                }
                Update::Result(ResponseBody::Executions { id, executions }) => {
                    self.executions.insert(id, executions);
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
                    self.screen = Screen::Map;
                    if let Some(id) = id {
                        self.spatial.focus(&self.source, &id);
                    }
                    self.notice = if deleting {
                        "Task deleted. Files and branches are kept."
                    } else {
                        if self.simulation {
                            "Simulation state saved in daemon."
                        } else {
                            "Task saved."
                        }
                    }
                    .into();
                    if let Some(record) = self
                        .selected()
                        .and_then(|i| self.source.tasks[i].record.as_ref())
                        && record.exec.is_some()
                        && let Some(crate::core::workflow::Phase::Blocked { reason, .. }) =
                            record.workflow.as_ref().map(|w| &w.phase)
                    {
                        self.notice = reason.clone();
                    }
                }
            }
        }
        dirty
    }

    fn apply(&mut self, body: ResponseBody) {
        let revision = self
            .selected()
            .and_then(|i| self.source.tasks[i].record.as_ref())
            .map(|r| r.revision);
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
            self.screen = Screen::Map;
        }
        if let Some(id) = selected {
            if !self.source.tasks.iter().any(|task| task.key() == id) {
                self.spatial.selection = None;
                self.graph_node = None;
            }
        } else if !self.spatial.initialized {
            self.spatial.selection = self.source.tasks.first().map(|task| task.key().to_owned());
        }
        if let Some(message) = self.spatial.reconcile(&self.source) {
            self.notice = message.into();
        }
        if matches!(self.screen, Screen::Details)
            && revision
                != self
                    .selected()
                    .and_then(|i| self.source.tasks[i].record.as_ref())
                    .map(|r| r.revision)
        {
            self.load_history();
        }
    }

    fn load_history(&mut self) {
        if let Some(live) = &self.live
            && let Some(record) = self
                .selected()
                .and_then(|i| self.source.tasks[i].record.as_ref())
            && let Err(error) = live.request(if record.exec.is_some() {
                Operation::GetExecutions {
                    id: record.id.clone(),
                }
            } else {
                Operation::GetHistory {
                    id: record.id.clone(),
                }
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

    fn selected(&self) -> Option<usize> {
        self.spatial
            .selection
            .as_deref()
            .and_then(|id| self.source.tasks.iter().position(|task| task.key() == id))
    }

    fn main_session(&mut self, start: bool) {
        let Some(live) = &self.live else { return };
        if self.simulation || self.fixture_execution {
            self.notice = "Main sessions are only available in normal mode.".into();
        } else if !kitty_grid::available() {
            self.notice = "Open Menda directly in Kitty to use main sessions.".into();
        } else if !self.connected {
            self.notice = "Wait for Menda to connect first.".into();
        } else if !self.main_session_pending {
            let Some(index) = self.selected() else {
                self.notice = "Select a task to use its main session.".into();
                return;
            };
            match live.main_session(self.source.tasks[index].key().to_owned(), start) {
                Ok(()) => {
                    self.main_session_pending = true;
                    self.notice = if start {
                        "Preparing read-only main session…"
                    } else {
                        "Opening main session…"
                    }
                    .into();
                }
                Err(error) => self.notice = error.to_string(),
            }
        }
    }

    /// Returns true only when the user requests exit.
    fn key(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return true;
        }
        if matches!(self.screen, Screen::Workflow(_)) {
            self.workflow_dialog_key(key);
            return false;
        }
        if let Screen::Delete(dialog) = &mut self.screen {
            match key.code {
                KeyCode::Char('q') => return true,
                KeyCode::Esc | KeyCode::Char('n') if !dialog.pending => self.screen = Screen::Map,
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
                            self.screen = Screen::Map;
                            self.spatial.selection = None;
                            self.notice = "Demo task deleted.".into();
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
                self.screen = Screen::Map;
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
                            hex: None,
                            name: None,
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
                        self.spatial
                            .focus(&self.source, self.source.tasks[index].key());
                        self.screen = Screen::Map;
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
        if self.spatial_key(key) {
            return false;
        }
        match (&self.screen, key.code) {
            (
                Screen::Map | Screen::Details | Screen::Review,
                KeyCode::Char('s') | KeyCode::Char('a') | KeyCode::Char('f') | KeyCode::Char('c'),
            ) => {
                self.open_workflow(key);
            }

            (Screen::Review, KeyCode::Char(']')) => self.request_review(true),
            (Screen::Review, KeyCode::Char('[')) => self.request_review(false),
            (Screen::Details, KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right) => {
                self.move_graph(key.code);
            }
            (Screen::Map | Screen::Details, KeyCode::Char('o' | 'O')) => {
                self.main_session(key.code == KeyCode::Char('O'));
            }
            (Screen::Details | Screen::Review, KeyCode::Char('h')) => self.load_history(),
            (Screen::Map, KeyCode::Char('n')) => {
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
            (Screen::Map, KeyCode::Char('p')) if self.live.is_some() => {
                let mut form = TaskForm::new(Draft::default(), None);
                form.repository_only = true;
                form.values.truncate(1);
                self.screen = Screen::Form(form);
            }
            (Screen::Map | Screen::Details, KeyCode::Char('d') | KeyCode::Delete) => {
                if let Some(index) = self.selected() {
                    let task = &self.source.tasks[index];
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
            (_, KeyCode::Char('e')) => {
                if let Some(index) = self.selected() {
                    if self.source.tasks[index].status == Status::Todo {
                        self.screen = Screen::Form(
                            self.form(self.source.tasks[index].draft.clone(), Some(index)),
                        );
                    } else {
                        self.notice = "Only Todo tasks can be edited.".into();
                    }
                }
            }
            (Screen::Map, KeyCode::Enter) if self.selected().is_some() => {
                self.screen = Screen::Details;
                self.scroll = 0;
                self.load_history();
            }
            (_, KeyCode::Char('r'))
                if self.selected().is_some_and(|i| {
                    self.source.tasks[i].status == Status::NeedsReview
                        || self.source.tasks[i]
                            .record
                            .as_ref()
                            .is_some_and(|r| snapshot_view::snapshot(r).is_some())
                }) =>
            {
                self.screen = Screen::Review;
                self.scroll = 0;
                self.load_history();
                self.request_review(false);
            }
            (Screen::Details | Screen::Review, KeyCode::Esc) => {
                self.screen = Screen::Map;
                self.scroll = 0;
            }
            (Screen::Review, KeyCode::Down | KeyCode::Char('j')) => {
                self.scroll = self.scroll.saturating_add(1)
            }
            (Screen::Review, KeyCode::Up | KeyCode::Char('k')) => {
                self.scroll = self.scroll.saturating_sub(1)
            }
            (Screen::Review, KeyCode::PageDown) => self.scroll = self.scroll.saturating_add(10),
            (Screen::Review, KeyCode::PageUp) => self.scroll = self.scroll.saturating_sub(10),
            (Screen::Review, KeyCode::Home) => self.scroll = 0,
            _ => {}
        }
        false
    }
}

pub(crate) fn run_demo() -> io::Result<()> {
    run(App::demo())
}
pub(crate) fn run_demo_large() -> io::Result<()> {
    if kitty_grid::available() {
        return kitty_grid::run_demo();
    }
    run(App::demo_large())
}
pub(crate) fn run_live(paths: crate::paths::AppPaths, graphical: bool) -> io::Result<()> {
    if graphical
        && paths.mode == crate::core::models::ExecutionMode::Preparation
        && kitty_grid::available()
    {
        return kitty_grid::run_saved(paths);
    }
    run(App::live(paths))
}

fn run(mut app: App) -> io::Result<()> {
    ratatui::run(|terminal| {
        let mut dirty = true;
        loop {
            dirty |= app.updates();
            dirty |= app.spatial_tick();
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
mod tests;

#[cfg(test)]
mod deletion_tests;

#[cfg(test)]
mod modal_tests;

#[cfg(test)]
mod style_tests;

#[cfg(test)]
mod large_demo_tests;
