//! New project, new task, rename.

use std::path::Path;
use std::sync::mpsc;

use anyhow::{Result, bail};
use eframe::egui::{self, Color32, Context as UiContext, Ui};
use uuid::Uuid;

use crate::app_data::AppData;
use crate::core::geom::HexCell;
use crate::core::task::title;
use crate::ipc::{Cursor, Operation, Project, Request, ResponseBody, Task, client};

use crate::ui::runtime;

pub(crate) enum Draft {
    Project {
        cell: HexCell,
        folder: String,
        name: String,
    },
    Task {
        project_id: String,
        project_name: String,
        default_title: String,
        title: String,
        cell: HexCell,
    },
    RenameTask {
        id: String,
        expected_revision: i64,
        title: String,
    },
}

impl Draft {
    pub(crate) fn project(cell: HexCell) -> Self {
        Self::Project {
            cell,
            folder: String::new(),
            name: String::new(),
        }
    }

    pub(crate) fn task(project_id: String, project_name: String, cell: HexCell) -> Self {
        let default_title = title::generate(Uuid::new_v4());
        Self::Task {
            project_id,
            project_name,
            title: default_title.clone(),
            default_title,
            cell,
        }
    }

    pub(crate) fn rename_task(id: String, expected_revision: i64, title: String) -> Self {
        Self::RenameTask {
            id,
            expected_revision,
            title,
        }
    }

    fn operation(&self) -> Option<Operation> {
        match self {
            Self::Project { cell, folder, name } if Path::new(folder).is_absolute() => {
                let name = name.trim();
                Some(Operation::RegisterProject {
                    hex: Some(*cell),
                    repo_path: folder.clone(),
                    name: (!name.is_empty()).then(|| name.to_owned()),
                })
            }
            Self::Task {
                project_id,
                default_title,
                title,
                cell,
                ..
            } => {
                let title = title.trim();
                Some(Operation::CreateTerritoryTask {
                    project_id: project_id.clone(),
                    title: if title.is_empty() {
                        default_title.clone()
                    } else {
                        title.into()
                    },
                    objective: String::new(),
                    hex: Some(*cell),
                })
            }
            Self::RenameTask {
                id,
                expected_revision,
                title,
            } if !title.trim().is_empty() => Some(Operation::RenameTodo {
                id: id.clone(),
                expected_revision: *expected_revision,
                title: title.trim().into(),
            }),
            _ => None,
        }
    }
}

pub(crate) struct Created {
    pub(crate) project: Project,
    pub(crate) task: Option<Task>,
    pub(crate) cell: HexCell,
    pub(crate) cursor: Cursor,
}

pub(crate) enum Saved {
    Placed(Box<Created>),
    Renamed,
}

fn name_row<T>(ui: &mut Ui, value: impl FnOnce(&mut Ui, egui::Id) -> T) -> T {
    ui.horizontal(|ui| {
        let label = ui.label("Name:");
        value(ui, label.id)
    })
    .inner
}

pub(crate) fn name_text(ui: &mut Ui, name: &str, sense: egui::Sense) -> egui::Response {
    name_row(ui, |ui, label| {
        ui.add(egui::Label::new(name).sense(sense))
            .labelled_by(label)
    })
}

fn name_input(
    ui: &mut Ui,
    name: &mut String,
    hint: &str,
    size: egui::Vec2,
    focus: bool,
) -> egui::Response {
    let response = ui.add_sized(
        size,
        egui::TextEdit::singleline(name)
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    );
    if focus {
        response.request_focus();
    }
    response
}

fn save_name_button(ui: &mut Ui, size: egui::Vec2, enabled: bool) -> egui::Response {
    let button = ui.add_enabled(enabled, egui::Button::new("").min_size(size));
    button.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, button.enabled(), "Save name")
    });
    let center = button.rect.center();
    let color = ui.style().interact(&button).fg_stroke.color;
    ui.painter().add(egui::Shape::line(
        vec![
            center + egui::vec2(-5.0, 0.0),
            center + egui::vec2(-1.5, 3.5),
            center + egui::vec2(5.0, -3.5),
        ],
        egui::Stroke::new(1.5, color),
    ));
    button.on_hover_text("Save name")
}

fn rename_row(ui: &mut Ui, title: &mut String, focus: bool) -> (bool, bool) {
    name_row(ui, |ui, label| {
        let button_size = egui::Vec2::splat(22.0);
        let reserved = 2.0 * (button_size.x + ui.spacing().item_spacing.x);
        let input_size = egui::vec2(
            (ui.available_width() - reserved).max(0.0),
            ui.spacing().interact_size.y,
        );
        let response = name_input(ui, title, "", input_size, focus).labelled_by(label);
        let enter = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        let save = save_name_button(ui, button_size, !title.trim().is_empty()).clicked();
        let cancel = ui
            .add(egui::Button::new("×").min_size(button_size))
            .on_hover_text("Cancel edit")
            .clicked();
        (save || enter, cancel)
    })
}

pub(crate) struct Form {
    pub(crate) draft: Draft,
    submission: Option<Request>,
    waiting: Option<mpsc::Receiver<Result<Saved>>>,
    error: Option<String>,
    focus: bool,
    name_before_edit: Option<String>,
}

impl Form {
    #[cfg(test)]
    pub(crate) fn test_save_state(&self) -> (bool, bool, Option<&str>) {
        (
            self.submission.is_some(),
            self.waiting.is_some(),
            self.error.as_deref(),
        )
    }

    pub(crate) fn new(draft: Draft) -> Self {
        Self {
            draft,
            submission: None,
            waiting: None,
            error: None,
            focus: true,
            name_before_edit: None,
        }
    }

    pub(crate) fn rename_id(&self) -> Option<&str> {
        match &self.draft {
            Draft::RenameTask { id, .. } => Some(id),
            _ => None,
        }
    }

    pub(crate) fn cancel_draft_name_edit(&mut self) -> bool {
        if let Draft::Task { title, .. } = &mut self.draft
            && let Some(previous) = self.name_before_edit.take()
        {
            *title = previous;
            self.focus = false;
            return true;
        }
        false
    }

    pub(crate) fn is_saving(&self) -> bool {
        self.waiting.is_some()
    }

    // Returns true if the user cancels. The target stays fixed while the form is open.
    pub(crate) fn show(&mut self, ui: &mut Ui, app_data: &AppData) -> bool {
        let focus = std::mem::take(&mut self.focus);
        let saving = self.is_saving();
        let mut rename_actions = None;
        let mut enter_submits = false;
        ui.add_enabled_ui(!saving, |ui| match &mut self.draft {
            Draft::Project { folder, name, .. } => {
                ui.heading("New project");
                ui.label("Folder");
                let response = ui.add(
                    egui::TextEdit::singleline(folder)
                        .hint_text("/absolute/path/to/folder")
                        .desired_width(f32::INFINITY),
                );
                if focus {
                    response.request_focus();
                }
                ui.label("Name (optional)");
                ui.add(
                    egui::TextEdit::singleline(name)
                        .hint_text("Use folder name")
                        .desired_width(f32::INFINITY),
                );
            }
            Draft::Task {
                project_name,
                default_title,
                title,
                ..
            } => {
                ui.heading("New task");
                ui.label(format!("Territory: {project_name}"));
                if self.name_before_edit.is_some() {
                    let response = name_row(ui, |ui, label| {
                        let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
                        name_input(ui, title, default_title, size, focus).labelled_by(label)
                    });
                    if response.lost_focus() {
                        self.name_before_edit = None;
                        enter_submits = ui.input(|input| input.key_pressed(egui::Key::Enter));
                    }
                } else {
                    let name = if title.trim().is_empty() {
                        default_title.as_str()
                    } else {
                        title.as_str()
                    };
                    if name_text(ui, name, egui::Sense::click())
                        .on_hover_cursor(egui::CursorIcon::Text)
                        .on_hover_text("Click to edit name")
                        .clicked()
                    {
                        self.name_before_edit = Some(title.clone());
                        self.focus = true;
                        ui.ctx().request_repaint();
                    } else {
                        // A focused button gets the Enter press as its own click.
                        enter_submits = !ui.ctx().wants_keyboard_input()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    }
                }
            }
            Draft::RenameTask { title, .. } => {
                rename_actions = Some(rename_row(ui, title, focus));
            }
        });
        if let Some(error) = &self.error {
            ui.colored_label(Color32::LIGHT_RED, error);
        }
        let operation = self.draft.operation();
        let (submit, cancel) = rename_actions.unwrap_or_else(|| {
            ui.horizontal(|ui| {
                let caption = if matches!(self.draft, Draft::Project { .. }) {
                    "Create project"
                } else {
                    "Create task"
                };
                let submit = ui
                    .add_enabled(!saving && operation.is_some(), egui::Button::new(caption))
                    .clicked();
                let cancel = ui
                    .add_enabled(!saving, egui::Button::new("Cancel"))
                    .clicked();
                (submit, cancel)
            })
            .inner
        });
        if !saving
            && (submit || enter_submits)
            && let Some(operation) = operation
        {
            self.submit(app_data, operation, ui.ctx());
        }
        if saving {
            ui.spinner();
        }
        cancel
    }

    fn submit(&mut self, app_data: &AppData, operation: Operation, ctx: &UiContext) {
        // Retry the same durable request if the write succeeded but the reply failed.
        if self
            .submission
            .as_ref()
            .is_none_or(|request| request.operation != operation)
        {
            self.submission = Some(client::new_request(operation));
        }
        let Some(submission) = self.submission.clone() else {
            return;
        };
        let app_data = app_data.clone();
        let ctx = ctx.clone();
        let (send, receive) = mpsc::channel();
        self.error = None;
        match std::thread::Builder::new()
            .name("menda-map-save".into())
            .spawn(move || {
                let result =
                    runtime().and_then(|runtime| runtime.block_on(save(&app_data, &submission)));
                let _ = send.send(result);
                ctx.request_repaint();
            }) {
            Ok(_) => self.waiting = Some(receive),
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    pub(crate) fn poll(&mut self) -> Option<Saved> {
        let result = match self.waiting.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("save worker exited")),
        };
        self.waiting = None;
        match result {
            Ok(saved) => Some(saved),
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                None
            }
        }
    }
}

async fn save(app_data: &AppData, submission: &Request) -> Result<Saved> {
    let cell = match &submission.operation {
        Operation::RegisterProject {
            hex: Some(cell), ..
        }
        | Operation::CreateTerritoryTask {
            hex: Some(cell), ..
        } => Some(*cell),
        Operation::RenameTodo { .. } => None,
        _ => bail!("Select an exact map hex before saving."),
    };
    let reply = client::exchange_body(app_data, submission).await?;
    let (cell, project, task, cursor) = match (cell, &submission.operation, reply) {
        (
            Some(cell),
            Operation::RegisterProject { .. },
            ResponseBody::Project { project, cursor },
        ) => (cell, *project, None, cursor),
        (
            Some(cell),
            Operation::CreateTerritoryTask { .. },
            ResponseBody::Mutation { change, cursor },
        ) => (cell, change.project, Some(change.todo), cursor),
        (None, Operation::RenameTodo { id, .. }, ResponseBody::Mutation { change, .. })
            if change.todo.id == *id =>
        {
            return Ok(Saved::Renamed);
        }
        _ => bail!("unexpected reply when saving the map"),
    };
    Ok(Saved::Placed(Box::new(Created {
        project,
        task,
        cell,
        cursor,
    })))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::io::BufReader;
    use tokio::net::{UnixListener, unix::OwnedWriteHalf};
    use tokio::time::{Duration, timeout};

    use super::*;
    use crate::ipc::{Change, MAX_REQUEST, Response, read_frame, write_response};

    #[test]
    fn clearing_the_prefilled_name_keeps_the_original_suggestion() {
        let mut draft = Draft::task("project".into(), "Fixture".into(), (1, 2));
        let accepted = draft.operation().expect("prefilled task operation");
        let Draft::Task { title, .. } = &mut draft else {
            panic!("expected a task draft");
        };
        *title = "  \t ".into();
        assert_eq!(
            draft.operation(),
            Some(accepted),
            "clearing the name retains the same operation and exact hex"
        );
    }

    async fn receive_request(listener: &UnixListener) -> (Request, OwnedWriteHalf) {
        let (socket, _) = listener.accept().await.expect("client connection");
        let (reader, mut writer) = socket.into_split();
        let mut reader = BufReader::new(reader);
        let ping = read_frame(&mut reader, MAX_REQUEST)
            .await
            .expect("read ping");
        let ping: Request =
            serde_json::from_slice(&ping.expect("ping frame")).expect("decode ping");
        assert!(matches!(ping.operation, Operation::Ping));
        let pong = Response::new(
            ping.request_id,
            ResponseBody::Pong {
                pid: std::process::id(),
            },
        );
        write_response(&mut writer, &pong)
            .await
            .expect("reply to ping");
        let request = read_frame(&mut reader, MAX_REQUEST)
            .await
            .expect("read request");
        let request =
            serde_json::from_slice(&request.expect("request frame")).expect("decode request");
        (request, writer)
    }

    #[test]
    fn exact_acknowledgements_complete_without_an_extra_request() {
        let cell = (3, 5);
        let project = Project {
            id: "fixture-project".into(),
            name: "Test observatory".into(),
            repo_path: "/fixture".into(),
            created_at: 1,
            registration: None,
        };
        let task: Task = serde_json::from_value(json!({
            "id": "test-task", "project_id": project.id, "title": "Read the map",
            "objective": "", "acceptance": "", "status": "todo", "revision": 1,
            "created_at": 1, "updated_at": 1,
        }))
        .expect("fixture task");
        let cursor = Cursor {
            database_id: "fixture-db".into(),
            sequence: 1,
        };
        for (operation, reply, expected_task) in [
            (
                Operation::RegisterProject {
                    repo_path: project.repo_path.clone(),
                    name: None,
                    hex: Some(cell),
                },
                ResponseBody::Project {
                    project: Box::new(project.clone()),
                    cursor: cursor.clone(),
                },
                None,
            ),
            (
                Operation::CreateTerritoryTask {
                    project_id: project.id.clone(),
                    title: task.title.clone(),
                    objective: String::new(),
                    hex: Some(cell),
                },
                ResponseBody::Mutation {
                    change: Box::new(Change {
                        project: project.clone(),
                        todo: task.clone(),
                    }),
                    cursor,
                },
                Some(task.id.as_str()),
            ),
        ] {
            let temp = tempfile::tempdir().expect("private data directory");
            let app_data = AppData::prepare(&temp.path().join("data")).expect("prepare data");
            let submission = client::new_request(operation);
            let created = runtime().expect("fixture runtime").block_on(async {
                let listener = UnixListener::bind(app_data.socket()).expect("fixture listener");
                let server = async {
                    let (request, mut writer) = receive_request(&listener).await;
                    assert_eq!(
                        request.request_id, submission.request_id,
                        "keep the durable request ID"
                    );
                    assert_eq!(
                        request.operation, submission.operation,
                        "send the exact operation"
                    );
                    write_response(&mut writer, &Response::new(request.request_id, reply))
                        .await
                        .expect("acknowledge the exact placement");
                };
                let (created, ()) = timeout(Duration::from_secs(5), async {
                    tokio::join!(save(&app_data, &submission), server)
                })
                .await
                .expect("a map write must finish at its acknowledgement");
                created.expect("save an exact map record")
            });
            let Saved::Placed(created) = created else {
                panic!("expected an exact placement acknowledgment");
            };
            assert_eq!(created.cell, cell);
            assert_eq!(created.project.id, project.id);
            assert_eq!(
                created.task.as_ref().map(|task| task.id.as_str()),
                expected_task
            );
        }
    }
}
