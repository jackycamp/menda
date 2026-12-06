//! The side panel for one task.

pub(super) mod keys;
mod outputs;
mod plan;
mod plan_graph;

use std::collections::HashMap;
use std::sync::mpsc;

use anyhow::{Result, bail};
use eframe::egui::{self, Context, Ui};
use egui_phosphor::regular;

use crate::app_data::AppData;
use crate::core::agent::Provider;
use crate::ipc::{Operation, ResponseBody, Task, client};

use self::keys::TabStep;
use super::terminal::{Sessions, TaskConnectionStatus};
use super::{PANEL_GAP, hex_button, panel_frame};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct State {
    pub(super) revision: i64,
    latest_step_event_id: Option<i64>,
    latest_workflow_id: Option<i64>,
    pub(super) sessions: Vec<crate::core::exec::SessionStatus>,
    latest_output_id: Option<i64>,
}

impl State {
    pub(super) fn saved(task: &Task) -> Self {
        Self {
            revision: task.revision,
            latest_step_event_id: task.latest_step_event_id,
            latest_workflow_id: task.latest_workflow_id,
            sessions: task.sessions.clone(),
            latest_output_id: task.latest_output_id,
        }
    }
}

struct Command {
    task_id: String,
    reply: mpsc::Receiver<Result<()>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Overview,
    Monitoring,
    Outputs,
    Settings,
}

impl Tab {
    const ALL: [Self; 4] = [
        Self::Overview,
        Self::Monitoring,
        Self::Outputs,
        Self::Settings,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Monitoring => "Monitoring",
            Self::Outputs => "Outputs",
            Self::Settings => "Settings",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Overview => regular::HOUSE,
            Self::Monitoring => regular::HAND_EYE,
            Self::Outputs => regular::PACKAGE,
            Self::Settings => regular::GEAR_SIX,
        }
    }

    fn stepped(self, step: TabStep) -> Self {
        let count = Self::ALL.len();
        let index = Self::ALL
            .iter()
            .position(|tab| *tab == self)
            .expect("Tab::ALL lists every tab");
        let stepped = match step {
            TabStep::Next => index + 1,
            TabStep::Previous => index + count - 1,
        };
        Self::ALL[stepped % count]
    }
}

#[derive(Default)]
pub(super) struct Menu {
    errors: HashMap<String, String>,
    state: Option<(String, State)>,
    command: Option<Command>,
    reported: Option<outputs::Results>,
    plan: plan::Section,
    confirm_delete: Option<String>,
    // Keyed by task ID, so another task starts on Overview.
    tab: Option<(String, Tab)>,
}

impl Menu {
    pub(super) fn sync(&mut self) -> Option<String> {
        let command = self.command.as_ref()?;
        let reply = match command.reply.try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("Task deletion worker stopped."))
            }
        };
        let command = self.command.take()?;
        match reply {
            Ok(()) => {
                self.errors.remove(&command.task_id);
                if self
                    .state
                    .as_ref()
                    .is_some_and(|(id, _)| id == &command.task_id)
                {
                    self.state = None;
                }
                Some(command.task_id)
            }
            Err(error) => {
                self.errors.insert(command.task_id, format!("{error:#}"));
                None
            }
        }
    }

    pub(super) fn deselect(&mut self) {
        self.reported = None;
        self.confirm_delete = None;
        self.tab = None;
    }

    fn shown_tab(&self, id: &str) -> Option<Tab> {
        self.tab
            .as_ref()
            .filter(|(selected, _)| selected == id)
            .map(|(_, tab)| *tab)
    }

    pub(super) fn step_tab(&mut self, id: &str, step: TabStep) {
        let shown = self.shown_tab(id).unwrap_or(Tab::Overview);
        self.tab = Some((id.to_owned(), shown.stepped(step)));
    }

    fn tab_bar(&mut self, ui: &mut Ui, id: &str) -> Tab {
        let shown = self.shown_tab(id).unwrap_or_else(|| {
            self.confirm_delete = None;
            Tab::Overview
        });
        let mut chosen = shown;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for tab in Tab::ALL {
                if hex_button(ui, tab.icon(), tab.name(), tab == shown).clicked() {
                    chosen = tab;
                }
            }
        });
        if chosen != Tab::Settings {
            self.confirm_delete = None;
        }
        self.tab = Some((id.to_owned(), chosen));
        chosen
    }

    fn refresh_state(&mut self, id: &str, state: Option<State>) {
        if let Some(next) = state
            && self
                .state
                .as_ref()
                .is_none_or(|(selected, prior)| selected != id || next.revision >= prior.revision)
        {
            self.state = Some((id.to_owned(), next));
        }
    }

    fn state_for_agent_controls(&self, id: &str) -> Option<&State> {
        let delete_pending = self
            .command
            .as_ref()
            .is_some_and(|command| command.task_id == id);
        self.state
            .as_ref()
            .filter(|(selected, _)| selected == id && !delete_pending)
            .map(|(_, state)| state)
    }

    pub(super) fn open_agent(
        &mut self,
        ctx: &Context,
        task: (&str, &str),
        state: Option<State>,
        provider_for_new_session: Provider,
        app_data: &AppData,
        terminals: &mut Sessions,
    ) {
        let connection = connection_status(state.as_ref());
        self.refresh_state(task.0, state);
        if let Some(state) = self.state_for_agent_controls(task.0) {
            terminals.open_agent(
                ctx,
                task,
                state.sessions.first(),
                connection,
                provider_for_new_session,
                app_data,
            );
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        task: (&str, &str),
        state: Option<State>,
        app_data: &AppData,
        terminals: &mut Sessions,
    ) {
        let (id, _) = task;
        let connection = connection_status(state.as_ref());
        let connected = connection == TaskConnectionStatus::Connected;
        self.refresh_state(id, state);
        let chosen = self.tab_bar(ui, id);
        ui.separator();

        let state = self
            .state
            .as_ref()
            .filter(|(selected, _)| selected == id)
            .map(|(_, state)| state);
        let pending = self.command.is_some();
        let ready = connected && !pending;
        if !connected {
            ui.label("Waiting for saved task data.");
        }
        if let Some(error) = self.errors.get(id) {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        if pending {
            ui.spinner();
        }
        if state.and_then(|state| state.latest_output_id).is_none()
            || self
                .reported
                .as_ref()
                .is_some_and(|results| results.task_id != id)
        {
            self.reported = None;
        }

        if chosen == Tab::Monitoring || self.plan.is_expanded_for(id) {
            let markers = state.and_then(|state| {
                state
                    .latest_workflow_id
                    .map(|workflow| (workflow, state.latest_step_event_id))
            });
            self.plan.sync(ui.ctx(), id, markers, app_data);
        }
        let selected = Selected {
            id,
            state,
            app_data,
        };
        let operation = match chosen {
            Tab::Overview => {
                if let Some(state) = self.state_for_agent_controls(id) {
                    terminals.show_agent_controls(
                        ui,
                        task,
                        state.sessions.first(),
                        connection,
                        app_data,
                    );
                }
                None
            }
            Tab::Monitoring => {
                if !self.plan.show(ui, id) {
                    ui.label("No plan yet.");
                }
                None
            }
            Tab::Outputs => {
                outputs(ui, &selected, &mut self.reported, terminals);
                None
            }
            Tab::Settings => {
                let revision = state.map(|state| state.revision).filter(|_| ready);
                delete_controls(ui, &mut self.confirm_delete, id, revision)
            }
        };
        self.plan.show_expanded(ui.ctx(), id);
        if let Some(operation) = operation {
            self.errors.remove(id);
            match start_command(ui.ctx().clone(), id.to_owned(), app_data.clone(), operation) {
                Ok(command) => self.command = Some(command),
                Err(error) => {
                    self.errors.insert(id.to_owned(), error.to_string());
                }
            }
        }
    }
}

fn connection_status(feed_state: Option<&State>) -> TaskConnectionStatus {
    if feed_state.is_some() {
        TaskConnectionStatus::Connected
    } else {
        TaskConnectionStatus::Disconnected
    }
}

struct Selected<'card> {
    id: &'card str,
    state: Option<&'card State>,
    app_data: &'card AppData,
}

fn outputs(
    ui: &mut Ui,
    task: &Selected<'_>,
    reported: &mut Option<outputs::Results>,
    terminals: &mut Sessions,
) {
    let editors = terminals.editor_buttons(ui, task.id);
    if let Some(latest_output) = task.state.and_then(|state| state.latest_output_id) {
        reported
            .get_or_insert_with(|| outputs::Results::new(task.id.to_owned()))
            .show(ui, latest_output, task.app_data, terminals);
    } else if !editors {
        ui.label("No outputs yet.");
    }
}

fn delete_controls(
    ui: &mut Ui,
    confirm: &mut Option<String>,
    id: &str,
    revision: Option<i64>,
) -> Option<Operation> {
    if confirm.as_deref() != Some(id) {
        if ui
            .add_enabled(revision.is_some(), egui::Button::new("Delete"))
            .clicked()
        {
            *confirm = Some(id.to_owned());
        }
        return None;
    }
    ui.label("Delete this task?");
    let enabled = revision.is_some();
    let hide = ui
        .add_enabled(enabled, egui::Button::new("Delete task"))
        .on_hover_text("Remove the task from the map. Menda keeps its records.")
        .clicked();
    let erase_label = egui::RichText::new("Delete all data").color(ui.visuals().error_fg_color);
    let erase = ui
        .add_enabled(enabled, egui::Button::new(erase_label))
        .on_hover_text(
            "Erase the task's records, runs, and logs. Files in the project folder stay.",
        )
        .clicked();
    let id = id.to_owned();
    let choice = revision.and_then(|expected_revision| {
        if hide {
            Some(Operation::DeleteTodo {
                id,
                expected_revision,
            })
        } else if erase {
            Some(Operation::PurgeTodo {
                id,
                expected_revision,
            })
        } else {
            None
        }
    });
    if ui.button("Cancel").clicked() || choice.is_some() {
        *confirm = None;
    }
    choice
}

fn start_command(
    ctx: egui::Context,
    task_id: String,
    app_data: AppData,
    operation: Operation,
) -> Result<Command> {
    let (send, reply) = mpsc::channel();
    std::thread::Builder::new()
        .name("menda-task-delete".into())
        .spawn(move || {
            let result = super::runtime().and_then(|runtime| {
                runtime.block_on(async {
                    match client::request(&app_data, operation).await? {
                        ResponseBody::Deleted { .. } => Ok(()),
                        _ => bail!("Expected a task deletion reply."),
                    }
                })
            });
            let _ = send.send(result);
            ctx.request_repaint();
        })?;
    Ok(Command { task_id, reply })
}

const TASK_MENU_WIDTH: f32 = 322.0;
const TASK_MENU_MAX_WIDTH: f32 = 760.0;
const TASK_MENU_MIN_SIZE: [f32; 2] = [300.0, 64.0];
const TASK_MENU_FALLBACK_HEIGHT: f32 = 240.0;

#[derive(Clone, Copy, Debug, Default)]
struct TaskMenuFit {
    content: Option<f32>,
    user_height: bool,
}

pub(super) fn show_panel(ctx: &Context, contents: impl FnOnce(&mut Ui)) {
    let id = task_menu_id();
    let fit_id = id.with("fit");
    let screen = ctx.screen_rect();
    let frame = panel_frame();
    let chrome = frame.total_margin().sum();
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
        .frame(frame)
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

// Copies the private edge IDs of `resize_interaction` in egui 0.31 `containers/window.rs`.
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

pub(super) fn task_menu_id() -> egui::Id {
    egui::Id::new("task-menu")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded_state() -> State {
        State {
            revision: 1,
            latest_step_event_id: None,
            latest_workflow_id: None,
            sessions: Vec::new(),
            latest_output_id: None,
        }
    }

    #[test]
    fn agent_controls_need_the_task_state_and_no_pending_delete_for_the_task() {
        let mut menu = Menu::default();
        menu.refresh_state("shown-task", Some(loaded_state()));
        assert_eq!(
            menu.state_for_agent_controls("shown-task"),
            Some(&loaded_state())
        );
        assert_eq!(menu.state_for_agent_controls("other-task"), None);

        let (_send, reply) = mpsc::channel();
        menu.command = Some(Command {
            task_id: "shown-task".into(),
            reply,
        });
        assert_eq!(menu.state_for_agent_controls("shown-task"), None);
    }
}
