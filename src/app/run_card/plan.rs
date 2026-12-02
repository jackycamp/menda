//! Fetch the current plan when its feed ID changes. Keep terminal output visible below it.
use crate::app::plan_graph::{graph, layout};
use crate::core::task_plan::{Graph, StepState};
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;
use anyhow::{Result, bail};
use eframe::egui::{self, Color32, CursorIcon, Response, Sense, Stroke, Ui, vec2};
use std::ops::RangeInclusive;
use std::sync::mpsc;

struct View {
    graph: Graph,
    layers: Vec<Vec<usize>>,
}
type Load = Result<Option<View>>;
type Markers = (i64, Option<i64>);
/// Height of the inline plan graph before the user resizes it.
const GRAPH_HEIGHT: f32 = 240.0;
/// Smallest height of the inline plan graph.
const MIN_GRAPH_HEIGHT: f32 = 80.0;
/// Height of the strip that resizes the inline plan graph.
const HANDLE_HEIGHT: f32 = 8.0;
pub(super) struct Section {
    task: String,
    requested: Option<Markers>,
    loading: Option<mpsc::Receiver<Load>>,
    result: Option<Load>,
    expanded: bool,
    /// The user keeps this height for all tasks in the session.
    graph_height: f32,
}
impl Default for Section {
    fn default() -> Self {
        Self {
            task: String::new(),
            requested: None,
            loading: None,
            result: None,
            expanded: false,
            graph_height: GRAPH_HEIGHT,
        }
    }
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
            *self = Self {
                graph_height: self.graph_height,
                ..Self::default()
            };
            return;
        };
        if self.task != id {
            *self = Self {
                task: id.to_owned(),
                graph_height: self.graph_height,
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
                let shown = egui::ScrollArea::both()
                    .id_salt(("graph", id))
                    .max_height(self.graph_height)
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
                    })
                    .inner_rect;
                // Start from the visible height so that a short graph responds at once.
                let mut height = shown.height();
                let tallest = (ui.ctx().screen_rect().height() * 0.8).max(MIN_GRAPH_HEIGHT);
                if height_handle(ui, &mut height, MIN_GRAPH_HEIGHT..=tallest).dragged() {
                    self.graph_height = height;
                }
            });
        egui::Window::new(header)
            .id(egui::Id::new(("expanded-plan", id)))
            .open(&mut self.expanded)
            // The task menu is a foreground window. Keep this window above it.
            .order(egui::Order::Foreground)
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
/// Draw a full-width strip that changes `height` when the user drags it.
fn height_handle(ui: &mut Ui, height: &mut f32, range: RangeInclusive<f32>) -> Response {
    let size = vec2(ui.available_width(), HANDLE_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::drag());
    let response = response.on_hover_cursor(CursorIcon::ResizeVertical);
    if response.dragged() {
        *height = (*height + response.drag_delta().y).clamp(*range.start(), *range.end());
    }
    let gray = if response.hovered() || response.dragged() {
        120
    } else {
        70
    };
    let line = egui::Rect::from_center_size(rect.center(), vec2(32.0, 0.0));
    ui.painter().hline(
        line.x_range(),
        rect.center().y,
        Stroke::new(2.0, Color32::from_gray(gray)),
    );
    response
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::task_plan::{Plan, SavedPlan, Step};
    use eframe::egui::{
        Context, Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape,
    };

    fn press(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    /// Run one frame with the handle in a 400 by 400 screen and return the handle rect.
    fn frame(ctx: &Context, height: &mut f32, events: Vec<Event>) -> Rect {
        let mut handle = Rect::NOTHING;
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 400.0))),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    handle = height_handle(ui, height, 80.0..=300.0).rect;
                });
            },
        );
        handle
    }

    #[test]
    fn dragging_the_height_handle_changes_the_height_within_its_range() {
        let ctx = Context::default();
        let mut height = 100.0;
        let start = frame(&ctx, &mut height, Vec::new()).center();
        frame(&ctx, &mut height, vec![Event::PointerMoved(start)]);
        frame(&ctx, &mut height, vec![press(start, true)]);
        let moved = |offset: f32| vec![Event::PointerMoved(start + vec2(0.0, offset))];
        frame(&ctx, &mut height, moved(50.0));
        assert_eq!(height, 150.0, "the height follows the pointer");
        frame(&ctx, &mut height, moved(400.0));
        assert_eq!(height, 300.0, "the height stops at the maximum");
        frame(&ctx, &mut height, moved(-400.0));
        assert_eq!(height, 80.0, "the height stops at the minimum");
    }

    /// Find the center of the plan graph height handle in a frame.
    fn handle_center(output: &FullOutput) -> Pos2 {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                Shape::LineSegment { points, stroke }
                    if stroke.width == 2.0 && (points[1].x - points[0].x - 32.0).abs() < 0.5 =>
                {
                    Some(points[0].lerp(points[1], 0.5))
                }
                _ => None,
            })
            .expect("the plan graph has a height handle")
    }

    const LATEST: Markers = (1, None);

    /// A plan section for `task` with a loaded 12-step chain.
    fn loaded_section(task: &str) -> Section {
        let steps: Vec<Step> = (0..12)
            .map(|n| Step {
                id: format!("s{n}"),
                name: format!("Step {n}"),
                depends_on: (n > 0).then(|| format!("s{}", n - 1)).into_iter().collect(),
            })
            .collect();
        let layers = layout(&steps);
        let graph = Graph {
            workflow: SavedPlan {
                revision: 1,
                id: 1,
                run_id: "run".into(),
                reported_at: 0,
                plan: Plan { steps },
            },
            states: Default::default(),
        };
        Section {
            task: task.into(),
            requested: Some(LATEST),
            result: Some(Ok(Some(View { graph, layers }))),
            ..Section::default()
        }
    }

    /// Run one frame with the section for `task` in a 400 by 800 screen.
    fn section_frame(
        ctx: &Context,
        section: &mut Section,
        task: &str,
        paths: &AppPaths,
        events: Vec<Event>,
    ) -> FullOutput {
        ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 800.0))),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    section.show(ui, task, Some(LATEST), paths);
                });
            },
        )
    }

    #[test]
    fn the_inline_graph_keeps_a_dragged_height_for_other_tasks() {
        let directory = tempfile::tempdir().expect("private plan data");
        let paths = AppPaths::prepare(&directory.path().join("data")).expect("plan paths");
        let mut section = loaded_section("task");
        let ctx = Context::default();
        let mut frame = |events| section_frame(&ctx, &mut section, "task", &paths, events);
        frame(Vec::new());
        let start = handle_center(&frame(Vec::new()));
        let end = start - vec2(0.0, 100.0);
        frame(vec![Event::PointerMoved(start)]);
        frame(vec![press(start, true)]);
        frame(vec![Event::PointerMoved(end)]);
        frame(vec![press(end, false)]);
        let resized = handle_center(&frame(Vec::new()));
        assert!(
            (resized.y - end.y).abs() < 1.0,
            "the graph shrinks with the handle: {start:?} to {resized:?}"
        );
        assert_eq!(section.graph_height, GRAPH_HEIGHT - 100.0);

        section_frame(&ctx, &mut section, "other task", &paths, Vec::new());
        assert_eq!(section.task, "other task");
        assert_eq!(
            section.graph_height,
            GRAPH_HEIGHT - 100.0,
            "another task keeps the height"
        );
    }

    #[test]
    fn the_expanded_graph_opens_in_the_foreground_order() {
        let directory = tempfile::tempdir().expect("private plan data");
        let paths = AppPaths::prepare(&directory.path().join("data")).expect("plan paths");
        let mut section = loaded_section("task");
        section.expanded = true;
        let ctx = Context::default();
        section_frame(&ctx, &mut section, "task", &paths, Vec::new());
        let expanded = egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new(("expanded-plan", "task")),
        );
        assert!(
            ctx.memory(|memory| memory.areas().visible_last_frame(&expanded)),
            "the expanded plan is not hidden below the task menu"
        );
    }
}
