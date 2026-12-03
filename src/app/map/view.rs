//! The shared map widget and its native window.

use std::fmt;

use anyhow::Result;
use eframe::egui::{self, Align2, Color32, Context, Frame, RichText, Ui};

use super::canvas::{Camera, status_color};
use super::scene::{SceneTerritory, Task, Territory, World};
use crate::core::layout::HexCell;

const MUTED: Color32 = Color32::from_rgb(155, 174, 165);

/// Open a native Menda window.
///
/// # Errors
///
/// Returns an error if the application or native renderer cannot start.
pub fn run_window(create: eframe::AppCreator<'_>) -> Result<()> {
    eframe::run_native(
        "Menda",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1280.0, 825.0])
                .with_min_inner_size([700.0, 520.0]),
            renderer: eframe::Renderer::Wgpu,
            ..Default::default()
        },
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            install_fonts(&cc.egui_ctx);
            create(cc)
        }),
    )
    .map_err(|error| anyhow::anyhow!("opening the native map: {error}"))
}

/// Add the Phosphor icon font after the default text fonts.
pub(in crate::app) fn install_fonts(ctx: &Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
}

/// A native map, its camera, and its selection.
pub struct Map {
    pub(in crate::app) world: World,
    pub(in crate::app) selected: Option<HexCell>,
    camera: Camera,
}

impl fmt::Debug for Map {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Map")
            .field("territories", &self.world.projects.len())
            .field("tasks", &self.world.tasks.len())
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

impl Map {
    /// Build a map from territories supplied by the caller.
    ///
    /// # Errors
    ///
    /// Returns an error if any hex is out of bounds or used twice.
    /// A task can use the anchor hex of its own territory.
    pub fn new(territories: Vec<SceneTerritory>) -> Result<Self> {
        Ok(Self::from_world(World::from_territories(territories)?))
    }

    pub(in crate::app) fn from_world(world: World) -> Self {
        Self {
            camera: Camera::new(&world),
            world,
            selected: None,
        }
    }

    /// Draw the canvas and return the clicked hex, without changing the selection.
    ///
    /// Pass the elapsed time in seconds to animate selected and running tasks.
    pub fn draw(&mut self, ctx: &Context, animation_time: Option<f64>) -> Option<HexCell> {
        let canvas = egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                self.camera
                    .show(ui, &self.world, self.selected, animation_time)
            });
        self.camera.show_minimap(ctx, &self.world);
        canvas.inner
    }

    /// Change the selected hex and request a redraw.
    pub fn select(&mut self, ctx: &Context, cell: Option<HexCell>) {
        if self.selected != cell {
            self.selected = cell;
            ctx.request_repaint();
        }
    }

    /// Show the current selection in the standard map details panel.
    pub fn show_details(&self, ctx: &Context) {
        if let Some(cell) = self.selected {
            task_panel(ctx, |ui| self.selection(cell).show(ui));
        }
    }

    pub(in crate::app) fn selection(&self, cell: HexCell) -> Selection<'_> {
        let tile = self.world.tiles.get(&cell);
        let owner = tile
            .map(|tile| tile.project)
            .or_else(|| self.world.reserves.get(&cell).copied());
        let Some(owner) = owner else {
            return Selection::Empty(cell);
        };
        let project = &self.world.projects[owner];
        match tile.and_then(|tile| tile.task) {
            Some(index) => Selection::Task(project, &self.world.tasks[index]),
            None => Selection::Territory {
                project,
                anchor: tile.is_some(),
            },
        }
    }

    pub(in crate::app) fn selected_task_id(&self) -> Option<&str> {
        let Selection::Task(_, task) = self.selection(self.selected?) else {
            return None;
        };
        task.id.as_deref()
    }
}

pub(in crate::app) enum Selection<'a> {
    Empty(HexCell),
    Territory {
        project: &'a Territory,
        anchor: bool,
    },
    Task(&'a Territory, &'a Task),
}

impl Selection<'_> {
    pub(in crate::app) fn show(&self, ui: &mut Ui) {
        self.show_with_task_name(ui, |ui, name| {
            ui.heading(name);
        });
    }

    pub(in crate::app) fn show_with_task_name(
        &self,
        ui: &mut Ui,
        show_name: impl FnOnce(&mut Ui, &str),
    ) {
        match self {
            Self::Empty((q, r)) => {
                ui.heading("Empty hex");
                ui.label(format!("{q}, {r}"));
            }
            Self::Territory { project, anchor } => {
                ui.heading(&project.name);
                ui.label(if *anchor {
                    "Project hex"
                } else {
                    "Reserved hex"
                });
            }
            Self::Task(project, task) => {
                ui.label(
                    RichText::new(project.name.to_uppercase())
                        .color(Color32::WHITE)
                        .strong(),
                );
                show_name(ui, &task.title);
                ui.label(
                    RichText::new(format!("Task status · {}", task.activity.kind.label()))
                        .color(status_color(task.activity.kind)),
                );
                if let Some(detail) = &task.activity.detail {
                    ui.label(detail);
                }
                if !task.objective.is_empty() {
                    ui.label(&task.objective);
                }
                if let Some(name) = task.workspace.file_name() {
                    ui.label(
                        RichText::new(name.to_string_lossy())
                            .small()
                            .monospace()
                            .color(MUTED),
                    )
                    .on_hover_text(task.workspace.display().to_string());
                }
            }
        }
    }
}

const TASK_MENU_WIDTH: f32 = 322.0;
const TASK_MENU_MAX_WIDTH: f32 = 760.0;
const TASK_MENU_MIN_SIZE: [f32; 2] = [300.0, 64.0];
const TASK_MENU_FALLBACK_HEIGHT: f32 = 240.0;
const PANEL_GAP: f32 = 18.0;
const PANEL_MARGIN: i8 = 14;
const PANEL_STROKE: f32 = 1.0;

fn panel_frame() -> Frame {
    Frame::new()
        .fill(Color32::BLACK)
        .corner_radius(4)
        .inner_margin(PANEL_MARGIN)
        .stroke((PANEL_STROKE, Color32::from_gray(52)))
        .shadow(egui::Shadow {
            offset: [0, 5],
            blur: 20,
            spread: 2,
            color: Color32::from_black_alpha(130),
        })
}

pub(in crate::app) fn terminal_panel(ctx: &Context, contents: impl FnOnce(&mut Ui)) {
    egui::Area::new(egui::Id::new("task-command"))
        .anchor(Align2::RIGHT_BOTTOM, [-PANEL_GAP, -PANEL_GAP])
        .order(egui::Order::Foreground)
        .movable(false)
        .show(ctx, |ui| {
            panel_frame().show(ui, contents);
        });
}

#[derive(Clone, Copy, Debug, Default)]
struct TaskMenuFit {
    content: Option<f32>,
    user_height: bool,
}

pub(in crate::app) fn task_panel(ctx: &Context, contents: impl FnOnce(&mut Ui)) {
    let id = task_menu_id();
    let fit_id = id.with("fit");
    let screen = ctx.screen_rect();
    let chrome = egui::Vec2::splat(2.0 * (f32::from(PANEL_MARGIN) + PANEL_STROKE));
    let max = (screen.size() - chrome).min(egui::vec2(TASK_MENU_MAX_WIDTH, f32::INFINITY));
    let mut fit: TaskMenuFit = ctx.data(|data| data.get_temp(fit_id)).unwrap_or_default();
    fit.user_height |= height_edge_dragged(ctx, egui::LayerId::new(egui::Order::Foreground, id));
    let height = fit
        .content
        .unwrap_or(TASK_MENU_FALLBACK_HEIGHT)
        .min((max.y - 2.0 * PANEL_GAP).max(0.0));
    let size = egui::vec2(TASK_MENU_WIDTH, height);
    let mut window = egui::Window::new("Task menu")
        .id(id)
        .title_bar(false)
        .collapsible(false)
        .order(egui::Order::Foreground)
        .frame(panel_frame())
        .movable(true)
        .resizable(true)
        .constrain(true)
        .min_size(TASK_MENU_MIN_SIZE)
        .max_size(max)
        .default_size(size)
        .default_pos(screen.max - size - chrome - egui::Vec2::splat(PANEL_GAP))
        .vscroll(true)
        .drag_to_scroll(false);
    if !fit.user_height {
        window = window.min_height(height).max_height(height);
        let outer = height + chrome.y;
        if let Some(last) = ctx.memory(|memory| memory.area_rect(id))
            && (last.height() - outer).abs() > 0.5
        {
            // `clamp` would panic when the screen is shorter than the frame.
            let top = (last.bottom() - outer)
                .min(screen.bottom() - outer)
                .max(screen.top());
            // `Area::begin` clamps with the last frame's size. The wider limit keeps a shrinking menu's bottom edge.
            let mut constraint = screen;
            constraint.max.y += last.height();
            window = window
                .current_pos([last.left(), top])
                .constrain_to(constraint);
        }
    }
    window.show(ctx, |ui| {
        let content = ui.vertical(contents).response.rect.height();
        if fit.content.is_none_or(|last| (last - content).abs() > 0.5) {
            fit.content = Some(content);
            ui.ctx().request_repaint();
        }
    });
    ctx.data_mut(|data| data.insert_temp(fit_id, fit));
}

/// Copies the private edge IDs of `resize_interaction` in egui 0.31 `containers/window.rs`.
fn height_edge_dragged(ctx: &Context, layer: egui::LayerId) -> bool {
    let edge = egui::Id::new(layer).with("edge_drag");
    [
        "top",
        "bottom",
        "left_top",
        "right_top",
        "left_bottom",
        "right_bottom",
    ]
    .into_iter()
    .any(|side| ctx.is_being_dragged(edge.with(side)))
}

pub(in crate::app) fn task_menu_id() -> egui::Id {
    egui::Id::new("task-menu")
}
