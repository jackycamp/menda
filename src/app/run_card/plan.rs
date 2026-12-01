//! Fetch the current plan when its feed ID changes. Keep terminal output visible below it.
use crate::app::plan_graph::{graph, layout};
use crate::core::task_plan::SavedPlan;
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;
use anyhow::{Result, bail};
use eframe::egui::{self, Ui, vec2};
use std::sync::mpsc;

type Load = Result<Option<SavedPlan>>;
#[derive(Default)]
pub(super) struct Section {
    key: Option<(String, i64)>,
    loading: Option<mpsc::Receiver<Load>>,
    result: Option<Load>,
    expanded: bool,
}
impl Section {
    pub(super) fn show(&mut self, ui: &mut Ui, id: &str, latest: Option<i64>, paths: &AppPaths) {
        let Some(latest) = latest else {
            *self = Self::default();
            return;
        };
        if self
            .key
            .as_ref()
            .is_none_or(|(task, revision)| task != id || *revision != latest)
        {
            let keep_window =
                self.expanded && self.key.as_ref().is_some_and(|(task, _)| task == id);
            *self = Self {
                key: Some((id.to_owned(), latest)),
                expanded: keep_window,
                ..Self::default()
            };
            match load(ui.ctx().clone(), id.to_owned(), paths.clone()) {
                Ok(rx) => self.loading = Some(rx),
                Err(error) => self.result = Some(Err(error)),
            }
        }
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Ok(result) => self.result = Some(result),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.result = Some(Err(anyhow::anyhow!("Plan worker stopped")))
                }
            }
            self.loading = None;
        }
        let Some(result) = &self.result else { return };
        let saved = match result {
            Ok(Some(plan)) if !plan.plan.steps.is_empty() => plan,
            Ok(_) => return,
            Err(error) => {
                ui.colored_label(egui::Color32::LIGHT_RED, format!("Plan: {error:#}"));
                if ui.small_button("Retry plan").clicked() {
                    self.key = None;
                }
                return;
            }
        };
        let plan = &saved.plan;
        let layers = layout(&plan.steps);
        let header = format!(
            "Plan · revision {} · 0/{} done",
            saved.revision,
            plan.steps.len()
        );
        let state = egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            ui.make_persistent_id(("plan", id)),
            true,
        );
        state
            .show_header(ui, |ui| {
                ui.strong(&header);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Expand").clicked() {
                        self.expanded = true;
                    }
                });
            })
            .body(|ui| {
                egui::ScrollArea::both()
                    .id_salt(("graph", id))
                    .max_height(240.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| graph(ui, plan, &layers, vec2(96.0, 30.0), "panel"));
            });
        egui::Window::new(header)
            .id(egui::Id::new(("expanded-plan", id)))
            .open(&mut self.expanded)
            .default_size(vec2(720.0, 480.0))
            .show(ui.ctx(), |ui| {
                egui::ScrollArea::both().show(ui, |ui| {
                    graph(ui, plan, &layers, vec2(180.0, 40.0), "expanded")
                });
            });
    }
}
fn load(ctx: egui::Context, id: String, paths: AppPaths) -> Result<mpsc::Receiver<Load>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("menda-task-plan".into())
        .spawn(move || {
            let result = crate::app::runtime().and_then(|runtime| {
                runtime.block_on(async {
                    let ResponseBody::TaskWorkflows { workflows, .. } = client::request_existing(
                        &paths,
                        Operation::GetTaskWorkflows { id, before: None },
                    )
                    .await?
                    else {
                        bail!("Expected task workflows")
                    };
                    Ok(workflows.into_iter().next())
                })
            });
            let _ = tx.send(result);
            ctx.request_repaint();
        })?;
    Ok(rx)
}
