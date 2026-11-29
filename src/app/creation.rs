//! Contextual forms for placing a project or adding a task to a territory.

use std::path::Path;
use std::sync::mpsc;

use anyhow::{Context, Result, bail};
use eframe::egui::{self, Color32, Context as UiContext, Ui};

use crate::core::layout::HexCell;
use crate::ipc::{Operation, Project, Request, ResponseBody, Todo, client};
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
        title: String,
        cell: Option<HexCell>,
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

    pub fn task(project_id: String, project_name: String, cell: Option<HexCell>) -> Self {
        Self::Task {
            project_id,
            project_name,
            title: String::new(),
            cell,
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
                title,
                cell,
                ..
            } if !title.trim().is_empty() => Some(Operation::CreateTerritoryTask {
                project_id: project_id.clone(),
                title: title.trim().into(),
                objective: String::new(),
                hex: *cell,
            }),
            _ => None,
        }
    }
}

pub(super) struct Created {
    pub project: Project,
    pub task: Option<Todo>,
    pub cell: HexCell,
}

pub(super) struct Form {
    pub draft: Draft,
    submission: Option<Request>,
    waiting: Option<mpsc::Receiver<Result<Created>>>,
    error: Option<String>,
    focus: bool,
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
        }
    }

    pub fn is_saving(&self) -> bool {
        self.waiting.is_some()
    }

    /// Return true if the user cancels. Keep the target fixed while the form is open.
    pub fn show(&mut self, ui: &mut Ui, paths: &AppPaths) -> bool {
        let focus = std::mem::take(&mut self.focus);
        let saving = self.is_saving();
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
                title,
                cell,
                ..
            } => {
                ui.heading("New task");
                ui.label(format!("Territory: {project_name}"));
                if let Some((q, r)) = cell {
                    ui.label(format!("Place at hex {q}, {r}"));
                }
                ui.label("Title");
                let response = ui.add(
                    egui::TextEdit::singleline(title)
                        .hint_text("What needs to be done?")
                        .desired_width(f32::INFINITY),
                );
                if focus {
                    response.request_focus();
                }
            }
        });
        if let Some(error) = &self.error {
            ui.colored_label(Color32::LIGHT_RED, error);
        }
        let operation = self.draft.operation();
        let mut cancel = false;
        ui.horizontal(|ui| {
            let caption = match self.draft {
                Draft::Project { .. } => "Create project",
                Draft::Task { .. } => "Create task",
            };
            if ui
                .add_enabled(!saving && operation.is_some(), egui::Button::new(caption))
                .clicked()
                && let Some(operation) = operation
            {
                self.submit(paths, operation, ui.ctx());
            }
            cancel = ui
                .add_enabled(!saving, egui::Button::new("Cancel"))
                .clicked();
            if saving {
                ui.spinner();
            }
        });
        cancel
    }

    fn submit(&mut self, paths: &AppPaths, operation: Operation, ctx: &UiContext) {
        // Retry the same durable request if the write succeeded but the reply or layout read failed.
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
            .name("menda-map-create".into())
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

    pub fn poll(&mut self) -> Option<Created> {
        let result = match self.waiting.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("save worker exited")),
        };
        self.waiting = None;
        match result {
            Ok(created) => Some(created),
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                None
            }
        }
    }
}

pub(super) async fn save(paths: &AppPaths, submission: &Request) -> Result<Created> {
    let capability = client::request(paths, Operation::GetConfig).await?;
    let compatible = match (&submission.operation, capability) {
        (
            Operation::RegisterProject { .. },
            ResponseBody::Config {
                kitty_project_placement,
                ..
            },
        ) => kitty_project_placement,
        (
            Operation::CreateTerritoryTask { .. },
            ResponseBody::Config {
                desktop_task_placement,
                ..
            },
        ) => desktop_task_placement,
        _ => false,
    };
    if !compatible {
        bail!("Restart mendad with the new build before creating projects or tasks.");
    }

    let (project, task) = match client::exchange_body(paths, submission).await? {
        ResponseBody::Project { project, .. } => (*project, None),
        ResponseBody::Mutation { change, .. } => (change.project, Some(change.todo)),
        _ => bail!("unexpected reply when saving the map"),
    };
    let ResponseBody::Placements { placements } =
        client::request(paths, Operation::GetLayout).await?
    else {
        bail!("saved the record but could not load its map position");
    };
    let (kind, id) = task
        .as_ref()
        .map_or(("project", project.id.as_str()), |task| {
            ("task", task.id.as_str())
        });
    let cell = placements
        .iter()
        .find_map(|entry| {
            if entry.target.kind() == kind && entry.target.id() == id {
                entry.hex
            } else {
                None
            }
        })
        .context("saved the record but its hex was not found")?;
    Ok(Created {
        project,
        task,
        cell,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::io::{AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;
    use tokio::time::{Duration, timeout};

    use super::*;
    use crate::config::Config;
    use crate::ipc::protocol::MAX_REQUEST;
    use crate::ipc::{Response, VERSION, read_frame, write_response};

    #[test]
    fn an_old_daemon_cannot_receive_an_exact_task_request() {
        let temp = tempfile::tempdir().expect("private data directory");
        let paths = AppPaths::prepare(&temp.path().join("data")).expect("prepare data");
        let submission = client::new_request(Operation::CreateTerritoryTask {
            project_id: "fixture-project".into(),
            title: "Read the map".into(),
            objective: String::new(),
            hex: Some((3, 5)),
        });
        runtime().expect("fixture runtime").block_on(async {
            let listener = UnixListener::bind(paths.socket()).expect("fixture listener");
            let server = async {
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
                    .expect("read capability request");
                let request: Request = serde_json::from_slice(&request.expect("capability frame"))
                    .expect("decode capability request");
                assert!(matches!(request.operation, Operation::GetConfig));
                // Version 8 before the desktop capability did not include its field.
                let mut reply = serde_json::to_vec(&json!({
                    "version": VERSION,
                    "request_id": request.request_id,
                    "kind": "config",
                    "config": Config::defaults(&paths.root),
                    "kitty_hex_layout": true,
                    "kitty_project_placement": true,
                }))
                .expect("old config response");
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
}
