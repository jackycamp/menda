//! Read graph details on demand when the task feed signals a change.

mod view;

use std::sync::mpsc;

use anyhow::{Result, bail};
use eframe::egui::{self, Ui};

use crate::core::{execution::Summary, run_activity::Observation, task_plan::SavedPlan};
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Revision {
    workflow: Option<i64>,
    activity: u32,
}

#[derive(Debug)]
struct Details {
    workflow: Option<SavedPlan>,
    observations: Vec<Observation>,
}

type Lookup = (Revision, mpsc::Receiver<Result<Details>>);

pub(super) struct Graph {
    task: String,
    run: String,
    pending: Option<Lookup>,
    received: Option<(Revision, Result<Details>)>,
}

impl Graph {
    pub fn new(task: &str, run: &str) -> Self {
        Self {
            task: task.into(),
            run: run.into(),
            pending: None,
            received: None,
        }
    }

    pub fn matches(&self, task: &str, run: &str) -> bool {
        self.task == task && self.run == run
    }

    pub fn show(&mut self, ui: &mut Ui, run: &Summary, workflow: Option<i64>, paths: &AppPaths) {
        let revision = Revision {
            workflow,
            activity: run.activity_revision,
        };
        self.receive();
        if revision != Revision::default()
            && self.pending.is_none()
            && self
                .received
                .as_ref()
                .is_none_or(|(saved, _)| *saved != revision)
        {
            let request = Operation::GetRunGraph {
                id: self.task.clone(),
                execution_id: self.run.clone(),
            };
            match request_details(ui.ctx().clone(), request, paths.clone()) {
                Ok(receiver) => self.pending = Some((revision, receiver)),
                Err(error) => self.received = Some((revision, Err(error))),
            }
        }

        ui.separator();
        ui.label(egui::RichText::new("Run graph").strong());
        let details = self
            .received
            .as_ref()
            .filter(|(saved, _)| *saved == revision)
            .and_then(|(_, result)| result.as_ref().ok());
        egui::ScrollArea::vertical()
            .id_salt(("run-graph", self.task.as_str(), self.run.as_str()))
            .max_height((ui.ctx().screen_rect().height() * 0.23).clamp(75.0, 185.0))
            .show(ui, |ui| view::show(ui, run, details));
        if self.pending.is_some() {
            ui.small("Loading graph details…");
        }
        if let Some((_, Err(error))) = self
            .received
            .as_ref()
            .filter(|(saved, _)| *saved == revision)
        {
            ui.small("Graph details are unavailable.")
                .on_hover_text(error.to_string());
            if ui.small_button("Retry graph").clicked() {
                self.received = None;
            }
        }
    }

    fn receive(&mut self) {
        let Some((key, receiver)) = &self.pending else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("Graph lookup worker stopped."))
            }
        };
        self.received = Some((*key, result));
        self.pending = None;
    }
}

fn request_details(
    ctx: egui::Context,
    operation: Operation,
    paths: AppPaths,
) -> Result<mpsc::Receiver<Result<Details>>> {
    let (send, receive) = mpsc::channel();
    std::thread::Builder::new()
        .name("menda-run-graph".into())
        .spawn(move || {
            let result = super::super::runtime().and_then(|runtime| {
                runtime.block_on(async {
                    let ResponseBody::RunGraph {
                        workflow,
                        observations,
                    } = client::request_existing(&paths, operation).await?
                    else {
                        bail!("Expected run graph details.");
                    };
                    Ok(Details {
                        workflow,
                        observations,
                    })
                })
            });
            let _ = send.send(result);
            ctx.request_repaint();
        })?;
    Ok(receive)
}
