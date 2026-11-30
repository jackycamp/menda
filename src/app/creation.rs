//! Contextual forms for placing projects and managing task titles.

use std::path::Path;
use std::sync::mpsc;

use anyhow::{Result, bail};
use eframe::egui::{self, Color32, Context as UiContext, Ui};
use uuid::Uuid;

use crate::core::layout::HexCell;
use crate::core::task_title;
use crate::ipc::{Cursor, Operation, Project, Request, ResponseBody, Todo, client};
use crate::paths::AppPaths;

use super::runtime;

pub(super) enum Draft {
    Project {
        cell: HexCell,
        repo: String,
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
    pub fn project(cell: HexCell) -> Self {
        Self::Project {
            cell,
            repo: String::new(),
            name: String::new(),
        }
    }

    pub fn task(project_id: String, project_name: String, cell: HexCell) -> Self {
        let default_title = task_title::generate(Uuid::new_v4());
        Self::Task {
            project_id,
            project_name,
            title: default_title.clone(),
            default_title,
            cell,
        }
    }

    pub fn rename_task(id: String, expected_revision: i64, title: String) -> Self {
        Self::RenameTask {
            id,
            expected_revision,
            title,
        }
    }

    fn operation(&self) -> Option<Operation> {
        match self {
            Self::Project { cell, repo, name } if Path::new(repo.trim()).is_absolute() => {
                let name = name.trim();
                Some(Operation::RegisterProject {
                    hex: Some(*cell),
                    repo_path: repo.trim().into(),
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

pub(super) struct Created {
    pub project: Project,
    pub task: Option<Todo>,
    pub cell: HexCell,
    pub cursor: Cursor,
}

pub(super) enum Saved {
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

pub(super) fn name_text(ui: &mut Ui, name: &str, sense: egui::Sense) -> egui::Response {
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

pub(super) struct Form {
    pub draft: Draft,
    submission: Option<Request>,
    waiting: Option<mpsc::Receiver<Result<Saved>>>,
    error: Option<String>,
    focus: bool,
    name_before_edit: Option<String>,
}

impl Form {
    #[cfg(test)]
    pub fn test_save_state(&self) -> (bool, bool, Option<&str>) {
        (
            self.submission.is_some(),
            self.waiting.is_some(),
            self.error.as_deref(),
        )
    }

    pub fn new(draft: Draft) -> Self {
        Self {
            draft,
            submission: None,
            waiting: None,
            error: None,
            focus: true,
            name_before_edit: None,
        }
    }

    pub fn rename_id(&self) -> Option<&str> {
        match &self.draft {
            Draft::RenameTask { id, .. } => Some(id),
            _ => None,
        }
    }

    pub fn cancel_draft_name_edit(&mut self) -> bool {
        if let Draft::Task { title, .. } = &mut self.draft
            && let Some(previous) = self.name_before_edit.take()
        {
            *title = previous;
            self.focus = false;
            return true;
        }
        false
    }

    pub fn is_saving(&self) -> bool {
        self.waiting.is_some()
    }

    /// Return true if the user cancels. Keep the target fixed while the form is open.
    pub fn show(&mut self, ui: &mut Ui, paths: &AppPaths) -> bool {
        let focus = std::mem::take(&mut self.focus);
        let saving = self.is_saving();
        let mut rename_actions = None;
        ui.add_enabled_ui(!saving, |ui| match &mut self.draft {
            Draft::Project { cell, repo, name } => {
                ui.heading("New project");
                ui.label(format!("Place at hex {}, {}", cell.0, cell.1));
                ui.label("Repository path");
                let response = ui.add(
                    egui::TextEdit::singleline(repo)
                        .hint_text("/absolute/path/to/repository")
                        .desired_width(f32::INFINITY),
                );
                if focus {
                    response.request_focus();
                }
                ui.label("Name (optional)");
                ui.add(
                    egui::TextEdit::singleline(name)
                        .hint_text("Use repository name")
                        .desired_width(f32::INFINITY),
                );
            }
            Draft::Task {
                project_name,
                default_title,
                title,
                cell,
                ..
            } => {
                ui.heading("New task");
                ui.label(format!("Territory: {project_name}"));
                ui.label(format!("Place at hex {}, {}", cell.0, cell.1));
                if self.name_before_edit.is_some() {
                    let response = name_row(ui, |ui, label| {
                        let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
                        name_input(ui, title, default_title, size, focus).labelled_by(label)
                    });
                    if response.lost_focus() {
                        self.name_before_edit = None;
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
            && submit
            && let Some(operation) = operation
        {
            self.submit(paths, operation, ui.ctx());
        }
        if saving {
            ui.spinner();
        }
        cancel
    }

    fn submit(&mut self, paths: &AppPaths, operation: Operation, ctx: &UiContext) {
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
        let paths = paths.clone();
        let ctx = ctx.clone();
        let (send, receive) = mpsc::channel();
        self.error = None;
        match std::thread::Builder::new()
            .name("menda-map-save".into())
            .spawn(move || {
                let result =
                    runtime().and_then(|runtime| runtime.block_on(save(&paths, &submission)));
                let _ = send.send(result);
                ctx.request_repaint();
            }) {
            Ok(_) => self.waiting = Some(receive),
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    pub fn poll(&mut self) -> Option<Saved> {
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

pub(super) async fn save(paths: &AppPaths, submission: &Request) -> Result<Saved> {
    let (cell, needs_title_support) = match &submission.operation {
        Operation::RegisterProject {
            hex: Some(cell), ..
        } => (Some(*cell), false),
        Operation::CreateTerritoryTask {
            hex: Some(cell),
            title,
            ..
        } => (Some(*cell), title.trim().is_empty()),
        Operation::RenameTodo { .. } => (None, true),
        _ => bail!("Select an exact map hex before saving."),
    };
    let ResponseBody::Config {
        desktop_task_placement,
        desktop_task_titles,
        ..
    } = client::request(paths, Operation::GetConfig).await?
    else {
        bail!("unexpected reply when checking desktop task support");
    };
    if cell.is_some() && !desktop_task_placement {
        bail!("Restart mendad with the new build before creating projects or tasks.");
    }
    if needs_title_support && !desktop_task_titles {
        bail!("Restart mendad with the new build to generate or rename task titles.");
    }

    let reply = client::exchange_body(paths, submission).await?;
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
    use tokio::io::{AsyncWriteExt, BufReader};
    use tokio::net::{UnixListener, unix::OwnedWriteHalf};
    use tokio::time::{Duration, timeout};

    use super::*;
    use crate::config::Config;
    use crate::ipc::protocol::MAX_REQUEST;
    use crate::ipc::{Change, Response, VERSION, read_frame, write_response};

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

    async fn receive_request(
        listener: &UnixListener,
        paths: &AppPaths,
    ) -> (Request, OwnedWriteHalf) {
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
                mode: paths.mode,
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
    fn an_old_daemon_cannot_receive_exact_task_or_project_requests() {
        let cell = Some((3, 5));
        verify_old_daemon_rejects(
            Operation::RegisterProject {
                repo_path: "/fixture".into(),
                name: None,
                hex: cell,
            },
            false,
        );
        verify_old_daemon_rejects(
            Operation::CreateTerritoryTask {
                project_id: "fixture-project".into(),
                title: "Read the map".into(),
                objective: String::new(),
                hex: cell,
            },
            false,
        );
    }

    #[test]
    fn a_daemon_without_task_title_support_cannot_receive_blank_or_rename_requests() {
        for operation in [
            Operation::CreateTerritoryTask {
                project_id: "fixture-project".into(),
                title: String::new(),
                objective: String::new(),
                hex: Some((3, 5)),
            },
            Operation::RenameTodo {
                id: "fixture-task".into(),
                expected_revision: 1,
                title: "Read the map".into(),
            },
        ] {
            verify_old_daemon_rejects(operation, true);
        }
    }

    fn verify_old_daemon_rejects(operation: Operation, desktop_task_placement: bool) {
        let temp = tempfile::tempdir().expect("private data directory");
        let paths = AppPaths::prepare(&temp.path().join("data")).expect("prepare data");
        let submission = client::new_request(operation);
        runtime().expect("fixture runtime").block_on(async {
            let listener = UnixListener::bind(paths.socket()).expect("fixture listener");
            let server = async {
                let (request, mut writer) = receive_request(&listener, &paths).await;
                assert!(matches!(request.operation, Operation::GetConfig));
                let mut config = json!({
                    "version": VERSION,
                    "request_id": request.request_id,
                    "kind": "config",
                    "config": Config::defaults(&paths.root),
                    "kitty_hex_layout": true,
                    "kitty_project_placement": true,
                });
                if desktop_task_placement {
                    config["desktop_task_placement"] = json!(true);
                }
                let mut reply = serde_json::to_vec(&config).expect("old config response");
                reply.push(b'\n');
                writer.write_all(&reply).await.expect("send old config");
            };
            let (result, ()) = timeout(Duration::from_secs(5), async {
                tokio::join!(save(&paths, &submission), server)
            })
            .await
            .expect("the form must stop after the capability request");
            let Err(error) = result else {
                panic!("old daemon cannot create an exact task");
            };
            assert!(
                error.to_string().contains("Restart mendad"),
                "unexpected form error: {error:#}"
            );
        });
    }

    #[test]
    fn exact_acknowledgements_complete_without_a_layout_request() {
        let cell = (3, 5);
        let project = Project {
            id: "fixture-project".into(),
            name: "Test observatory".into(),
            repo_path: "/fixture".into(),
            created_at: 1,
            registration: None,
        };
        let task: Todo = serde_json::from_value(json!({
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
            let paths = AppPaths::prepare(&temp.path().join("data")).expect("prepare data");
            let submission = client::new_request(operation);
            let created = runtime().expect("fixture runtime").block_on(async {
                let listener = UnixListener::bind(paths.socket()).expect("fixture listener");
                let server = async {
                    let (config, mut writer) = receive_request(&listener, &paths).await;
                    assert!(matches!(config.operation, Operation::GetConfig));
                    write_response(
                        &mut writer,
                        &Response::new(
                            config.request_id,
                            ResponseBody::Config {
                                config: Box::new(Config::defaults(&paths.root)),
                                kitty_hex_layout: true,
                                kitty_project_placement: true,
                                desktop_task_placement: true,
                                desktop_task_titles: false,
                            },
                        ),
                    )
                    .await
                    .expect("reply to capability request");
                    let (request, mut writer) = receive_request(&listener, &paths).await;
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
                    tokio::join!(save(&paths, &submission), server)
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
