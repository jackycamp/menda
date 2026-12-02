//! Confirm task removal and send the selected operation to the daemon.

use std::sync::mpsc;

use anyhow::{Result, bail};
use eframe::egui::{Context, Id, Modal};

use crate::ipc::{Operation, Request, ResponseBody, client};
use crate::paths::AppPaths;

#[derive(Clone, Copy)]
enum Choice {
    Cancel,
    Hide,
    Purge,
}

pub(super) struct Prompt {
    id: String,
    title: String,
    revision: i64,
    request: Option<Request>,
    waiting: Option<mpsc::Receiver<Result<()>>>,
    error: Option<String>,
}

impl Prompt {
    pub(super) fn new(id: String, title: String, revision: i64) -> Self {
        Self {
            id,
            title,
            revision,
            request: None,
            waiting: None,
            error: None,
        }
    }

    pub(super) fn task_id(&self) -> &str {
        &self.id
    }

    pub(super) fn removed(&mut self) -> bool {
        let Some(waiting) = &self.waiting else {
            return false;
        };
        let result = match waiting.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("Delete worker exited")),
        };
        self.waiting = None;
        match result {
            Ok(()) => true,
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                false
            }
        }
    }

    pub(super) fn show(&mut self, ctx: &Context, paths: &AppPaths) -> bool {
        let waiting = self.waiting.is_some();
        let response = Modal::new(Id::new("menda-delete-task")).show(ctx, |ui| {
            ui.set_width(370.0);
            ui.heading("Delete task?");
            ui.label(&self.title);
            ui.label("Hide the task to keep its data and remove its hex from the map.");
            ui.label(
                "Delete the task and its data to permanently remove its history and saved runs.",
            );
            ui.label("Either choice closes the task’s open terminal. Repository files are kept.");
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            if waiting {
                ui.spinner();
            }
            ui.add_enabled_ui(!waiting, |ui| {
                ui.horizontal(|ui| {
                    let cancel = ui.button("Cancel").clicked();
                    let hide = ui.button("Hide task").clicked();
                    let purge = ui.button("Delete task and data").clicked();
                    if cancel {
                        Some(Choice::Cancel)
                    } else if hide {
                        Some(Choice::Hide)
                    } else if purge {
                        Some(Choice::Purge)
                    } else {
                        None
                    }
                })
                .inner
            })
            .inner
        });
        match response.inner {
            Some(Choice::Cancel) => true,
            Some(choice) => {
                self.submit(ctx, paths, choice);
                false
            }
            None => !waiting && response.should_close(),
        }
    }

    fn submit(&mut self, ctx: &Context, paths: &AppPaths, choice: Choice) {
        let operation = match choice {
            Choice::Hide => Operation::DeleteTodo {
                id: self.id.clone(),
                expected_revision: self.revision,
            },
            Choice::Purge => Operation::PurgeTodo {
                id: self.id.clone(),
                expected_revision: self.revision,
            },
            Choice::Cancel => return,
        };
        // Reuse the request ID if a retry follows a lost acknowledgement.
        let request = self
            .request
            .take()
            .filter(|saved| saved.operation == operation)
            .unwrap_or_else(|| client::new_request(operation));
        self.request = Some(request.clone());
        self.error = None;
        let paths = paths.clone();
        let ctx = ctx.clone();
        let (send, receive) = mpsc::channel();
        match std::thread::Builder::new()
            .name("menda-map-delete".into())
            .spawn(move || {
                let result =
                    super::runtime().and_then(|runtime| runtime.block_on(remove(&paths, &request)));
                let _ = send.send(result);
                ctx.request_repaint();
            }) {
            Ok(_) => self.waiting = Some(receive),
            Err(error) => self.error = Some(error.to_string()),
        }
    }
}

async fn remove(paths: &AppPaths, request: &Request) -> Result<()> {
    match client::exchange_body(paths, request).await? {
        ResponseBody::Deleted { .. } => Ok(()),
        _ => bail!("Unexpected reply when deleting task"),
    }
}
