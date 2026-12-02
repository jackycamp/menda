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
/// The plan state of one task. A task change resets it.
#[derive(Default)]
struct TaskPlan {
    task: String,
    requested: Option<Markers>,
    loading: Option<mpsc::Receiver<Load>>,
    result: Option<Load>,
    expanded: bool,
}
pub(super) struct Section {
    plan: TaskPlan,
    /// The user keeps this height for all tasks in the session.
    graph_height: f32,
}
impl Default for Section {
    fn default() -> Self {
        Self {
            plan: TaskPlan::default(),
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
            self.plan = TaskPlan::default();
            return;
        };
        if self.plan.task != id {
            self.plan = TaskPlan {
                task: id.to_owned(),
                ..TaskPlan::default()
            };
        }
        if let Some(rx) = &self.plan.loading {
            let reply = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err(anyhow::anyhow!("Plan worker stopped")))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(result) = reply {
                self.plan.result = Some(result);
                self.plan.loading = None;
            }
        }
        if self.plan.loading.is_none() && self.plan.requested != Some(latest) {
            self.plan.requested = Some(latest);
            match load(ui.ctx().clone(), id.to_owned(), paths.clone()) {
                Ok(rx) => self.plan.loading = Some(rx),
                Err(error) => self.plan.result = Some(Err(error)),
            }
        }
        let Some(result) = &self.plan.result else {
            return;
        };
        let view = match result {
            Ok(Some(plan)) if !plan.graph.workflow.plan.steps.is_empty() => plan,
            Ok(_) => return,
            Err(error) => {
                ui.colored_label(egui::Color32::LIGHT_RED, format!("Plan: {error:#}"));
                if ui.small_button("Retry plan").clicked() {
                    self.plan.requested = None;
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
                        self.plan.expanded = true;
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
                let tallest = (ui.ctx().screen_rect().height() * 0.8).max(MIN_GRAPH_HEIGHT);
                let target = self.graph_height.min(tallest);
                // The minimum keeps the graph height when the task menu is short.
                // The task menu then scrolls. A short graph still fits its content.
                let shown = egui::ScrollArea::both()
                    .id_salt(("graph", id))
                    .max_height(target)
                    .min_scrolled_height(target)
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
                // The viewport is taller than a short graph. Use the height on the screen.
                let shown = shown.inner_rect.height().min(shown.content_size.y);
                let mut height = shown;
                let handle = graph_handle_id(id);
                if height_handle(ui, handle, &mut height, MIN_GRAPH_HEIGHT..=tallest).dragged()
                    // A short graph shows less than the kept height. Keep that height
                    // unless the user drags the handle above the graph content.
                    && (height < shown || shown >= target - 0.5)
                {
                    self.graph_height = height;
                }
            });
        egui::Window::new(header)
            .id(egui::Id::new(("expanded-plan", id)))
            .open(&mut self.plan.expanded)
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
/// The stable ID of the inline graph height handle for a task.
fn graph_handle_id(task: &str) -> egui::Id {
    egui::Id::new(("plan-graph-handle", task))
}
/// Draw a full-width strip that changes `height` when the user drags it.
///
/// The `range` must not be empty. The stable `id` keeps a drag alive when the
/// content above the strip changes.
fn height_handle(
    ui: &mut Ui,
    id: egui::Id,
    height: &mut f32,
    range: RangeInclusive<f32>,
) -> Response {
    debug_assert!(!range.is_empty(), "empty height range {range:?}");
    let size = vec2(ui.available_width(), HANDLE_HEIGHT);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let response = ui
        .interact(rect, id, Sense::drag())
        .on_hover_cursor(CursorIcon::ResizeVertical);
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
    use crate::app::map::task_panel;
    use crate::core::task_plan::{Plan, SavedPlan, Step};
    use eframe::egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect};

    const LATEST: Markers = (1, None);

    fn press(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn screen(size: egui::Vec2, events: Vec<Event>) -> RawInput {
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events,
            ..Default::default()
        }
    }

    /// Where a test shows the plan section.
    #[derive(Clone, Copy)]
    enum Host {
        /// A central panel with no height limit.
        Panel,
        /// The task menu, below 300 points of other content.
        TaskMenu,
    }

    /// One plan section in its own egui context.
    struct Harness {
        ctx: Context,
        _directory: tempfile::TempDir,
        paths: AppPaths,
        section: Section,
        task: &'static str,
        latest: Option<Markers>,
        size: egui::Vec2,
        host: Host,
        /// The top of the section in the last frame.
        top: f32,
    }

    impl Harness {
        fn new(steps: usize, size: egui::Vec2, host: Host) -> Self {
            let directory = tempfile::tempdir().expect("private plan data");
            let paths = AppPaths::prepare(&directory.path().join("data")).expect("plan paths");
            let mut harness = Self {
                ctx: Context::default(),
                _directory: directory,
                paths,
                section: loaded_section("task", steps),
                task: "task",
                latest: Some(LATEST),
                size,
                host,
                top: 0.0,
            };
            // New areas measure their size in the first frames.
            for _ in 0..4 {
                harness.frame(Vec::new());
            }
            harness
        }

        fn frame(&mut self, events: Vec<Event>) {
            let Self {
                ctx,
                paths,
                section,
                task,
                latest,
                host,
                top,
                ..
            } = self;
            let mut show = |ui: &mut Ui| {
                if let Host::TaskMenu = host {
                    ui.allocate_space(vec2(10.0, 300.0));
                }
                *top = ui.cursor().top();
                section.show(ui, task, *latest, paths);
            };
            let _ = ctx.run(screen(self.size, events), |ctx| match host {
                Host::Panel => {
                    egui::CentralPanel::default().show(ctx, |ui| show(ui));
                }
                Host::TaskMenu => task_panel(ctx, |ui| show(ui)),
            });
        }

        fn handle(&self) -> Rect {
            self.ctx
                .read_response(graph_handle_id(self.task))
                .expect("the plan graph has a height handle")
                .rect
        }

        /// The distance from the top of the section to the handle.
        fn handle_offset(&self) -> f32 {
            self.handle().top() - self.top
        }

        /// Drag the handle by `offset` in two steps.
        fn drag_handle(&mut self, offset: f32) {
            let from = self.handle().center();
            let to = from + vec2(0.0, offset);
            self.frame(vec![Event::PointerMoved(from)]);
            self.frame(vec![press(from, true)]);
            self.frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
            self.frame(vec![Event::PointerMoved(to)]);
            self.frame(vec![press(to, false)]);
            // A fitted task menu takes some frames to reach its new size and position.
            for _ in 0..4 {
                self.frame(Vec::new());
            }
        }
    }

    /// A plan section for `task` with a loaded chain of `steps` steps.
    fn loaded_section(task: &str, steps: usize) -> Section {
        let steps: Vec<Step> = (0..steps)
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
            plan: TaskPlan {
                task: task.into(),
                requested: Some(LATEST),
                result: Some(Ok(Some(View { graph, layers }))),
                ..TaskPlan::default()
            },
            ..Section::default()
        }
    }

    /// Run one frame with a handle in a 400 by 400 screen.
    fn handle_frame(ctx: &Context, id: egui::Id, height: &mut f32, events: Vec<Event>) {
        let _ = ctx.run(screen(vec2(400.0, 400.0), events), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                height_handle(ui, id, height, 80.0..=300.0);
            });
        });
    }

    #[test]
    fn dragging_the_height_handle_changes_the_height_within_its_range() {
        let ctx = Context::default();
        let id = egui::Id::new("handle");
        let mut height = 100.0;
        handle_frame(&ctx, id, &mut height, Vec::new());
        let start = ctx
            .read_response(id)
            .expect("the handle is shown")
            .rect
            .center();
        handle_frame(&ctx, id, &mut height, vec![Event::PointerMoved(start)]);
        handle_frame(&ctx, id, &mut height, vec![press(start, true)]);
        for (offset, expected, message) in [
            (50.0, 150.0, "the height follows the pointer"),
            (400.0, 300.0, "the height stops at the maximum"),
            (-400.0, 80.0, "the height stops at the minimum"),
        ] {
            let pointer = Event::PointerMoved(start + vec2(0.0, offset));
            handle_frame(&ctx, id, &mut height, vec![pointer]);
            assert_eq!(height, expected, "{message}");
        }
    }

    #[test]
    fn the_inline_graph_keeps_its_height_below_other_task_menu_content() {
        let size = vec2(1200.0, 810.0);
        let expected = Harness::new(12, size, Host::Panel).handle_offset();
        let mut menu = Harness::new(12, size, Host::TaskMenu);
        let shown = menu.handle_offset();
        assert!(
            (shown - expected).abs() < 1.0,
            "the graph keeps its height in the task menu: {shown} against {expected}"
        );

        menu.drag_handle(100.0);
        let grown = menu.handle_offset();
        assert!(
            (grown - expected - 100.0).abs() < 1.0,
            "the graph grows with the handle: {grown} against {expected}"
        );
        assert_eq!(menu.section.graph_height, GRAPH_HEIGHT + 100.0);
    }

    #[test]
    fn the_inline_graph_height_stays_within_its_limits_and_session() {
        let mut harness = Harness::new(32, vec2(400.0, 800.0), Host::Panel);
        harness.drag_handle(-1000.0);
        assert_eq!(harness.section.graph_height, MIN_GRAPH_HEIGHT);
        harness.drag_handle(1000.0);
        // The tallest graph is 0.8 of the 800-point screen.
        assert_eq!(harness.section.graph_height, 640.0);

        harness.latest = None;
        harness.frame(Vec::new());
        harness.task = "other task";
        harness.latest = Some(LATEST);
        harness.frame(Vec::new());
        assert_eq!(harness.section.plan.task, "other task");
        assert_eq!(
            harness.section.graph_height, 640.0,
            "the height outlasts the plan"
        );
    }

    #[test]
    fn a_short_graph_keeps_the_height_until_the_user_drags_above_it() {
        let mut harness = Harness::new(2, vec2(400.0, 800.0), Host::Panel);
        harness.drag_handle(20.0);
        assert_eq!(
            harness.section.graph_height, GRAPH_HEIGHT,
            "a drag below a short graph"
        );
        harness.drag_handle(-20.0);
        assert!(
            harness.section.graph_height < GRAPH_HEIGHT - 100.0,
            "a drag above a short graph sets the height: {}",
            harness.section.graph_height
        );
    }

    #[test]
    fn the_expanded_graph_covers_the_task_menu() {
        let mut harness = Harness::new(12, vec2(800.0, 600.0), Host::TaskMenu);
        harness.section.plan.expanded = true;
        for _ in 0..4 {
            harness.frame(Vec::new());
        }
        let expanded = egui::Id::new(("expanded-plan", "task"));
        let rect = |id| {
            harness
                .ctx
                .memory(|memory| memory.area_rect(id))
                .expect("the window is shown")
        };
        let overlap = rect(expanded).intersect(rect(crate::app::map::task_menu_id()));
        assert!(overlap.is_positive(), "the windows overlap: {overlap:?}");
        assert_eq!(
            harness.ctx.layer_id_at(overlap.center()),
            Some(egui::LayerId::new(egui::Order::Foreground, expanded)),
            "the expanded plan is drawn above the task menu"
        );
    }
}
