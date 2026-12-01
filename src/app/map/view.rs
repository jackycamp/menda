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
            create(cc)
        }),
    )
    .map_err(|error| anyhow::anyhow!("opening the native map: {error}"))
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
        self.camera
            .show_minimap(ctx, &self.world, canvas.response.rect);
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
            selection_panel(ctx, |ui| {
                ui.set_width(322.0);
                self.selection(cell).show(ui);
            });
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

pub(in crate::app) fn selection_panel(ctx: &Context, contents: impl FnOnce(&mut Ui)) {
    egui::Area::new(egui::Id::new("task-command"))
        .anchor(Align2::RIGHT_BOTTOM, [-18.0, -18.0])
        .order(egui::Order::Foreground)
        .movable(false)
        .show(ctx, |ui| {
            Frame::new()
                .fill(Color32::BLACK)
                .corner_radius(4)
                .inner_margin(14)
                .stroke((1.0, Color32::from_gray(52)))
                .shadow(egui::Shadow {
                    offset: [0, 5],
                    blur: 20,
                    spread: 2,
                    color: Color32::from_black_alpha(130),
                })
                .show(ui, contents);
        });
}
