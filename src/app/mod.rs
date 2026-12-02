//! The native Surveyor window and its map panels.

mod activity;
mod creation;
mod deletion;
pub mod map;
mod run_card;
mod terminal;

use std::path::PathBuf;

use anyhow::{Result, bail};
use eframe::egui::{Context as UiContext, CursorIcon, Sense, Ui};

use self::activity::Feed;
use self::creation::{Draft, Form, Saved, name_text};
use self::map::{Map, Selection, World, run_window, selection_panel};
use self::terminal::Sessions;
use crate::core::layout::{HexCell, in_bounds};
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;

pub(super) fn run(root: PathBuf) -> Result<()> {
    let paths = AppPaths::prepare(&root)?;
    let world = runtime()?.block_on(load(&paths))?;
    run_window(Box::new(move |cc| {
        let saved = SavedMap::new(paths, &cc.egui_ctx)?;
        Ok(Box::new(App::new(Map::from_world(world), saved)))
    }))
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
    runs: run_card::Card,
    removal: Option<deletion::Prompt>,
}

impl App {
    fn new(map: Map, saved: SavedMap) -> Self {
        Self {
            map,
            saved,
            terminals: Sessions::default(),
            runs: run_card::Card::default(),
            removal: None,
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
                        if let Some(state) = &state
                            && ui.button("Delete").clicked()
                        {
                            self.removal = Some(deletion::Prompt::new(
                                id.clone(),
                                task.title.clone(),
                                state.revision,
                            ));
                        }
                        self.terminals
                            .manual_buttons(ui, id, &self.saved.paths, &task.title);
                        self.runs.show(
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
        if let Some(prompt) = &mut self.removal
            && prompt.removed()
        {
            if self.map.selected_task_id() == Some(prompt.task_id()) {
                self.map.select(ctx, None);
            }
            self.removal = None;
        }
        let confirmed = self.saved.feed.sync(&mut self.map.world);
        self.runs.sync();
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
        if self.removal.is_none()
            && self.terminals.escape(ctx)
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
        if let Some(cell) = self.map.draw(ctx, animation_time)
            && !form_open
            && self.removal.is_none()
        {
            self.map.select(ctx, Some(cell));
        }
        let selected_task = self.map.selected_task_id();
        if selected_task.is_none() {
            self.runs.deselect();
        }
        self.terminals.sync(ctx, selected_task, |id| {
            self.map
                .world
                .tasks
                .iter()
                .any(|task| task.id.as_deref() == Some(id))
        });

        if self.map.selected.is_some() || self.terminals.shown() {
            self.draw_selection_panel(ctx);
        }
        if let Some(prompt) = &mut self.removal
            && prompt.show(ctx, &self.saved.paths)
        {
            self.removal = None;
        }
    }

    fn draw_selection_panel(&mut self, ctx: &UiContext) {
        selection_panel(ctx, |ui| {
            if self.terminals.shown() {
                self.terminals.pane(ui, self.terminals.panel_size(ctx));
                return;
            }
            let Some(cell) = self.map.selected else {
                return;
            };
            ui.set_width(322.0);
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

impl eframe::App for App {
    fn update(&mut self, ctx: &UiContext, _: &mut eframe::Frame) {
        self.draw(ctx);
    }
}

#[cfg(test)]
mod tests;
