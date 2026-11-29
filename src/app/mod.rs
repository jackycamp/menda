//! The native Surveyor window and its map panels.

mod activity;
mod creation;
mod map;
mod terminal;

use anyhow::{Result, bail, ensure};
use eframe::egui::{self, Align2, Color32, Context as UiContext, Frame, RichText, Ui};

use self::activity::Feed;
use self::creation::{Draft, Form};
use self::map::{Camera, World};
use self::terminal::{Sessions, Target as TerminalTarget, TaskKey};
use crate::core::layout::{HexCell, in_bounds};
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;

const TITLE: &str = "Menda • Surveyor";
const MUTED: Color32 = Color32::from_rgb(155, 174, 165);

pub(super) fn run(args: impl IntoIterator<Item = String>) -> Result<()> {
    const USAGE: &str = "Usage: menda-desktop [--data-dir PATH] | --demo | --demo-large";
    let args: Vec<_> = args.into_iter().collect();
    let (world, paths) = match args.as_slice() {
        [arg] if arg == "-h" || arg == "--help" => {
            println!("{USAGE}");
            return Ok(());
        }
        [arg] if arg == "--demo-large" => {
            let seed = u128::from_be_bytes(*uuid::Uuid::new_v4().as_bytes()) as u64;
            (World::demo_large(std::env::current_dir()?, seed), None)
        }
        [arg] if arg == "--demo" => (World::demo(std::env::current_dir()?), None),
        _ => {
            let (root, rest) = client::data_directory(&args)?;
            ensure!(rest.is_empty(), "{USAGE}");
            let paths = AppPaths::prepare(&root)?;
            let world = runtime()?.block_on(load(&paths))?;
            (world, Some(paths))
        }
    };
    eframe::run_native(
        TITLE,
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1280.0, 825.0])
                .with_min_inner_size([700.0, 520.0]),
            renderer: eframe::Renderer::Wgpu,
            ..Default::default()
        },
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            let saved = paths
                .map(|paths| SavedMap::new(paths, &cc.egui_ctx))
                .transpose()?;
            Ok(Box::new(App::new(world, saved)))
        }),
    )
    .map_err(|error| anyhow::anyhow!("opening the native map: {error}"))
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
    world: World,
    camera: Camera,
    selected: Option<HexCell>,
    saved: Option<SavedMap>,
    terminals: Sessions,
}

impl App {
    fn new(world: World, saved: Option<SavedMap>) -> Self {
        Self {
            camera: Camera::new(&world),
            world,
            selected: None,
            saved,
            terminals: Sessions::default(),
        }
    }

    fn selection_card(&mut self, ui: &mut Ui, cell: HexCell) -> Option<Draft> {
        let tile = self.world.tiles.get(&cell);
        let owner = tile
            .map(|tile| tile.project)
            .or_else(|| self.world.reserves.get(&cell).copied());
        let Some(owner) = owner else {
            ui.heading("Empty hex");
            ui.label(format!("{}, {}", cell.0, cell.1));
            return (self.saved.is_some() && in_bounds(cell) && ui.button("New project").clicked())
                .then(|| Draft::project(cell));
        };
        let project = &self.world.projects[owner];
        let Some(index) = tile.and_then(|tile| tile.task) else {
            ui.heading(&project.name);
            ui.label(if tile.is_some() {
                "Project hex"
            } else {
                "Reserved hex"
            });
            return project.id.as_ref().and_then(|id| {
                ui.button("Add task")
                    .clicked()
                    .then(|| Draft::task(id.clone(), project.name.clone(), cell))
            });
        };
        let task = &self.world.tasks[index];
        ui.label(
            RichText::new(project.name.to_uppercase())
                .color(Color32::WHITE)
                .strong(),
        );
        ui.heading(&task.title);
        ui.label(
            RichText::new(task.activity.kind.label()).color(map::status_color(task.activity.kind)),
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
        let key = TaskKey::new(task.id.as_deref(), cell);
        self.terminals.task_buttons(
            ui,
            || TerminalTarget {
                key: key.clone(),
                title: format!("{} / {}", project.name, task.title),
                workspace: task.workspace.clone(),
            },
            &key,
            self.saved.as_ref().map(|saved| &saved.paths),
        );
        None
    }

    fn selected_task(&self) -> Option<TaskKey> {
        let cell = self.selected?;
        let task = &self.world.tasks[self.world.tiles.get(&cell)?.task?];
        Some(TaskKey::new(task.id.as_deref(), cell))
    }

    fn draw(&mut self, ctx: &UiContext) {
        let mut confirmed = true;
        if let Some(saved) = &mut self.saved {
            if let Some(created) = saved.form.as_mut().and_then(Form::poll) {
                if let Some(task) = &created.task {
                    saved
                        .feed
                        .note_task_creation(task.id.clone(), created.cursor);
                }
                self.world
                    .insert_saved(created.project, created.task, created.cell);
                self.selected = Some(created.cell);
                saved.form = None;
            }
            confirmed = saved.feed.sync(&mut self.world);
        }
        let form_open = self
            .saved
            .as_ref()
            .is_some_and(|saved| saved.form.is_some());
        let saving = self
            .saved
            .as_ref()
            .and_then(|saved| saved.form.as_ref())
            .is_some_and(Form::is_saving);
        if self.terminals.escape(ctx) && !saving {
            self.selected = None;
            if let Some(saved) = &mut self.saved {
                saved.form = None;
            }
        }

        let animation_time = confirmed.then(|| ctx.input(|input| input.time));
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let clicked = self
                    .camera
                    .show(ui, &self.world, self.selected, animation_time);
                if let Some(cell) = clicked
                    && !form_open
                    && self.selected != Some(cell)
                {
                    self.selected = Some(cell);
                    ui.ctx().request_repaint();
                }
            });
        let selected_task = (!form_open).then(|| self.selected_task()).flatten();
        self.terminals.sync(ctx, selected_task.as_ref(), |id| {
            self.world
                .tasks
                .iter()
                .any(|task| task.id.as_deref() == Some(id))
        });

        if self.selected.is_none() && !self.terminals.shown() {
            return;
        }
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
                    .show(ui, |ui| {
                        if self.terminals.shown() {
                            self.terminals.pane(ui, self.terminals.panel_size(ctx));
                            return;
                        }
                        let Some(cell) = self.selected else { return };
                        ui.set_width(322.0);
                        if let Some(saved) = &mut self.saved
                            && let Some(form) = &mut saved.form
                        {
                            if form.show(ui, &saved.paths) {
                                saved.form = None;
                            }
                        } else if let Some(draft) = self.selection_card(ui, cell)
                            && let Some(saved) = &mut self.saved
                        {
                            saved.form = Some(Form::new(draft));
                        }
                    });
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
