//! Main entrypoint for what gets drawn on the map and all other components, as well as handler
//! registration for user interactions. Also: hex button.

mod keys;
pub mod map;
mod minimap;
mod panel;
mod status_counts;
mod task_feed;
mod task_menu;
mod terminal;
// A private module keeps `run_window` public only through its re-export in `map`.
mod window;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use eframe::egui::{
    self, Align2, Color32, Context as UiContext, CursorIcon, FontId, Key, Modifiers, RawInput,
    Response, Sense, Stroke, Ui, WidgetInfo, WidgetType, vec2,
};

use self::map::forms::{Draft, Form, Saved, name_text};
use self::map::moves::PendingMove;
use self::map::{Map, Selection, TaskMove, Territory, World};
use self::task_feed::Feed;
use self::task_menu::keys::{MenuKeyAction, MenuKeys};
use self::task_menu::{Opened, TaskCard};
use self::terminal::Sessions;
use self::window::{WindowTracker, run_saved_window};
use crate::app_data::AppData;
use crate::config::Config;
use crate::core::geom::{HexCell, SavedLayout, in_bounds};
use crate::daemon::Mendaemon;
use crate::ipc::{Operation, ResponseBody, client};

pub(crate) fn run(root: PathBuf) -> Result<()> {
    let app_data = AppData::prepare(&root)?;
    let mut daemon = Some(Mendaemon::start(app_data.clone())?);
    let mut shut_down = Ok(());

    let window = runtime()
        .and_then(|rt| rt.block_on(load_map(&app_data)))
        .and_then(|(map, layout)| {
            let key_sequence_timeout = Config::load_or_create(&app_data.root)?.key_sequence_timeout;
            run_saved_window(
                layout.window,
                Box::new(|cc| {
                    panel::restore_task_menu(&cc.egui_ctx, layout.task_menu);
                    let saved = SavedMap::new(app_data, &cc.egui_ctx)?;
                    Ok(Box::new(NativeApp {
                        app: App::new(map, saved, key_sequence_timeout),
                        window: WindowTracker::new(layout.window),
                        ctx: cc.egui_ctx.clone(),
                        daemon: &mut daemon,
                        shut_down: &mut shut_down,
                    }))
                }),
            )
        });

    // Startup errors can return before the window receives its exit callback.
    let stopped = daemon.map_or(Ok(()), Mendaemon::stop);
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

async fn load(app_data: &AppData) -> Result<World> {
    let ResponseBody::Snapshot {
        projects,
        todos,
        placements,
        ..
    } = client::request(app_data, Operation::Snapshot).await?
    else {
        bail!("expected the saved map");
    };
    Ok(World::saved(projects, todos, &placements))
}

async fn load_map(app_data: &AppData) -> Result<(Map, SavedLayout)> {
    let mut map = Map::from_world(load(app_data).await?);
    let layout = load_view(app_data).await.unwrap_or_else(|error| {
        eprintln!("menda: could not read the saved map view, window and task menu: {error:#}");
        SavedLayout::default()
    });
    if let Some(view) = layout.view {
        map.restore_view(view);
    }
    Ok((map, layout))
}

async fn load_view(app_data: &AppData) -> Result<SavedLayout> {
    let ResponseBody::MapView {
        view,
        window,
        task_menu,
    } = client::request(app_data, Operation::GetMapView).await?
    else {
        bail!("expected the saved map view");
    };
    Ok(SavedLayout {
        view,
        window,
        task_menu,
    })
}

// A stuck service must not hold up Quit.
const VIEW_SAVE_TIMEOUT: Duration = Duration::from_secs(3);

fn save_view(app_data: &AppData, layout: SavedLayout) -> Result<()> {
    let SavedLayout {
        view,
        window,
        task_menu,
    } = layout;
    let request = client::request(
        app_data,
        Operation::SaveMapView {
            view,
            window,
            task_menu,
        },
    );
    // The timer needs the runtime, so the timeout starts inside `block_on`.
    let reply = runtime()?
        .block_on(async { tokio::time::timeout(VIEW_SAVE_TIMEOUT, request).await })
        .context("the service did not reply in time")??;
    let ResponseBody::MapView { .. } = reply else {
        bail!("expected the saved map view");
    };
    Ok(())
}

struct SavedMap {
    app_data: AppData,
    feed: Feed,
    form: Option<Form>,
}

impl SavedMap {
    fn new(app_data: AppData, ctx: &UiContext) -> Result<Self> {
        Ok(Self {
            feed: Feed::start(app_data.clone(), ctx.clone())?,
            app_data,
            form: None,
        })
    }
}

const MOVE_HELP: &str =
    "Move: h j k l or the arrows choose a hex. Enter moves the task. Esc cancels.";
const MOVE_BLOCKED: &str = "Choose a free hex in this territory.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyboardOwner {
    Terminal,
    Form,
    Widget,
    Map,
}

struct App {
    map: Map,
    saved: SavedMap,
    terminals: Sessions,
    task_menu: task_menu::Menu,
    menu_keys: MenuKeys,
    task_move: Option<PendingMove>,
}

impl App {
    fn new(map: Map, saved: SavedMap, key_sequence_timeout: Duration) -> Self {
        Self {
            map,
            saved,
            terminals: Sessions::new(key_sequence_timeout),
            task_menu: task_menu::Menu::default(),
            menu_keys: MenuKeys::new(key_sequence_timeout),
            task_move: None,
        }
    }

    fn raw_input_hook(&mut self, ctx: &UiContext, raw_input: &mut RawInput) {
        if self.keyboard_owner(ctx) == KeyboardOwner::Map
            && let Some((id, _)) = self.map.selected_task()
        {
            // egui 0.31 moves the focus on any Tab press in `Focus::begin_pass`, before `update` runs.
            for step in self.menu_keys.take_tab_steps(&mut raw_input.events) {
                self.task_menu.step_tab(id, step);
            }
        }
    }

    fn apply_menu_keys(&mut self, ctx: &UiContext, status_list_open: bool) {
        let selected = self
            .map
            .selected
            .filter(|_| self.keyboard_owner(ctx) == KeyboardOwner::Map && !self.map.is_moving());
        let Some(cell) = selected else {
            self.menu_keys.cancel_wait();
            return;
        };
        let action = ctx.input_mut(|input| {
            self.menu_keys
                .take_action(cell, &mut input.events, input.time)
        });
        let draft = match action {
            Some(MenuKeyAction::OpenAgent(provider)) => {
                if let Some(task) = self.map.selected_task() {
                    self.task_menu.open_agent(
                        ctx,
                        task,
                        self.saved.feed.run_state(task.0),
                        provider,
                        &self.saved.app_data,
                        &mut self.terminals,
                    );
                }
                None
            }
            Some(MenuKeyAction::OpenStatusList) => {
                if let Some((id, _)) = self.map.selected_task() {
                    self.task_menu.open_status_list(id);
                }
                None
            }
            Some(MenuKeyAction::RenameTask) => self
                .map
                .selected_task()
                .and_then(|(id, _)| rename_draft(&self.saved.feed, id)),
            Some(MenuKeyAction::AddTask) => match self.map.selection(cell) {
                Selection::Territory { project, .. } => new_task_draft(project, cell),
                Selection::Empty(_) | Selection::Task(..) => None,
            },
            Some(MenuKeyAction::Dismiss) => {
                if !status_list_open {
                    self.map.select(ctx, None);
                }
                None
            }
            Some(MenuKeyAction::MoveTask) => {
                if self.map.selected_task().is_some() && !self.move_in_flight() {
                    self.forget_move_error();
                    self.map.start_move();
                }
                None
            }
            None => None,
        };
        if let Some(draft) = draft {
            self.saved.form = Some(Form::new(draft));
        }
    }

    // Call it before `Sessions::escape`, which otherwise closes the panel with the same Esc.
    fn end_move_when_due(&mut self, ctx: &UiContext, status_list_open: bool) {
        if !self.map.is_moving() {
            return;
        }
        if status_list_open
            || self.keyboard_owner(ctx) != KeyboardOwner::Map
            || self.map.selected_task_id().is_none()
        {
            self.map.cancel_move();
        } else if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
            self.map.cancel_move();
            self.forget_move_error();
        }
    }

    // The failed request stays, so that a retry of the same move keeps its request ID.
    fn forget_move_error(&mut self) {
        if let Some(pending) = &mut self.task_move {
            pending.forget_error();
        }
    }

    fn show_move_status(&self, ui: &mut Ui, id: Option<&str>) {
        if self.map.is_moving() {
            ui.label(MOVE_HELP);
            if self.map.move_blocked() {
                ui.colored_label(Color32::LIGHT_RED, MOVE_BLOCKED);
            }
        }
        let Some(pending) = self
            .task_move
            .as_ref()
            .filter(|pending| Some(pending.id.as_str()) == id)
        else {
            return;
        };
        if pending.in_flight() {
            ui.spinner();
        }
        if let Some(error) = pending.error() {
            ui.colored_label(Color32::LIGHT_RED, error);
        }
    }

    fn move_in_flight(&self) -> bool {
        self.task_move.as_ref().is_some_and(PendingMove::in_flight)
    }

    fn send_task_move(&mut self, ctx: &UiContext, step: TaskMove) {
        if self.move_in_flight() {
            return;
        }
        let Some((id, _)) = self.map.task_at(step.from) else {
            return;
        };
        let id = id.to_owned();
        let last = self.task_move.take();
        self.task_move = Some(PendingMove::send(last, id, step, &self.saved.app_data, ctx));
    }

    fn finish_task_move(&mut self, ctx: &UiContext) {
        let Some(PendingMove {
            id,
            step: TaskMove { from, to },
            ..
        }) = self.task_move.take_if(PendingMove::poll)
        else {
            return;
        };
        // The status feed can remove the task while the request is out.
        let shown = self.map.task_at(from).is_some_and(|(task, _)| task == id);
        if shown && self.map.world.move_task(from, to) && self.map.selected == Some(from) {
            self.map.select(ctx, Some(to));
        }
        self.map.cancel_move();
    }

    fn keyboard_owner(&self, ctx: &UiContext) -> KeyboardOwner {
        if self.terminals.shown() {
            KeyboardOwner::Terminal
        } else if self.saved.form.is_some() {
            KeyboardOwner::Form
        } else if ctx.wants_keyboard_input() {
            KeyboardOwner::Widget
        } else {
            KeyboardOwner::Map
        }
    }

    fn selection_card(&mut self, ui: &mut Ui, cell: HexCell, opened: Opened) -> Option<Draft> {
        let selection = self.map.selection(cell);
        match selection {
            Selection::Empty(cell) => {
                selection.show(ui);
                (in_bounds(cell) && ui.button("New project").clicked())
                    .then(|| Draft::project(cell))
            }
            Selection::Territory { project, .. } => {
                selection.show(ui);
                if project.id.is_some() && ui.button("Add task").clicked() {
                    new_task_draft(project, cell)
                } else {
                    None
                }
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
                        cancel = form.show(ui, &self.saved.app_data);
                    } else if let Some(id) = &task.id
                        && state.is_some()
                    {
                        if name_text(ui, name, Sense::click())
                            .on_hover_cursor(CursorIcon::Text)
                            .on_hover_text("Click to edit name")
                            .clicked()
                        {
                            rename = rename_draft(&self.saved.feed, id);
                        }
                    } else {
                        name_text(ui, name, Sense::hover());
                    }
                });
                if cancel {
                    self.saved.form = None;
                }
                self.show_move_status(ui, task.id.as_deref());
                if let Some(id) = &task.id {
                    ui.add_enabled_ui(!editing && rename.is_none(), |ui| {
                        let card = TaskCard {
                            id,
                            title: &task.title,
                            objective: &task.objective,
                        };
                        self.task_menu.show(
                            ui,
                            card,
                            opened,
                            state,
                            &self.saved.app_data,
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
                self.map.open(ctx, created.cell);
            }
            self.saved.form = None;
        }
        let confirmed = self.saved.feed.sync(&mut self.map.world);
        self.finish_task_move(ctx);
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
        let status_list_open = self.task_menu.take_status_list_open();
        self.apply_menu_keys(ctx, status_list_open);
        let form_open = self.saved.form.is_some();
        let saving = self.saved.form.as_ref().is_some_and(Form::is_saving);
        self.end_move_when_due(ctx, status_list_open);
        if !status_list_open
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
        if !status_list_open
            && self.keyboard_owner(ctx) == KeyboardOwner::Map
            && let Some(step) = self.map.apply_keys(ctx, next_task_menu_rect(ctx))
        {
            self.send_task_move(ctx, step);
        }

        let animation_time = confirmed.then(|| ctx.input(|input| input.time));
        if let Some(cell) = draw_map_view(&mut self.map, ctx, animation_time)
            && !form_open
        {
            self.map.open(ctx, cell);
        }
        let selected_task = self.map.selected_task_id();
        if selected_task.is_none() {
            self.task_menu.deselect();
        }
        if let Some(index) = self.terminals.sync(ctx, selected_task, &self.map.world) {
            terminal::show_panel(ctx, |ui| {
                if self.terminals.pane(ui, &mut self.map.world.tasks[index]) {
                    self.map.select(ctx, None);
                }
            });
            return;
        }
        let Some(cell) = self.map.selected else {
            return;
        };
        task_menu::show_panel(ctx, cell, |ui, opened| {
            if let Some(form) = &mut self.saved.form
                && form.rename_id().is_none()
            {
                if form.show(ui, &self.saved.app_data) {
                    self.saved.form = None;
                }
            } else if let Some(draft) = self.selection_card(ui, cell, opened) {
                self.saved.form = Some(Form::new(draft));
            }
        });
    }
}

fn new_task_draft(project: &Territory, cell: HexCell) -> Option<Draft> {
    let id = project.id.clone()?;
    Some(Draft::task(id, project.name.clone(), cell))
}

fn rename_draft(feed: &Feed, id: &str) -> Option<Draft> {
    let (revision, title) = feed.rename_source(id)?;
    Some(Draft::rename_task(id.to_owned(), revision, title))
}

impl Map {
    /// Pass the elapsed time in seconds to animate selected and running tasks.
    pub fn draw(&mut self, ctx: &UiContext, animation_time: Option<f64>) -> Option<HexCell> {
        draw_map_view(self, ctx, animation_time)
    }

    /// Apply this frame's map key presses and remove them from the input.
    pub fn handle_keys(&mut self, ctx: &UiContext) {
        self.apply_keys(ctx, next_task_menu_rect(ctx));
    }

    /// Show the current selection in the standard map details panel.
    pub fn show_details(&self, ctx: &UiContext) {
        if let Some(cell) = self.selected {
            task_menu::show_panel(ctx, cell, |ui, _| self.selection(cell).show(ui));
        }
    }
}

fn next_task_menu_rect(ctx: &UiContext) -> Option<egui::Rect> {
    panel::next_rect(ctx, task_menu::task_menu_id())
}

fn draw_map_view(map: &mut Map, ctx: &UiContext, animation_time: Option<f64>) -> Option<HexCell> {
    let clicked = map.draw_canvas(ctx, animation_time);
    status_counts::show(ctx, &map.world);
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
    window: WindowTracker,
    ctx: UiContext,
    daemon: &'a mut Option<Mendaemon>,
    shut_down: &'a mut Result<()>,
}

impl eframe::App for NativeApp<'_> {
    fn update(&mut self, ctx: &UiContext, _: &mut eframe::Frame) {
        self.app.draw(ctx);
    }

    fn raw_input_hook(&mut self, ctx: &UiContext, raw_input: &mut RawInput) {
        // egui applies a new zoom factor only when the pass begins, after this hook.
        self.window.observe(raw_input, ctx.zoom_factor());
        self.app.raw_input_hook(ctx, raw_input);
    }

    fn on_exit(&mut self) {
        let layout = SavedLayout {
            view: self.app.map.current_view(),
            window: self.window.window(),
            task_menu: panel::task_menu_state(&self.ctx),
        };
        if self.daemon.is_some()
            && layout != SavedLayout::default()
            && let Err(error) = save_view(&self.app.saved.app_data, layout)
        {
            eprintln!("menda: could not save the map view, window and task menu: {error:#}");
        }
        // On macOS, Quit runs this callback and does not return from the event loop.
        // Queued session events still need an active record after the PTY closes.
        let paused = self
            .daemon
            .as_mut()
            .map_or(Ok(()), Mendaemon::quiesce_liveness);
        let reports = self.app.terminals.close();
        let stopped = self.daemon.take().map_or(Ok(()), Mendaemon::stop);
        *self.shut_down = paused.and(reports).and(stopped);
        if let Err(error) = self.shut_down {
            eprintln!("menda: shutdown did not finish cleanly: {error:#}");
        }
    }
}

const HEX_BUTTON_SIZE: f32 = 30.0;
const HEX_BUTTON_RADIUS: f32 = 14.0;
const SELECTED_FILL: Color32 = Color32::from_gray(78);

fn hex_button(ui: &mut Ui, icon: &str, hover: &str, selected: bool) -> Response {
    let (rect, response) =
        ui.allocate_exact_size(vec2(HEX_BUTTON_SIZE, HEX_BUTTON_SIZE), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, selected, hover));
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let points: Vec<egui::Pos2> = (0..6)
        .map(|index| {
            let angle = -std::f32::consts::FRAC_PI_2 + index as f32 * std::f32::consts::TAU / 6.0;
            center + vec2(angle.cos(), angle.sin()) * HEX_BUTTON_RADIUS
        })
        .collect();
    let (fill, stroke, ink) = match (enabled, selected) {
        (true, true) => (
            SELECTED_FILL,
            Stroke::new(1.5, Color32::from_gray(190)),
            Color32::WHITE,
        ),
        (true, false) => (
            Color32::from_gray(if response.hovered() { 62 } else { 38 }),
            Stroke::new(1.0, Color32::from_gray(105)),
            Color32::from_gray(190),
        ),
        (false, true) => (
            Color32::from_gray(52),
            Stroke::new(1.5, Color32::from_gray(120)),
            Color32::from_gray(160),
        ),
        (false, false) => (
            Color32::from_gray(32),
            Stroke::new(1.0, Color32::from_gray(70)),
            Color32::from_gray(100),
        ),
    };
    painter.add(egui::Shape::convex_polygon(points, fill, stroke));
    painter.text(
        center,
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(16.0),
        ink,
    );
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hover)
}

// Generous because PTY and window tests share the CPU with the whole suite.
#[cfg(test)]
const TEST_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg(test)]
mod tests;

#[cfg(test)]
mod hex_button_tests {
    use eframe::egui::{CentralPanel, Context, Shape};

    use super::*;

    fn fills(enabled: bool) -> Vec<Color32> {
        let ctx = Context::default();
        let output = ctx.run(Default::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    hex_button(ui, "A", "Selected", true);
                    hex_button(ui, "B", "Other", false);
                });
            });
        });
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Path(path) if path.points.len() == 6 => Some(path.fill),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_selected_button_stays_distinct_while_disabled() {
        let enabled = fills(true);
        assert_eq!(enabled.len(), 2, "both enabled buttons are drawn");
        assert_eq!(enabled[0], SELECTED_FILL);
        assert_ne!(enabled[0], enabled[1]);
        let disabled = fills(false);
        assert_eq!(disabled.len(), 2, "both disabled buttons are drawn");
        assert_ne!(
            disabled[0], disabled[1],
            "the disabled tabs show the selection"
        );
        assert_ne!(disabled[0], SELECTED_FILL, "the disabled selection is dim");
    }
}
