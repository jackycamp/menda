//! Fetch the current plan when its feed ID changes. Keep terminal output visible below it.
use crate::app::plan_graph::{graph, layout};
use crate::core::task_plan::{Graph, StepState};
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;
use anyhow::{Result, bail};
use eframe::egui::{self, Ui, vec2};
use std::sync::mpsc;

struct View {
    graph: Graph,
    layers: Vec<Vec<usize>>,
}
type Load = Result<Option<View>>;
type Markers = (i64, Option<i64>);
#[derive(Default)]
pub(super) struct Section {
    task: String,
    requested: Option<Markers>,
    loading: Option<mpsc::Receiver<Load>>,
    result: Option<Load>,
    expanded: bool,
}
impl Section {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        id: &str,
        latest: Option<Markers>,
        paths: &AppPaths,
    ) {
        let Some(latest) = latest else {
            *self = Self::default();
            return;
        };
        if self.task != id {
            *self = Self {
                task: id.to_owned(),
                ..Self::default()
            };
        }
        if let Some(rx) = &self.loading {
            let reply = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err(anyhow::anyhow!("Plan worker stopped")))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(result) = reply {
                self.result = Some(result);
                self.loading = None;
            }
        }
        if self.loading.is_none() && self.requested != Some(latest) {
            self.requested = Some(latest);
            match load(ui.ctx().clone(), id.to_owned(), paths.clone()) {
                Ok(rx) => self.loading = Some(rx),
                Err(error) => self.result = Some(Err(error)),
            }
        }
        let Some(result) = &self.result else { return };
        let view = match result {
            Ok(Some(plan)) if !plan.graph.workflow.plan.steps.is_empty() => plan,
            Ok(_) => return,
            Err(error) => {
                ui.colored_label(egui::Color32::LIGHT_RED, format!("Plan: {error:#}"));
                if ui.small_button("Retry plan").clicked() {
                    self.requested = None;
                }
                return;
            }
        };
        let saved = &view.graph;
        let plan = &saved.workflow.plan;
        let done = saved
            .states
            .values()
            .filter(|s| **s == StepState::Done)
            .count();

        let header = format!(
            "Plan · revision {} · {done}/{} done",
            saved.workflow.revision,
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
                if let Some(step) = plan
                    .steps
                    .iter()
                    .find(|step| saved.states.get(&step.id) == Some(&StepState::Blocked))
                {
                    ui.colored_label(
                        egui::Color32::from_rgb(214, 165, 52),
                        format!("Waiting on you · {}", step.name),
                    );
                }
                egui::ScrollArea::both()
                    .id_salt(("graph", id))
                    .max_height(240.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        graph(
                            ui,
                            plan,
                            &saved.states,
                            &view.layers,
                            vec2(96.0, 30.0),
                            "panel",
                        )
                    });
            });
        egui::Window::new(header)
            .id(egui::Id::new(("expanded-plan", id)))
            .open(&mut self.expanded)
            .default_size(vec2(720.0, 480.0))
            .show(ui.ctx(), |ui| {
                egui::ScrollArea::both().show(ui, |ui| {
                    graph(
                        ui,
                        plan,
                        &saved.states,
                        &view.layers,
                        vec2(180.0, 40.0),
                        "expanded",
                    )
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
                    let ResponseBody::TaskPlan { graph } =
                        client::request_existing(&paths, Operation::GetTaskPlan { id }).await?
                    else {
                        bail!("Expected latest task plan")
                    };
                    graph
                        .map(|graph| {
                            graph.workflow.plan.validate()?;
                            let layers = layout(&graph.workflow.plan.steps);
                            Ok(View { graph, layers })
                        })
                        .transpose()
                })
            });
            let _ = tx.send(result);
            ctx.request_repaint();
        })?;
    Ok(rx)
}
