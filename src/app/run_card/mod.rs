//! Tabs for the selected task: prompt and run controls, sessions and plan, outputs, and deletion.

mod plan;
mod reported;

use std::collections::HashMap;
use std::sync::mpsc;

use anyhow::{Result, bail};
use eframe::egui::{self, Ui};
use egui_phosphor::regular;

use crate::core::execution::{Kind, Summary};
use crate::core::settings::Provider;
use crate::ipc::{Operation, ResponseBody, Todo, client};
use crate::paths::AppPaths;

use super::hex_button::hex_button;
use super::terminal::Sessions;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct State {
    pub revision: i64,
    pub latest: Option<Summary>,
    pub latest_step_event_id: Option<i64>,
    pub latest_workflow_id: Option<i64>,
    pub sessions: Vec<crate::core::execution::SessionStatus>,
    pub latest_output_id: Option<i64>,
}

impl State {
    pub fn saved(task: &Todo) -> Self {
        Self {
            revision: task.revision,
            latest_step_event_id: task.latest_step_event_id,
            latest_workflow_id: task.latest_workflow_id,
            sessions: task.sessions.clone(),
            latest_output_id: task.latest_output_id,
            latest: task
                .latest_run
                .clone()
                .or_else(|| task.execution.as_ref().and_then(Summary::from_run)),
        }
    }
}

#[derive(Default)]
struct Draft {
    prompt: String,
    error: Option<String>,
}

enum Reply {
    Saved(State),
    Deleted,
}

struct Command {
    task_id: String,
    clear_prompt: bool,
    reply: mpsc::Receiver<Result<Reply>>,
}

/// The sections of the selected-task card.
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
}

#[derive(Default)]
pub(super) struct Card {
    drafts: HashMap<String, Draft>,
    state: Option<(String, State)>,
    command: Option<Command>,
    reported: Option<reported::Results>,
    plan: plan::Section,
    confirm_delete: Option<String>,
    /// The shown tab and the task it belongs to. Another task starts on Overview.
    tab: Option<(String, Tab)>,
}

impl Card {
    pub fn sync(&mut self) -> Option<String> {
        let command = self.command.as_ref()?;
        let reply = match command.reply.try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("Run command worker stopped."))
            }
        };
        let command = self.command.take()?;
        match reply {
            Ok(Reply::Deleted) => {
                self.drafts.remove(&command.task_id);
                if self
                    .state
                    .as_ref()
                    .is_some_and(|(id, _)| id == &command.task_id)
                {
                    self.state = None;
                }
                return Some(command.task_id);
            }
            Ok(Reply::Saved(state)) => {
                let draft = self.drafts.entry(command.task_id.clone()).or_default();
                draft.error = None;
                if command.clear_prompt {
                    draft.prompt.clear();
                }
                if self.state.as_ref().is_none_or(|(id, prior)| {
                    id != &command.task_id || state.revision >= prior.revision
                }) {
                    self.state = Some((command.task_id, state));
                }
            }
            Err(error) => {
                self.drafts.entry(command.task_id).or_default().error = Some(format!("{error:#}"));
            }
        }
        None
    }

    pub fn deselect(&mut self) {
        self.reported = None;
        self.confirm_delete = None;
        self.tab = None;
    }

    /// Draw one hexagon button for each tab and return the tab to show for task `id`.
    ///
    /// Another task starts on Overview. Leaving Settings cancels a pending deletion.
    fn tab_bar(&mut self, ui: &mut Ui, id: &str) -> Tab {
        let shown = match &self.tab {
            Some((selected, tab)) if selected == id => *tab,
            _ => {
                self.confirm_delete = None;
                Tab::Overview
            }
        };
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

    pub fn show(
        &mut self,
        ui: &mut Ui,
        task: (&str, &str),
        state: Option<State>,
        paths: &AppPaths,
        terminals: &mut Sessions,
    ) {
        let (id, title) = task;
        let connected = state.is_some();
        if let Some(next) = state
            && self
                .state
                .as_ref()
                .is_none_or(|(selected, prior)| selected != id || next.revision >= prior.revision)
        {
            self.state = Some((id.to_owned(), next));
        }
        let chosen = self.tab_bar(ui, id);
        ui.separator();

        let state = self
            .state
            .as_ref()
            .filter(|(selected, _)| selected == id)
            .map(|(_, state)| state);
        let latest = state.and_then(|state| state.latest.as_ref());
        let pending = self.command.is_some();
        let selected = Selected {
            id,
            title,
            state,
            connected,
            pending,
            ready: connected && !pending && latest.is_none_or(|run| run.phase.stopped()),
            paths,
        };
        let draft = self.drafts.entry(id.to_owned()).or_default();
        status_strip(ui, connected, latest.is_some(), pending, draft);
        if state.and_then(|state| state.latest_output_id).is_none()
            || self
                .reported
                .as_ref()
                .is_some_and(|results| results.task_id != id)
        {
            self.reported = None;
        }

        // The plan loads only while Monitoring or its expanded window is shown.
        // The reported results load only while Outputs is shown.
        if chosen == Tab::Monitoring || self.plan.is_expanded_for(id) {
            let markers = state.and_then(|state| {
                state
                    .latest_workflow_id
                    .map(|workflow| (workflow, state.latest_step_event_id))
            });
            self.plan.sync(ui.ctx(), id, markers, paths);
        }
        let operation = match chosen {
            Tab::Overview => {
                let launchers = self
                    .command
                    .as_ref()
                    .is_none_or(|command| command.task_id != id);
                overview(ui, &selected, draft, launchers, terminals)
            }
            Tab::Monitoring => {
                monitoring(ui, &selected, &mut self.plan, terminals);
                None
            }
            Tab::Outputs => {
                outputs(ui, &selected, &mut self.reported, terminals);
                None
            }
            Tab::Settings => {
                let revision = state.map(|state| state.revision).filter(|_| selected.ready);
                delete_controls(ui, &mut self.confirm_delete, id, revision)
            }
        };
        self.plan.show_expanded(ui.ctx(), id);
        if let Some(operation) = operation {
            draft.error = None;
            match start_command(ui.ctx().clone(), id.to_owned(), paths.clone(), operation) {
                Ok(command) => self.command = Some(command),
                Err(error) => draft.error = Some(error.to_string()),
            }
        }
    }
}

/// The selected task and the facts that each tab reads.
struct Selected<'card> {
    id: &'card str,
    title: &'card str,
    state: Option<&'card State>,
    connected: bool,
    pending: bool,
    /// The task is connected, has no pending command, and has no active run.
    ready: bool,
    paths: &'card AppPaths,
}

impl Selected<'_> {
    fn latest(&self) -> Option<&Summary> {
        self.state.and_then(|state| state.latest.as_ref())
    }
}

/// Show the manual launchers, the prompt, and the Run and Stop buttons.
fn overview(
    ui: &mut Ui,
    task: &Selected<'_>,
    draft: &mut Draft,
    launchers: bool,
    terminals: &mut Sessions,
) -> Option<Operation> {
    let latest = task.latest();
    if task.state.is_some() && launchers {
        terminals.manual_buttons(ui, task.id, task.paths, task.title, latest.is_none());
        ui.separator();
    }
    ui.label("Prompt");
    ui.add_enabled(
        !task.pending,
        egui::TextEdit::multiline(&mut draft.prompt)
            .desired_rows(3)
            .desired_width(f32::INFINITY)
            .hint_text("Enter a prompt for Codex"),
    );
    let mut operation = None;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                task.ready && !draft.prompt.trim().is_empty(),
                egui::Button::new("Run"),
            )
            .clicked()
            && let Some(state) = task.state
        {
            operation = Some(Operation::Run {
                id: task.id.to_owned(),
                expected_revision: state.revision,
                prompt: draft.prompt.clone(),
            });
        }
        if let Some(run) = latest.filter(|run| run.phase.active())
            && ui
                .add_enabled(
                    task.connected && !task.pending && !run.cancellation_requested,
                    egui::Button::new("Stop"),
                )
                .clicked()
        {
            operation = Some(Operation::Stop {
                id: task.id.to_owned(),
                execution_id: run.id.clone(),
            });
        }
    });
    operation
}

/// Show resumable sessions, the plan, the latest agent session, and earlier terminals.
/// Show an empty-state label when there is none of these.
fn monitoring(
    ui: &mut Ui,
    task: &Selected<'_>,
    plan: &mut plan::Section,
    terminals: &mut Sessions,
) {
    let (id, title, paths) = (task.id, task.title, task.paths);
    let mut drawn = false;
    let sessions = task
        .state
        .map_or(&[][..], |state| state.sessions.as_slice());
    for session in sessions {
        if task.connected
            && session.kind == Kind::Interactive
            && !session.active
            && session.resumable
        {
            let provider = match session.provider {
                Provider::Codex => "Codex",
                Provider::Claude => "Claude Code",
            };
            let short_id: String = session.id.chars().take(8).collect();
            let label = format!("Resume {provider} session {short_id}");
            terminals.task_button(ui, id, &session.id, paths, title, &label);
            drawn = true;
        }
    }
    drawn |= plan.show(ui, id);
    let latest = task.latest();
    if task.connected
        && let Some(run) = latest
        && run.phase.stopped()
        && run.session_id.is_some()
    {
        terminals.task_button(ui, id, &run.id, paths, title, "Open agent session");
        drawn = true;
    }
    drawn |= terminals.earlier_buttons(ui, id, latest.map(|run| run.id.as_str()));
    if !drawn {
        ui.label("No sessions or plan yet.");
    }
}

/// Show the open Neovim editors and the reported results.
/// Show an empty-state label when there is none of these.
fn outputs(
    ui: &mut Ui,
    task: &Selected<'_>,
    reported: &mut Option<reported::Results>,
    terminals: &mut Sessions,
) {
    let editors = terminals.editor_buttons(ui, task.id);
    if let Some(latest_output) = task.state.and_then(|state| state.latest_output_id) {
        reported
            .get_or_insert_with(|| reported::Results::new(task.id.to_owned()))
            .show(ui, latest_output, task.paths, terminals);
    } else if !editors {
        ui.label("No outputs yet.");
    }
}

/// Show the daemon connection, the last command error, and a pending command on every tab.
fn status_strip(ui: &mut Ui, connected: bool, has_run: bool, pending: bool, draft: &Draft) {
    if !connected {
        if has_run {
            ui.label("Daemon connection interrupted. The displayed run state may be out of date.");
        } else {
            ui.label("Waiting for the daemon.");
        }
    }
    if let Some(error) = &draft.error {
        ui.colored_label(egui::Color32::LIGHT_RED, error);
    }
    if pending {
        ui.spinner();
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
            .on_disabled_hover_text("Stop the task before you delete it.")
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
            "Erase the task's records, runs, and logs. The Git worktree and branch stay.",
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
    paths: AppPaths,
    operation: Operation,
) -> Result<Command> {
    let clear_prompt = matches!(operation, Operation::Run { .. });
    let (send, reply) = mpsc::channel();
    std::thread::Builder::new()
        .name("menda-run-command".into())
        .spawn(move || {
            let result = super::runtime().and_then(|runtime| {
                runtime.block_on(async {
                    match client::request(&paths, operation).await? {
                        ResponseBody::Mutation { change, .. } => {
                            Ok(Reply::Saved(State::saved(&change.todo)))
                        }
                        ResponseBody::Deleted { .. } => Ok(Reply::Deleted),
                        _ => bail!("Expected a saved run state or a deletion."),
                    }
                })
            });
            let _ = send.send(result);
            ctx.request_repaint();
        })?;
    Ok(Command {
        task_id,
        clear_prompt,
        reply,
    })
}
