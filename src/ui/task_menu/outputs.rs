//! Outputs tab.

use std::sync::mpsc;

use anyhow::{Result, bail};
use eframe::egui::{self, Ui};

use crate::app_data::AppData;
use crate::core::task::output::{Output, SavedOutput};
use crate::ipc::{Operation, ResponseBody, client};

use super::Sessions;

const OUTPUTS_HEIGHT: f32 = 140.0;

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
    pub(super) task_id: String,
    before: Option<i64>,
    pending: Option<Load>,
    received: Option<(PageKey, Result<Page>)>,
}

impl Results {
    pub(super) fn new(task_id: String) -> Self {
        Self {
            task_id,
            before: None,
            pending: None,
            received: None,
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        latest: i64,
        app_data: &AppData,
        terminals: &mut Sessions,
    ) {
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
            match request(
                ui.ctx().clone(),
                self.task_id.clone(),
                key,
                app_data.clone(),
            ) {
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
                    .max_height(OUTPUTS_HEIGHT)
                    .min_scrolled_height(OUTPUTS_HEIGHT)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for output in &page.outputs {
                            show_output(ui, &self.task_id, output, app_data, terminals);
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
    app_data: AppData,
) -> Result<mpsc::Receiver<Result<Page>>> {
    let (send, receive) = mpsc::channel();
    std::thread::Builder::new()
        .name("menda-task-outputs".into())
        .spawn(move || {
            let result = super::super::runtime().and_then(|runtime| {
                runtime.block_on(async {
                    let ResponseBody::TaskOutputs { outputs, next } = client::request(
                        &app_data,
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
    app_data: &AppData,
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
                let path = file.path();
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy();
                let title = file
                    .line
                    .map_or_else(|| name.to_string(), |line| format!("{name}:{line}"));
                ui.label(format!("File · {title}"))
                    .on_hover_text(path.display().to_string());
                if ui.small_button("Open in Neovim").clicked() {
                    terminals.open_file(ui.ctx(), task_id, saved.id, app_data, title);
                }
            }
        }
        ui.add_space(4.0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::task_menu::show_panel as task_panel;
    use eframe::egui::{Context, Pos2, RawInput, Rect, vec2};

    fn list_height(in_menu: bool) -> f32 {
        let directory = tempfile::tempdir().expect("private output data");
        let app_data = AppData::prepare(&directory.path().join("data")).expect("output paths");
        let outputs = (0..20)
            .map(|id| SavedOutput {
                id,
                run_id: "run".into(),
                reported_at: 0,
                output: Output::Branch {
                    name: format!("branch-{id}"),
                },
            })
            .collect();
        let mut results = Results::new("task".into());
        results.received = Some((
            PageKey::Newest(1),
            Ok(Page {
                outputs,
                next: None,
            }),
        ));
        let mut terminals = Sessions::new(crate::config::Config::default().key_sequence_timeout);
        let ctx = Context::default();
        let mut height = 0.0;
        let mut show = |ui: &mut Ui| {
            if in_menu {
                ui.allocate_space(vec2(10.0, 600.0));
            }
            let top = ui.cursor().top();
            results.show(ui, 1, &app_data, &mut terminals);
            height = ui.cursor().top() - top;
        };
        for _ in 0..8 {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 810.0))),
                    ..Default::default()
                },
                |ctx| {
                    if in_menu {
                        task_panel(ctx, (0, 0), |ui, _| show(ui));
                    } else {
                        egui::CentralPanel::default().show(ctx, |ui| show(ui));
                    }
                },
            );
        }
        height
    }

    #[test]
    fn the_output_list_keeps_its_height_low_in_the_task_menu() {
        let expected = list_height(false);
        let shown = list_height(true);
        assert!(
            (shown - expected).abs() < 1.0,
            "the list keeps its height in the task menu: {shown} against {expected}"
        );
    }
}
