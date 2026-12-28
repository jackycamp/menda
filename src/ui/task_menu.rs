//! The side panel for one task.

pub(super) mod keys;
mod outputs;
mod plan;
mod plan_graph;

use std::collections::HashMap;
use std::sync::mpsc;

use anyhow::{Result, bail};
use eframe::egui::{self, Context, Key, Modifiers, Ui};
use egui_phosphor::regular;

use crate::app_data::AppData;
use crate::core::agent::Provider;
use crate::core::geom::HexCell;
use crate::core::task::{ManualStatus, UnreadReply};
use crate::ipc::{Operation, ResponseBody, Task, client};

use self::keys::TabStep;
use super::hex_button;
use super::map::Status;
use super::panel::{self, PanelWindow};
use super::terminal::{Sessions, TaskConnectionStatus};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct State {
    pub(super) revision: i64,
    latest_step_event_id: Option<i64>,
    latest_workflow_id: Option<i64>,
    pub(super) sessions: Vec<crate::core::exec::SessionStatus>,
    latest_output_id: Option<i64>,
    manual_status: Option<ManualStatus>,
    unread_reply: Option<UnreadReply>,
}

impl State {
    pub(super) fn saved(task: &Task) -> Self {
        Self {
            revision: task.revision,
            latest_step_event_id: task.latest_step_event_id,
            latest_workflow_id: task.latest_workflow_id,
            sessions: task.sessions.clone(),
            latest_output_id: task.latest_output_id,
            manual_status: task.manual_status,
            unread_reply: task.unread_reply.clone(),
        }
    }
}

pub(super) struct TaskCard<'a> {
    pub(super) id: &'a str,
    pub(super) title: &'a str,
    pub(super) objective: &'a str,
}

struct Command {
    task_id: String,
    removes_task: bool,
    reply: mpsc::Receiver<Result<()>>,
}

const STATUS_CHOICES: [Option<ManualStatus>; 8] = [
    None,
    Some(ManualStatus::Idle),
    Some(ManualStatus::Running),
    Some(ManualStatus::Waiting),
    Some(ManualStatus::Blocked),
    Some(ManualStatus::Failed),
    Some(ManualStatus::Completed),
    Some(ManualStatus::Stopped),
];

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
    status_list: Option<egui::Id>,
    status_list_open: bool,
    status_list_requested: bool,
    status_highlight: Option<usize>,
}

impl Menu {
    pub(super) fn sync(&mut self) -> Option<String> {
        let command = self.command.as_ref()?;
        let reply = match command.reply.try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("Task menu command worker stopped."))
            }
        };
        let command = self.command.take()?;
        match reply {
            Ok(()) => {
                self.errors.remove(&command.task_id);
                if !command.removes_task {
                    return None;
                }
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

    #[cfg(test)]
    pub(super) fn command_pending(&self) -> bool {
        self.command.is_some()
    }

    pub(super) fn take_status_list_open(&mut self) -> bool {
        std::mem::take(&mut self.status_list_open)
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
        let removal_pending = self
            .command
            .as_ref()
            .is_some_and(|command| command.removes_task && command.task_id == id);
        self.state
            .as_ref()
            .filter(|(selected, _)| selected == id && !removal_pending)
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

    pub(super) fn open_status_list(&mut self, id: &str) {
        self.tab = Some((id.to_owned(), Tab::Overview));
        self.status_list_requested = true;
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        card: TaskCard<'_>,
        opened: Opened,
        state: Option<State>,
        app_data: &AppData,
        terminals: &mut Sessions,
    ) {
        let TaskCard {
            id,
            title,
            objective,
        } = card;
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
        let list_usable = ready && ui.is_enabled();
        let open_requested = std::mem::take(&mut self.status_list_requested);
        if opened == Opened::Now || chosen != Tab::Overview || !list_usable {
            self.close_status_list(ui.ctx());
        }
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
                let current = state.and_then(|state| state.manual_status);
                let list = ui
                    .add_enabled_ui(ready, |ui| {
                        status_list(ui, id, current, &mut self.status_highlight)
                    })
                    .inner;
                if open_requested && list_usable {
                    // The ID that egui's private `ComboBox::widget_to_popup_id` gives.
                    ui.memory_mut(|memory| memory.open_popup(list.button.with("popup")));
                    ui.ctx().request_repaint();
                }
                self.status_list = Some(list.button);
                self.status_list_open = egui::ComboBox::is_open(ui.ctx(), list.button);
                let mut operation = self.status_operation(id, connected, list.chosen);
                if let Some(state) = self.state_for_agent_controls(id) {
                    let session = state.sessions.first();
                    let unavailable = terminals.show_agent_controls(
                        ui,
                        (id, title),
                        session,
                        connection,
                        app_data,
                    );
                    if let Some(reply) = &state.unread_reply
                        && (unavailable || session.is_some_and(|s| s.id != reply.execution_id))
                        && ui
                            .add_enabled(ready, egui::Button::new("Mark as read"))
                            .clicked()
                    {
                        operation = Some(Operation::MarkReplyRead {
                            id: id.into(),
                            token: reply.token,
                        });
                    }
                }
                instructions(ui, id, objective, opened);
                operation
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
            self.run(ui.ctx(), id, operation, app_data);
        }
    }

    // egui keeps a popup open while its widget is hidden or disabled, and still takes clicks on it.
    fn close_status_list(&self, ctx: &Context) {
        if self
            .status_list
            .is_some_and(|list| egui::ComboBox::is_open(ctx, list))
        {
            ctx.memory_mut(|memory| memory.close_popup());
        }
    }

    fn status_operation(
        &self,
        id: &str,
        connected: bool,
        status: Option<ManualStatus>,
    ) -> Option<Operation> {
        if !connected || self.command.is_some() {
            return None;
        }
        let (_, state) = self.state.as_ref().filter(|(selected, _)| selected == id)?;
        (state.manual_status != status).then(|| Operation::SetTaskStatus {
            id: id.to_owned(),
            expected_revision: state.revision,
            status,
        })
    }

    fn run(&mut self, ctx: &Context, id: &str, operation: Operation, app_data: &AppData) {
        self.errors.remove(id);
        match start_command(ctx.clone(), id.to_owned(), app_data.clone(), operation) {
            Ok(command) => self.command = Some(command),
            Err(error) => {
                self.errors.insert(id.to_owned(), error.to_string());
            }
        }
    }
}

fn status_label(status: Option<ManualStatus>) -> &'static str {
    status.map_or("Automatic", |status| Status::from(status).label())
}

struct StatusList {
    chosen: Option<ManualStatus>,
    button: egui::Id,
}

fn status_list(
    ui: &mut Ui,
    id: &str,
    current: Option<ManualStatus>,
    highlight: &mut Option<usize>,
) -> StatusList {
    let mut chosen = current;
    let button = ui
        .horizontal(|ui| {
            ui.label("Status");
            egui::ComboBox::from_id_salt(("task-status", id))
                .selected_text(status_label(current))
                .show_ui(ui, |ui| {
                    let (up, down, enter) = ui.input_mut(|input| {
                        (
                            input.count_and_consume_key(Modifiers::NONE, Key::ArrowUp)
                                + input.count_and_consume_key(Modifiers::NONE, Key::K),
                            input.count_and_consume_key(Modifiers::NONE, Key::ArrowDown)
                                + input.count_and_consume_key(Modifiers::NONE, Key::J),
                            input.consume_key(Modifiers::NONE, Key::Enter),
                        )
                    });
                    let start = highlight.unwrap_or_else(|| {
                        STATUS_CHOICES
                            .iter()
                            .position(|choice| *choice == current)
                            .unwrap_or_default()
                    });
                    let index = (start + down)
                        .saturating_sub(up)
                        .min(STATUS_CHOICES.len() - 1);
                    *highlight = Some(index);
                    for (row, choice) in STATUS_CHOICES.into_iter().enumerate() {
                        let clicked = ui
                            .selectable_label(row == index, status_label(choice))
                            .clicked();
                        if clicked || (enter && row == index) {
                            chosen = choice;
                        }
                    }
                    if enter {
                        ui.memory_mut(|memory| memory.close_popup());
                    }
                })
                .response
                .id
        })
        .inner;
    if !egui::ComboBox::is_open(ui.ctx(), button) {
        *highlight = None;
    }
    StatusList { chosen, button }
}

fn instructions(ui: &mut Ui, id: &str, objective: &str, opened: Opened) {
    if objective.is_empty() {
        return;
    }
    egui::CollapsingHeader::new("Instructions")
        .id_salt(("task-instructions", id))
        .default_open(true)
        .show(ui, |ui| {
            let area = egui::ScrollArea::vertical()
                .id_salt(("task-objective", id))
                .auto_shrink([false, true])
                .drag_to_scroll(false);
            opened.start_at_top(area).show(ui, |ui| {
                ui.label(objective);
            });
        });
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
    let removes_task = matches!(
        operation,
        Operation::DeleteTodo { .. } | Operation::PurgeTodo { .. }
    );
    let (send, reply) = mpsc::channel();
    std::thread::Builder::new()
        .name("menda-task-command".into())
        .spawn(move || {
            let result = super::runtime().and_then(|runtime| {
                runtime.block_on(async {
                    match (removes_task, client::request(&app_data, operation).await?) {
                        (true, ResponseBody::Deleted { .. })
                        | (
                            false,
                            ResponseBody::Mutation { .. } | ResponseBody::SessionEventIgnored,
                        ) => Ok(()),
                        _ => bail!("Unexpected reply to a task menu command."),
                    }
                })
            });
            let _ = send.send(result);
            ctx.request_repaint();
        })?;
    Ok(Command {
        task_id,
        removes_task,
        reply,
    })
}

const TASK_MENU_SIZE: egui::Vec2 = egui::vec2(420.0, 312.0);
const TASK_MENU_MIN_SIZE: egui::Vec2 = egui::vec2(300.0, 64.0);
const TASK_MENU_MAX_WIDTH: f32 = 760.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Opened {
    Now,
    Earlier,
}

impl Opened {
    pub(super) fn start_at_top(self, area: egui::ScrollArea) -> egui::ScrollArea {
        match self {
            Self::Now => area.vertical_scroll_offset(0.0),
            Self::Earlier => area,
        }
    }
}

/// Shows `contents` for the hex `card`. Each opening of a card starts at its top:
/// the first frame after another card or after a frame without the menu.
pub(super) fn show_panel(ctx: &Context, card: HexCell, contents: impl FnOnce(&mut Ui, Opened)) {
    let window = PanelWindow {
        id: task_menu_id(),
        title: "Task menu",
        default_size: TASK_MENU_SIZE,
        min_size: TASK_MENU_MIN_SIZE,
        max_width: TASK_MENU_MAX_WIDTH,
    };
    let shown_card = task_menu_id().with("shown-card");
    panel::show(ctx, window, |ui| {
        let opened = if !ctx.memory(|memory| memory.areas().visible_last_frame(&ui.layer_id()))
            || ctx.data(|data| data.get_temp::<HexCell>(shown_card)) != Some(card)
        {
            Opened::Now
        } else {
            Opened::Earlier
        };
        ctx.data_mut(|data| data.insert_temp(shown_card, card));
        let scroll = egui::ScrollArea::vertical()
            .auto_shrink(false)
            .drag_to_scroll(false);
        opened
            .start_at_top(scroll)
            .show(ui, |ui| contents(ui, opened));
    });
}

pub(super) fn task_menu_id() -> egui::Id {
    egui::Id::new("task-menu")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked_task() -> Task {
        serde_json::from_value(serde_json::json!({
            "id": "task", "project_id": "project", "title": "Task", "objective": "",
            "acceptance": "", "status": "todo", "revision": 4, "created_at": 0,
            "updated_at": 0, "manual_status": "blocked"
        }))
        .expect("saved task")
    }

    #[test]
    fn a_status_operation_needs_task_data_no_pending_command_and_another_status() {
        let task = blocked_task();
        let mut menu = Menu {
            state: Some((task.id.clone(), State::saved(&task))),
            ..Menu::default()
        };
        assert_eq!(
            menu.status_operation("task", true, None),
            Some(Operation::SetTaskStatus {
                id: "task".into(),
                expected_revision: task.revision,
                status: None,
            })
        );
        assert_eq!(
            menu.status_operation("task", false, None),
            None,
            "no task data from the feed"
        );
        assert_eq!(
            menu.status_operation("task", true, Some(ManualStatus::Blocked)),
            None,
            "the same status"
        );
        assert_eq!(
            menu.status_operation("other", true, None),
            None,
            "data for another task"
        );
        menu.command = Some(Command {
            task_id: "other".into(),
            removes_task: false,
            reply: mpsc::channel().1,
        });
        assert_eq!(
            menu.status_operation("task", true, None),
            None,
            "a pending command"
        );
    }
}
