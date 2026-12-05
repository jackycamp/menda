//! Main map canvas and selection details.

use std::fmt;

use anyhow::Result;
use eframe::egui::{self, Color32, Context, Frame, RichText, Ui};

use super::canvas::{Camera, status_color};
use super::scene::{MapTask, SceneTerritory, Territory, World};
use crate::app::{draw_map_and_minimap, task_menu};
use crate::core::layout::HexCell;

const MUTED: Color32 = Color32::from_rgb(155, 174, 165);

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

    /// Draw the canvas and minimap. Return the clicked canvas hex without selecting it.
    ///
    /// Pass the elapsed time in seconds to animate selected and running tasks.
    pub fn draw(&mut self, ctx: &Context, animation_time: Option<f64>) -> Option<HexCell> {
        draw_map_and_minimap(self, ctx, animation_time)
    }

    pub(in crate::app) fn draw_canvas(
        &mut self,
        ctx: &Context,
        animation_time: Option<f64>,
    ) -> Option<HexCell> {
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                self.camera
                    .show(ui, &self.world, self.selected, animation_time)
            })
            .inner
    }

    pub(in crate::app) fn viewpoint(&self) -> (egui::Vec2, f32) {
        self.camera.viewpoint()
    }

    pub(in crate::app) fn recenter(&mut self, center: egui::Vec2) {
        self.camera.recenter(center);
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
            task_menu::panel::show(ctx, |ui| self.selection(cell).show(ui));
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
    Task(&'a Territory, &'a MapTask),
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
