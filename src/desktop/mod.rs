//! Experimental native frontend. Map selection and terminal lifetime are independent.

mod activity;
mod creation;
mod keys;
mod map;
mod terminal;
mod world;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use anyhow::{Context, Result, bail, ensure};
use eframe::egui::{
    self, Align2, Color32, Context as UiContext, Frame, Key, Modifiers, RichText, Ui, Vec2, vec2,
};

use self::activity::Feed;
use self::creation::{Draft, Form};
use self::map::Camera;
use self::terminal::Terminal;
use self::world::{Task, World};
use crate::config::Config;
use crate::core::layout::HexCell;
use crate::ipc::{Operation, Request, ResponseBody, VERSION, client};
use crate::paths::AppPaths;

const TITLE: &str = "Menda • Surveyor";
const MUTED: Color32 = Color32::from_rgb(155, 174, 165);
const PANEL: Color32 = Color32::BLACK;

pub(super) fn run(args: impl IntoIterator<Item = String>) -> Result<()> {
    let args: Vec<_> = args.into_iter().collect();
    if matches!(args.as_slice(), [arg] if arg == "-h" || arg == "--help") {
        println!(
            "Usage: menda-desktop [--data-dir PATH] | --demo | --demo-large\n\nDemos use fictional tasks in the current directory. Agents start only when opened."
        );
        return Ok(());
    }
    let large_demo = matches!(args.as_slice(), [arg] if arg == "--demo-large");
    let demo = large_demo || matches!(args.as_slice(), [arg] if arg == "--demo");
    let (world, config, paths) = if demo {
        let workspace = std::env::current_dir()?;
        (
            if large_demo {
                let seed = u128::from_be_bytes(*uuid::Uuid::new_v4().as_bytes()) as u64;
                World::demo_large(workspace.clone(), seed)
            } else {
                World::demo(workspace.clone())
            },
            Config::defaults(&workspace),
            None,
        )
    } else {
        let (root, rest) = client::data_directory(&args)?;
        ensure!(
            rest.is_empty(),
            "usage: menda-desktop [--data-dir PATH] | --demo | --demo-large"
        );
        let paths = AppPaths::prepare(&root)?;
        let runtime = runtime()?;
        let (world, config) = runtime.block_on(load(&paths))?;
        (world, config, Some(paths))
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
            let feed = paths
                .clone()
                .map(|paths| Feed::start(paths, cc.egui_ctx.clone()))
                .transpose()?;
            let mut app = App::new(world, config, paths);
            app.feed = feed;
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| anyhow::anyhow!("opening the native map: {error}"))
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

async fn request(paths: &AppPaths, operation: Operation) -> Result<ResponseBody> {
    let reply = client::exchange(
        paths,
        &Request {
            version: VERSION,
            request_id: uuid::Uuid::new_v4().to_string(),
            operation,
        },
    )
    .await?;
    match reply.body {
        ResponseBody::Error { message, .. } => bail!("{message}"),
        body => Ok(body),
    }
}

async fn load(paths: &AppPaths) -> Result<(World, Config)> {
    let ResponseBody::Snapshot {
        projects,
        todos,
        placements,
        ..
    } = request(paths, Operation::Snapshot).await?
    else {
        bail!("expected a saved map");
    };
    let ResponseBody::Config { config, .. } = request(paths, Operation::GetConfig).await? else {
        bail!("expected the agent configuration");
    };
    Ok((World::saved(projects, todos, &placements), *config))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Agent {
    Codex,
    Claude,
}

impl Agent {
    fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
        }
    }

    fn command(self, config: &Config) -> &Path {
        match self {
            Self::Codex => &config.codex.command,
            Self::Claude => &config.claude.command,
        }
    }

    fn arguments(self, existing: Option<String>) -> Vec<String> {
        let Some(id) = existing.filter(|_| self == Self::Codex) else {
            return Vec::new();
        };
        let mut args = vec![
            "resume".into(),
            id,
            "--no-daemon".into(),
            "--sandbox".into(),
            "read-only".into(),
            "--ask-for-approval".into(),
            "never".into(),
        ];
        for feature in crate::adapters::codex::interactive::DISABLED_FEATURES {
            args.extend(["--disable".into(), feature.into()]);
        }
        args
    }
}

struct Launch {
    program: String,
    args: Vec<String>,
    cwd: PathBuf,
}

impl Launch {
    fn prepare(
        task_id: Option<String>,
        workspace: PathBuf,
        paths: Option<AppPaths>,
        agent: Agent,
        program: PathBuf,
    ) -> Result<Self> {
        let (cwd, existing) = if let (Some(id), Some(paths)) = (task_id, paths) {
            let ResponseBody::MainSession {
                workspace,
                session_id,
                ..
            } = runtime()?.block_on(request(&paths, Operation::GetMainSession { id }))?
            else {
                bail!("expected the task's workspace");
            };
            (workspace.path, session_id)
        } else {
            (workspace, None)
        };
        ensure!(cwd.is_dir(), "workspace does not exist: {}", cwd.display());
        let program = resolve_program(&program)?;
        Ok(Self {
            program,
            args: agent.arguments(existing),
            cwd,
        })
    }
}

fn resolve_program(path: &Path) -> Result<String> {
    let executable = |candidate: &Path| {
        candidate
            .metadata()
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    };
    let resolved = if path.is_absolute() {
        executable(path).then(|| path.to_owned())
    } else {
        let dirs = std::env::var_os("PATH").context("PATH is not set")?;
        std::env::split_paths(&dirs)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(path))
            .find(|candidate| executable(candidate))
    };
    resolved
        .and_then(|path| path.into_os_string().into_string().ok())
        .with_context(|| {
            format!("could not find an executable at {}; install the CLI or set its command in menda.conf", path.display())
        })
}

struct Session {
    agent: Agent,
    terminal: Terminal,
}

struct Pending {
    task: usize,
    agent: Agent,
    result: mpsc::Receiver<Result<Launch>>,
}

#[derive(Clone, Copy)]
enum Action {
    Open(usize, Agent),
    Show(usize),
    Hide,
    Close(usize),
    NewProject(HexCell),
    NewTask(usize, Option<HexCell>),
}

struct App {
    world: World,
    config: Config,
    paths: Option<AppPaths>,
    camera: Camera,
    selected: Option<HexCell>,
    shown: Option<usize>,
    sessions: Vec<Option<Session>>,
    pending: Option<Pending>,
    focus_terminal: bool,
    form: Option<Form>,
    error: Option<(usize, String)>,
    feed: Option<Feed>,
}

impl App {
    fn new(world: World, config: Config, paths: Option<AppPaths>) -> Self {
        Self {
            camera: Camera::new(&world),
            sessions: std::iter::repeat_with(|| None)
                .take(world.tasks.len())
                .collect(),
            world,
            config,
            paths,
            selected: None,
            shown: None,
            pending: None,
            focus_terminal: false,
            form: None,
            error: None,
            feed: None,
        }
    }

    fn start(&mut self, index: usize, agent: Agent, ctx: &UiContext) {
        if self.pending.is_some() {
            return;
        }
        if self.sessions[index]
            .as_ref()
            .is_some_and(|session| !session.terminal.ended())
        {
            self.show(index);
            return;
        }
        let task = &self.world.tasks[index];
        let paths = self.paths.clone();
        let task_id = task.id.clone();
        let workspace = task.workspace.clone();
        let program = agent.command(&self.config).to_owned();
        let (send, result) = mpsc::channel();
        let ctx = ctx.clone();
        self.error = None;
        match std::thread::Builder::new()
            .name("menda-session-lookup".into())
            .spawn(move || {
                let _ = send.send(Launch::prepare(task_id, workspace, paths, agent, program));
                ctx.request_repaint();
            }) {
            Ok(_) => {
                self.pending = Some(Pending {
                    task: index,
                    agent,
                    result,
                })
            }
            Err(error) => self.error = Some((index, error.to_string())),
        }
    }

    fn poll(&mut self, ctx: &UiContext) {
        if let Some(created) = self.form.as_mut().and_then(Form::poll) {
            self.world
                .insert_saved(created.project, created.task, created.cell);
            self.sessions.resize_with(self.world.tasks.len(), || None);
            if self.selected.is_some() {
                self.selected = Some(created.cell);
            }
            self.form = None;
        } else if self.selected.is_none()
            && self.form.as_ref().is_some_and(|form| !form.is_saving())
        {
            self.form = None;
        }
        for session in self.sessions.iter_mut().flatten() {
            session.terminal.update();
        }
        let Some(pending) = self.pending.as_ref() else {
            return;
        };
        let result = match pending.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("agent launch worker exited"))
            }
        };
        let (index, agent) = (pending.task, pending.agent);
        self.pending = None;
        match result
            .and_then(|launch| Terminal::start(ctx, launch.program, launch.args, &launch.cwd))
        {
            Ok(terminal) => {
                self.sessions[index] = Some(Session { agent, terminal });
                // Don't take focus back if the user moved to another hex while waiting.
                if self.shown.is_none()
                    && self.form.is_none()
                    && self.selected_task() == Some(index)
                {
                    self.show(index);
                }
            }
            Err(error) => self.error = Some((index, format!("{error:#}"))),
        }
    }

    fn show(&mut self, task: usize) {
        self.shown = Some(task);
        self.focus_terminal = true;
    }

    fn selected_task(&self) -> Option<usize> {
        self.selected
            .and_then(|cell| self.world.tiles.get(&cell))
            .and_then(|tile| tile.task)
    }

    fn task_card(&self, ui: &mut Ui) -> Option<Action> {
        let cell = self.selected?;
        let tile = self.world.tiles.get(&cell);
        let owner = tile
            .map(|tile| tile.project)
            .or_else(|| self.world.reserves.get(&cell).copied());
        let Some(owner) = owner else {
            ui.heading("Empty hex");
            ui.label(format!("{}, {}", cell.0, cell.1));
            if self.paths.is_some() && ui.button("New project").clicked() {
                return Some(Action::NewProject(cell));
            }
            return None;
        };
        let project = &self.world.projects[owner];
        let task_index = tile.and_then(|tile| tile.task);
        let mut action = None;
        if task_index.is_none() {
            ui.heading(RichText::new(&project.name).color(Color32::WHITE));
            ui.label(if tile.is_none() {
                "Reserved hex"
            } else {
                "Project hex"
            });
            if project.id.is_some() && ui.button("Add task").clicked() {
                action = Some(Action::NewTask(owner, Some(cell)));
            }
            return action;
        }
        if project.id.is_some() && ui.button("Add task").clicked() {
            action = Some(Action::NewTask(owner, None));
        }
        let index = task_index?;
        let task = &self.world.tasks[index];
        ui.label(
            RichText::new(project.name.to_uppercase())
                .color(Color32::WHITE)
                .strong(),
        );
        task_details(ui, task);
        if let Some(session) = &self.sessions[index] {
            let label = if session.terminal.ended() {
                session.terminal.exit_message()
            } else {
                format!("{} · session open", session.agent.label())
            };
            ui.label(RichText::new(label).color(MUTED));
            if ui.button("Show terminal").clicked() {
                return Some(Action::Show(index));
            }
            if !session.terminal.ended() {
                return action;
            }
        }
        if self.pending.as_ref().is_some_and(|p| p.task == index) {
            ui.spinner();
            ui.label("Opening agent…");
            return action;
        }
        ui.separator();
        ui.horizontal(|ui| {
            for agent in [Agent::Codex, Agent::Claude] {
                if ui
                    .add_enabled(
                        self.pending.is_none(),
                        egui::Button::new(format!("Open {}", agent.label())),
                    )
                    .clicked()
                {
                    action = Some(Action::Open(index, agent));
                }
            }
        });
        if let Some((_, message)) = self.error.as_ref().filter(|(task, _)| *task == index) {
            ui.colored_label(Color32::LIGHT_RED, message);
        }
        action
    }

    fn terminal_card(&mut self, ui: &mut Ui, index: usize, size: Vec2) -> Option<Action> {
        let task = &self.world.tasks[index];
        let project = &self.world.projects[task.project].name;
        let session = self.sessions[index].as_mut()?;
        let mut action = None;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{project} / {}", task.title))
                    .strong()
                    .color(Color32::WHITE),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Hide").on_hover_text("Shift+Escape").clicked() {
                    action = Some(Action::Hide);
                }
            });
        });
        ui.horizontal(|ui| {
            let label = if session.terminal.ended() {
                session.terminal.exit_message()
            } else {
                format!("{} · attached to this task", session.agent.label())
            };
            ui.label(RichText::new(label).color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("Close terminal")
                    .on_hover_text("Close the agent process and discard this pane")
                    .clicked()
                {
                    action = Some(Action::Close(index));
                }
            });
        });
        ui.add_space(6.0);
        if action.is_none() {
            ui.allocate_ui_with_layout(
                vec2(size.x, size.y),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_size(size);
                    session
                        .terminal
                        .show(ui, std::mem::take(&mut self.focus_terminal));
                },
            );
        }
        action
    }

    fn dismiss_on_escape(&mut self, ctx: &UiContext) {
        let terminal_focused = self
            .shown
            .and_then(|index| self.sessions[index].as_ref())
            .is_some_and(|session| session.terminal.has_keyboard_focus(ctx));
        let dismiss = ctx.input_mut(|input| {
            input.consume_key(Modifiers::SHIFT, Key::Escape)
                || (!terminal_focused && input.consume_key(Modifiers::NONE, Key::Escape))
        });
        if dismiss {
            self.selected = None;
            self.shown = None;
            self.focus_terminal = false;
            // A submitted request can still change the world after the card closes.
            if self.form.as_ref().is_some_and(|form| !form.is_saving()) {
                self.form = None;
            }
            ctx.memory_mut(|memory| {
                if let Some(id) = memory.focused() {
                    memory.surrender_focus(id);
                }
            });
        }
    }

    fn draw(&mut self, ctx: &UiContext) {
        self.dismiss_on_escape(ctx);
        self.poll(ctx);
        let confirmed = self.paths.is_none()
            || self
                .feed
                .as_mut()
                .is_some_and(|feed| feed.sync(&mut self.world));
        let animation_time = confirmed.then(|| ctx.input(|input| input.time));
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let clicked = self
                    .camera
                    .show(ui, &self.world, self.selected, animation_time);
                if let Some(cell) = clicked
                    && self.form.is_none()
                    && self.selected != Some(cell)
                {
                    self.selected = Some(cell);
                    ui.ctx().request_repaint();
                }
            });
        if self.selected.is_none() && self.shown.is_none() {
            return;
        }
        let screen = ctx.screen_rect();
        let terminal_size = vec2(
            (screen.width() * 0.58).clamp(450.0, 900.0),
            (screen.height() * 0.56).clamp(270.0, 660.0),
        );
        let action = egui::Area::new(egui::Id::new("task-command"))
            .anchor(Align2::RIGHT_BOTTOM, [-18.0, -18.0])
            .order(egui::Order::Foreground)
            .movable(false)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(PANEL)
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
                        if let Some(index) = self.shown {
                            ui.set_width(terminal_size.x);
                            self.terminal_card(ui, index, terminal_size)
                        } else {
                            ui.set_width(322.0);
                            if let (Some(form), Some(paths)) = (&mut self.form, &self.paths) {
                                if form.show(ui, paths) {
                                    self.form = None;
                                }
                                None
                            } else {
                                self.task_card(ui)
                            }
                        }
                    })
                    .inner
            })
            .inner;
        match action {
            Some(Action::Open(task, agent)) => self.start(task, agent, ctx),
            Some(Action::Show(task)) => self.show(task),
            Some(Action::Hide) => self.shown = None,
            Some(Action::Close(task)) => {
                self.sessions[task] = None;
                self.shown = None;
            }
            Some(Action::NewProject(cell)) => self.form = Some(Form::new(Draft::project(cell))),
            Some(Action::NewTask(project, cell)) => {
                let project = &self.world.projects[project];
                if let Some(id) = &project.id {
                    self.form = Some(Form::new(Draft::task(
                        id.clone(),
                        project.name.clone(),
                        cell,
                    )));
                }
            }
            None => {}
        }
    }
}

fn task_details(ui: &mut Ui, task: &Task) {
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
}

impl eframe::App for App {
    fn update(&mut self, ctx: &UiContext, _: &mut eframe::Frame) {
        self.draw(ctx);
    }
}

#[cfg(test)]
mod tests;
