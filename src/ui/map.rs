//! The main map: Map, selection, hex cell -> screen point.

mod canvas;
mod cursor;
pub(super) mod forms;
mod keys;
mod marks;
pub(super) mod moves;
mod scene;

use std::fmt;

use anyhow::Result;
use eframe::egui::{self, Color32, Context, Frame, Rect, RichText, Ui, Vec2, vec2};

use crate::core::geom::MapView;
pub use crate::core::geom::{HexCell, neighbors};
#[cfg(test)]
pub(super) use canvas::{BLOCKED, CURSOR};
use canvas::{Camera, Outlines, status_color};
pub(super) use canvas::{StatusGroup, TITLE_TEXT};
use cursor::Cursor;
use keys::MapAction;
#[cfg(test)]
pub(super) use keys::bound_keys;
use scene::MapTask;

pub use super::window::run_window;
pub use scene::{SceneTask, SceneTerritory, Status};
pub(super) use scene::{Territory, World};

const MUTED: Color32 = Color32::from_rgb(155, 174, 165);

/// A native map, its camera, and its selection.
pub struct Map {
    pub(super) world: World,
    pub(super) selected: Option<HexCell>,
    cursor: Cursor,
    reveal_after_open: Option<PendingReveal>,
    camera: Camera,
    opens: u64,
    // The hex of the task that the keys move. The cursor is the target hex.
    moving: Option<HexCell>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TaskMove {
    pub(super) from: HexCell,
    pub(super) to: HexCell,
}

struct PendingReveal {
    cell: HexCell,
    due_pass: u64,
}

impl fmt::Debug for Map {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Map")
            .field("territories", &self.world.projects.len())
            .field("tasks", &self.world.tasks.len())
            .field("selected", &self.selected)
            .field("cursor", &self.cursor)
            .field("moving", &self.moving)
            .finish_non_exhaustive()
    }
}

impl Map {
    /// # Errors
    ///
    /// Returns an error if any hex is out of bounds or used twice, or if a
    /// link starts at a hex without a task or at its own task.
    /// A task can use the anchor hex of its own territory.
    pub fn new(territories: Vec<SceneTerritory>) -> Result<Self> {
        Ok(Self::from_world(World::from_territories(territories)?))
    }

    pub(super) fn from_world(world: World) -> Self {
        let start = world
            .projects
            .first()
            .map_or((0, 0), |project| project.anchor);
        Self {
            camera: Camera::new(&world),
            world,
            selected: None,
            cursor: Cursor {
                cell: start,
                shown: false,
            },
            reveal_after_open: None,
            opens: 0,
            moving: None,
        }
    }

    pub(super) fn draw_canvas(
        &mut self,
        ctx: &Context,
        animation_time: Option<f64>,
    ) -> Option<HexCell> {
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let outlines = Outlines {
                    selected: self.selected.filter(|_| self.moving.is_none()),
                    cursor: self.cursor.shown_cell(),
                    cursor_blocked: self.move_blocked(),
                };
                let carried = self.moving.map(|from| TaskMove {
                    from,
                    to: self.cursor.cell,
                });
                self.camera
                    .show(ui, &self.world, outlines, carried, animation_time)
            })
            .inner
    }

    pub(super) fn viewpoint(&self) -> (Vec2, f32) {
        self.camera.viewpoint()
    }

    pub(super) fn recenter(&mut self, center: Vec2) {
        self.camera.recenter(center);
    }

    pub(super) fn current_view(&self) -> Option<MapView> {
        let (center, scale) = self.camera.center_and_scale()?;
        Some(MapView {
            center: (center.x, center.y),
            scale,
            cursor: self.cursor.cell,
            cursor_shown: self.cursor.shown,
        })
    }

    pub(super) fn restore_view(&mut self, view: MapView) {
        if !view.is_valid() {
            return;
        }
        let (x, y) = view.center;
        self.camera.restore(vec2(x, y), view.scale);
        self.cursor = Cursor {
            cell: view.cursor,
            shown: view.cursor_shown,
        };
    }

    /// Change the selected hex and request a redraw.
    ///
    /// A selected hex also moves the keyboard cursor, but a hidden cursor stays hidden.
    pub fn select(&mut self, ctx: &Context, cell: Option<HexCell>) {
        if let Some(cell) = cell {
            self.cursor.cell = cell;
        }
        self.moving = self.moving.filter(|&from| Some(from) == cell);
        if self.selected != cell {
            self.selected = cell;
            ctx.request_repaint();
        }
    }

    /// Like [`Map::select`], but also make the hex's task the most recently opened task.
    pub fn open(&mut self, ctx: &Context, cell: HexCell) {
        self.select(ctx, Some(cell));
        if let Some(index) = self.world.tiles.get(&cell).and_then(|tile| tile.task) {
            self.opens += 1;
            self.world.tasks[index].last_opened = Some(self.opens);
        }
    }

    // Returns the move that an Enter on a free target hex asks for.
    pub(super) fn apply_keys(&mut self, ctx: &Context, panel: Option<Rect>) -> Option<TaskMove> {
        self.camera.view()?;
        if let Some(PendingReveal { cell, due_pass }) = self.reveal_after_open.take()
            && due_pass == ctx.cumulative_pass_nr()
            && self.selected == Some(cell)
        {
            self.reveal(cell, panel);
        }
        let actions = ctx.input_mut(|input| keys::take_actions(&mut input.events));
        let mut dropped = None;
        for action in actions {
            let step = self.apply(ctx, action, panel);
            dropped = step.or(dropped);
        }
        dropped
    }

    pub(super) fn start_move(&mut self) {
        if let Some(cell) = self.selected.filter(|&cell| self.world.has_task(cell)) {
            self.moving = Some(cell);
            self.cursor = Cursor { cell, shown: true };
        }
    }

    pub(super) fn cancel_move(&mut self) {
        if let Some(from) = self.moving.take() {
            self.cursor.cell = from;
        }
    }

    pub(super) fn is_moving(&self) -> bool {
        self.moving.is_some()
    }

    pub(super) fn move_blocked(&self) -> bool {
        let to = self.cursor.cell;
        self.moving
            .is_some_and(|from| to != from && !self.world.can_move_task(from, to))
    }

    fn drop_task(&mut self, from: HexCell) -> Option<TaskMove> {
        let to = self.cursor.cell;
        if to == from {
            self.moving = None;
            return None;
        }
        self.world
            .can_move_task(from, to)
            .then_some(TaskMove { from, to })
    }

    fn apply(&mut self, ctx: &Context, action: MapAction, panel: Option<Rect>) -> Option<TaskMove> {
        if let Some(from) = self.moving {
            match action {
                MapAction::Move(direction) => {
                    let cell = cursor::step(self.cursor.cell, direction);
                    self.cursor = Cursor { cell, shown: true };
                    self.reveal(cell, panel);
                    return None;
                }
                MapAction::Open => return self.drop_task(from),
                MapAction::Step(..) => return None,
                MapAction::Zoom(_) => {}
            }
        }
        let on_screen = self.camera.shows(self.cursor.cell);
        let wake = self.selected.is_none() && !(self.cursor.shown && on_screen);
        match action {
            MapAction::Move(_) | MapAction::Open if wake => {
                if !on_screen && let Some(center) = self.camera.center_hex() {
                    self.cursor.cell = center;
                }
                self.cursor.shown = true;
            }
            MapAction::Move(direction) => {
                self.go_to(ctx, cursor::step(self.cursor.cell, direction), panel);
            }
            MapAction::Open => {
                self.open(ctx, self.cursor.cell);
                self.reveal(self.cursor.cell, panel);
                self.reveal_after_open = Some(PendingReveal {
                    cell: self.cursor.cell,
                    due_pass: ctx.cumulative_pass_nr() + 1,
                });
            }
            MapAction::Zoom(zoom) => {
                let focus = self.cursor.shown_cell().filter(|_| on_screen);
                self.camera.zoom_step(zoom, focus);
            }
            MapAction::Step(order, step) => {
                if let Some(cell) = cursor::task_step(&self.world, order, self.cursor.cell, step) {
                    self.go_to(ctx, cell, panel);
                }
            }
        }
        None
    }

    fn go_to(&mut self, ctx: &Context, cell: HexCell, panel: Option<Rect>) {
        self.cursor = Cursor { cell, shown: true };
        if self.selected.is_some() {
            self.select(ctx, Some(cell));
        }
        self.reveal(cell, panel);
    }

    // `panel` is where the panel shows next, also while it is closed, so the
    // rect alone does not mean that the panel is open.
    fn reveal(&mut self, cell: HexCell, panel: Option<Rect>) {
        let covered = panel.filter(|_| self.selected.is_some());
        self.camera.reveal(cell, covered);
    }

    pub(super) fn selection(&self, cell: HexCell) -> Selection<'_> {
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

    #[cfg(test)]
    pub(super) fn shown_cursor(&self) -> Option<HexCell> {
        self.cursor.shown_cell()
    }

    pub(super) fn selected_task_id(&self) -> Option<&str> {
        self.selected_task().map(|(id, _)| id)
    }

    pub(super) fn selected_task(&self) -> Option<(&str, &str)> {
        self.task_at(self.selected?)
    }

    pub(super) fn task_at(&self, cell: HexCell) -> Option<(&str, &str)> {
        let Selection::Task(_, task) = self.selection(cell) else {
            return None;
        };
        Some((task.id.as_deref()?, &task.title))
    }
}

pub(super) enum Selection<'a> {
    Empty(HexCell),
    Territory {
        project: &'a Territory,
        anchor: bool,
    },
    Task(&'a Territory, &'a MapTask),
}

impl Selection<'_> {
    pub(super) fn show(&self, ui: &mut Ui) {
        self.show_with_task_name(ui, |ui, name| {
            ui.heading(name);
        });
    }

    pub(super) fn show_with_task_name(&self, ui: &mut Ui, show_name: impl FnOnce(&mut Ui, &str)) {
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

pub(super) const TILT: f32 = 0.64;
const ROOT_3: f32 = 1.732_050_8;
pub(super) const CORNERS: [(f32, f32); 6] = [
    (1.0, 0.0),
    (0.5, ROOT_3 / 2.0),
    (-0.5, ROOT_3 / 2.0),
    (-1.0, 0.0),
    (-0.5, -ROOT_3 / 2.0),
    (0.5, -ROOT_3 / 2.0),
];
pub(super) fn basis((q, r): HexCell) -> Vec2 {
    vec2(1.5 * q as f32, ROOT_3 * TILT * (r as f32 + q as f32 * 0.5))
}
