//! The native Surveyor window and its map panels.

mod agents;
mod executable;
mod hex_button;
pub mod map;
mod map_forms;
mod minimap;
mod panel_style;
mod plan_graph;
mod task_feed;
mod task_menu;
mod terminal;
mod window;

use std::path::PathBuf;

use anyhow::{Result, bail};
use eframe::egui::{Context as UiContext, CursorIcon, Sense, Ui};

use self::map::{Map, Selection, World};
use self::map_forms::{Draft, Form, Saved, name_text};
use self::task_feed::Feed;
use self::terminal::Sessions;
use self::window::run_window;
use crate::core::layout::{HexCell, in_bounds};
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;
use crate::service::LocalService;

pub(crate) fn run(root: PathBuf) -> Result<()> {
    let paths = AppPaths::prepare(&root)?;
    let mut service = Some(LocalService::start(paths.clone())?);
    let mut shut_down = Ok(());
    let window = runtime()
        .and_then(|rt| rt.block_on(load(&paths)))
        .and_then(|world| {
            run_window(Box::new(|cc| {
                let saved = SavedMap::new(paths, &cc.egui_ctx)?;
                Ok(Box::new(NativeApp {
                    app: App::new(Map::from_world(world), saved),
                    service: &mut service,
                    shut_down: &mut shut_down,
                }))
            }))
        });
    // Startup errors can return before the window receives its exit callback.
    let stopped = service.map_or(Ok(()), LocalService::stop);
    window.and(shut_down).and(stopped)
}

fn install_icon_font(ctx: &UiContext) {
    let mut fonts = eframe::egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

async fn load(paths: &AppPaths) -> Result<World> {
    let ResponseBody::Snapshot {
        projects,
        todos,
        placements,
        ..
    } = client::request(paths, Operation::Snapshot).await?
    else {
        bail!("expected the saved map");
    };
    Ok(World::saved(projects, todos, &placements))
}

struct SavedMap {
    paths: AppPaths,
    feed: Feed,
    form: Option<Form>,
}

impl SavedMap {
    fn new(paths: AppPaths, ctx: &UiContext) -> Result<Self> {
        Ok(Self {
            feed: Feed::start(paths.clone(), ctx.clone())?,
            paths,
            form: None,
        })
    }
}

struct App {
    map: Map,
    saved: SavedMap,
    terminals: Sessions,
    task_menu: task_menu::Menu,
}

impl App {
    fn new(map: Map, saved: SavedMap) -> Self {
        Self {
            map,
            saved,
            terminals: Sessions::default(),
            task_menu: task_menu::Menu::default(),
        }
    }

    fn selection_card(&mut self, ui: &mut Ui, cell: HexCell) -> Option<Draft> {
        let selection = self.map.selection(cell);
        match selection {
            Selection::Empty(cell) => {
                selection.show(ui);
                (in_bounds(cell) && ui.button("New project").clicked())
                    .then(|| Draft::project(cell))
            }
            Selection::Territory { project, .. } => {
                selection.show(ui);
                project.id.as_ref().and_then(|id| {
                    ui.button("Add task")
                        .clicked()
                        .then(|| Draft::task(id.clone(), project.name.clone(), cell))
                })
            }
            Selection::Task(_, task) => {
                let editing = self.saved.form.is_some();
                let state = task
                    .id
                    .as_deref()
                    .and_then(|id| self.saved.feed.run_state(id));
                let mut rename = None;
                let mut cancel = false;
                selection.show_with_task_name(ui, |ui, name| {
                    if let Some(form) = &mut self.saved.form {
                        cancel = form.show(ui, &self.saved.paths);
                    } else if let Some(id) = &task.id
                        && state.is_some()
                    {
                        if name_text(ui, name, Sense::click())
                            .on_hover_cursor(CursorIcon::Text)
                            .on_hover_text("Click to edit name")
                            .clicked()
                            && let Some((revision, title)) = self.saved.feed.rename_source(id)
                        {
                            rename = Some(Draft::rename_task(id.clone(), revision, title));
                        }
                    } else {
                        name_text(ui, name, Sense::hover());
                    }
                });
                if cancel {
                    self.saved.form = None;
                }
                if let Some(id) = &task.id {
                    ui.add_enabled_ui(!editing && rename.is_none(), |ui| {
                        self.task_menu.show(
                            ui,
                            (id, &task.title),
                            state,
                            &self.saved.paths,
                            &mut self.terminals,
                        );
                    });
                }
                rename
            }
        }
    }

    fn draw(&mut self, ctx: &UiContext) {
        if let Some(saved) = self.saved.form.as_mut().and_then(Form::poll) {
            if let Saved::Placed(created) = saved {
                if let Some(task) = &created.task {
                    self.saved
                        .feed
                        .note_task_creation(task.id.clone(), created.cursor);
                }
                self.map
                    .world
                    .insert_saved(created.project, created.task, created.cell);
                self.map.select(ctx, Some(created.cell));
            }
            self.saved.form = None;
        }
        let confirmed = self.saved.feed.sync(&mut self.map.world);
        // The feed can remove the deleted task before its reply arrives.
        if let Some(deleted) = self.task_menu.sync()
            && self
                .map
                .selected_task_id()
                .is_none_or(|selected| selected == deleted)
        {
            self.map.select(ctx, None);
        }
        if self
            .saved
            .form
            .as_ref()
            .and_then(Form::rename_id)
            .is_some_and(|id| self.map.selected_task_id() != Some(id))
        {
            self.saved.form = None;
        }
        let form_open = self.saved.form.is_some();
        let saving = self.saved.form.as_ref().is_some_and(Form::is_saving);
        if self.terminals.escape(ctx)
            && !saving
            && !self
                .saved
                .form
                .as_mut()
                .is_some_and(Form::cancel_draft_name_edit)
        {
            if self.saved.form.as_ref().and_then(Form::rename_id).is_none() {
                self.map.select(ctx, None);
            }
            self.saved.form = None;
        }

        let animation_time = confirmed.then(|| ctx.input(|input| input.time));
        if let Some(cell) = draw_map_and_minimap(&mut self.map, ctx, animation_time)
            && !form_open
        {
            self.map.select(ctx, Some(cell));
        }
        let selected_task = self.map.selected_task_id();
        if selected_task.is_none() {
            self.task_menu.deselect();
        }
        self.terminals.sync(ctx, selected_task, |id| {
            self.map
                .world
                .tasks
                .iter()
                .any(|task| task.id.as_deref() == Some(id))
        });

        if self.terminals.shown() {
            terminal::panel::show(ctx, |ui| {
                self.terminals.pane(ui, self.terminals.panel_size(ctx));
            });
            return;
        }
        let Some(cell) = self.map.selected else {
            return;
        };
        task_menu::panel::show(ctx, |ui| {
            if let Some(form) = &mut self.saved.form
                && form.rename_id().is_none()
            {
                if form.show(ui, &self.saved.paths) {
                    self.saved.form = None;
                }
            } else if let Some(draft) = self.selection_card(ui, cell) {
                self.saved.form = Some(Form::new(draft));
            }
        });
    }
}

impl Map {
    /// Draw the canvas and minimap. Return the clicked canvas hex without selecting it.
    ///
    /// Pass the elapsed time in seconds to animate selected and running tasks.
    pub fn draw(&mut self, ctx: &UiContext, animation_time: Option<f64>) -> Option<HexCell> {
        draw_map_and_minimap(self, ctx, animation_time)
    }

    /// Show the current selection in the standard map details panel.
    pub fn show_details(&self, ctx: &UiContext) {
        if let Some(cell) = self.selected {
            task_menu::panel::show(ctx, |ui| self.selection(cell).show(ui));
        }
    }
}

// The examples use the same canvas and minimap composition as the desktop.
fn draw_map_and_minimap(
    map: &mut Map,
    ctx: &UiContext,
    animation_time: Option<f64>,
) -> Option<HexCell> {
    let clicked = map.draw_canvas(ctx, animation_time);
    let (center, zoom_percent) = map.viewpoint();
    if let Some(center) = minimap::show(ctx, &map.world, center, zoom_percent) {
        map.recenter(center);
        ctx.request_repaint();
        return None;
    }
    clicked
}

struct NativeApp<'a> {
    app: App,
    service: &'a mut Option<LocalService>,
    shut_down: &'a mut Result<()>,
}

impl eframe::App for NativeApp<'_> {
    fn update(&mut self, ctx: &UiContext, _: &mut eframe::Frame) {
        self.app.draw(ctx);
    }

    fn on_exit(&mut self) {
        // On macOS, Quit runs this callback and does not return from the event loop.
        // Queued session events still need an active record after the PTY closes.
        let paused = self
            .service
            .as_mut()
            .map_or(Ok(()), LocalService::quiesce_liveness);
        let reports = self.app.terminals.close();
        let stopped = self.service.take().map_or(Ok(()), LocalService::stop);
        *self.shut_down = paused.and(reports).and(stopped);
        if let Err(error) = self.shut_down {
            eprintln!("menda: shutdown did not finish cleanly: {error:#}");
        }
    }
}

// Generous because PTY and window tests share the CPU with the whole suite.
#[cfg(test)]
const TEST_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg(test)]
mod tests;
