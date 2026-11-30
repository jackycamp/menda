//! Load reported outputs on demand without putting result lists in the task feed.

use std::sync::mpsc;

use anyhow::{Result, bail};
use eframe::egui::{self, Ui};

use crate::core::task_output::{Output, SavedOutput};
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;

use super::Sessions;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageKey {
    Newest(i64),
    Before(i64),
}

impl PageKey {
    fn before(self) -> Option<i64> {
        match self {
            Self::Newest(_) => None,
            Self::Before(id) => Some(id),
        }
    }
}

#[derive(Debug)]
struct Page {
    outputs: Vec<SavedOutput>,
    next: Option<i64>,
}

type Load = (PageKey, mpsc::Receiver<Result<Page>>);

pub(super) struct Results {
    pub task_id: String,
    before: Option<i64>,
    pending: Option<Load>,
    received: Option<(PageKey, Result<Page>)>,
}

impl Results {
    pub fn new(task_id: String) -> Self {
        Self {
            task_id,
            before: None,
            pending: None,
            received: None,
        }
    }

    pub fn show(&mut self, ui: &mut Ui, latest: i64, paths: &AppPaths, terminals: &mut Sessions) {
        if let Some((key, receiver)) = &self.pending {
            let response = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err(anyhow::anyhow!("Output lookup worker stopped.")))
                }
            };
            if let Some(response) = response {
                self.received = Some((*key, response));
                self.pending = None;
            }
        }

        let key = self.before.map_or(PageKey::Newest(latest), PageKey::Before);
        if self.pending.is_none()
            && self
                .received
                .as_ref()
                .is_none_or(|(saved, _)| *saved != key)
        {
            match request(ui.ctx().clone(), self.task_id.clone(), key, paths.clone()) {
                Ok(receiver) => self.pending = Some((key, receiver)),
                Err(error) => self.received = Some((key, Err(error))),
            }
        }
        ui.separator();
        ui.label(egui::RichText::new("Outputs").strong());
        let Some((_, result)) = self.received.as_ref().filter(|(saved, _)| *saved == key) else {
            ui.label("Loading outputs…");
            return;
        };
        match result {
            Ok(page) => {
                egui::ScrollArea::vertical()
                    .id_salt(("task-outputs", &self.task_id, key.before()))
                    .max_height(140.0)
                    .show(ui, |ui| {
                        for output in &page.outputs {
                            show_output(ui, &self.task_id, output, paths, terminals);
                        }
                    });
                ui.horizontal(|ui| {
                    if self.before.is_some() && ui.button("Newest outputs").clicked() {
                        self.before = None;
                    }
                    if let Some(next) = page.next
                        && ui.button("Older outputs").clicked()
                    {
                        self.before = Some(next);
                    }
                });
            }
            Err(error) => {
                ui.colored_label(egui::Color32::LIGHT_RED, format!("{error:#}"));
                if ui.button("Retry outputs").clicked() {
                    self.received = None;
                }
            }
        }
    }
}

fn request(
    ctx: egui::Context,
    id: String,
    key: PageKey,
    paths: AppPaths,
) -> Result<mpsc::Receiver<Result<Page>>> {
    let (send, receive) = mpsc::channel();
    std::thread::Builder::new()
        .name("menda-task-outputs".into())
        .spawn(move || {
            let result = super::super::runtime().and_then(|runtime| {
                runtime.block_on(async {
                    let ResponseBody::TaskOutputs { outputs, next } = client::request_existing(
                        &paths,
                        Operation::GetTaskOutputs {
                            id,
                            before: key.before(),
                        },
                    )
                    .await?
                    else {
                        bail!("Expected a page of task outputs.");
                    };
                    Ok(Page { outputs, next })
                })
            });
            let _ = send.send(result);
            ctx.request_repaint();
        })?;
    Ok(receive)
}

fn show_output(
    ui: &mut Ui,
    task_id: &str,
    saved: &SavedOutput,
    paths: &AppPaths,
    terminals: &mut Sessions,
) {
    ui.push_id(saved.id, |ui| {
        match &saved.output {
            Output::Branch { name } => {
                ui.label(format!("Branch · {name}"));
                if ui.small_button("Copy branch").clicked() {
                    ui.ctx().copy_text(name.clone());
                }
            }
            Output::Pr { url } => {
                ui.hyperlink_to("Open PR", url);
                ui.label(url);
            }
            Output::File(file) => {
                let title = file.line.map_or_else(
                    || file.path.display().to_string(),
                    |line| format!("{}:{line}", file.path.display()),
                );
                ui.label(format!("File · {title}"))
                    .on_hover_text(file.worktree.path.display().to_string());
                if ui.small_button("Open in Neovim").clicked() {
                    terminals.open_file(ui.ctx(), task_id, saved.id, paths, title);
                }
            }
        }
        ui.add_space(4.0);
    });
}
