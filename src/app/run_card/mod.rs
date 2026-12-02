//! Prompt, run controls, plan, and reported results for the selected task.

mod plan;
mod reported;

use std::collections::HashMap;
use std::sync::mpsc;

use anyhow::{Result, bail};
use eframe::egui::{self, Ui};

use crate::core::execution::{Kind, Summary};
use crate::ipc::{Operation, ResponseBody, Todo, client};
use crate::paths::AppPaths;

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

/// The daemon's answer to a task card command.
enum Reply {
    Saved(State),
    Deleted,
}

struct Command {
    task_id: String,
    clear_prompt: bool,
    reply: mpsc::Receiver<Result<Reply>>,
}

#[derive(Default)]
pub(super) struct Card {
    drafts: HashMap<String, Draft>,
    state: Option<(String, State)>,
    command: Option<Command>,
    reported: Option<reported::Results>,
    plan: plan::Section,
    /// The task whose delete choices are open.
    confirm_delete: Option<String>,
}

impl Card {
    /// Applies a finished command and returns the ID of a task that the daemon deleted.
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
        let state = self
            .state
            .as_ref()
            .filter(|(selected, _)| selected == id)
            .map(|(_, state)| state);
        let latest = state.and_then(|state| state.latest.as_ref());
        let command_for_task = self
            .command
            .as_ref()
            .is_some_and(|command| command.task_id == id);
        if state.is_some() && !command_for_task {
            terminals.manual_buttons(ui, id, paths, title, latest.is_none());
        }
        let draft = self.drafts.entry(id.to_owned()).or_default();
        let pending = self.command.is_some();
        let ready = connected && !pending && latest.is_none_or(|run| run.phase.stopped());
        ui.separator();
        ui.label("Prompt");
        ui.add_enabled(
            !pending,
            egui::TextEdit::multiline(&mut draft.prompt)
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .hint_text("Enter a prompt for Codex"),
        );
        let mut operation = None;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    ready && !draft.prompt.trim().is_empty(),
                    egui::Button::new("Run"),
                )
                .clicked()
                && let Some(state) = state
            {
                operation = Some(Operation::Run {
                    id: id.to_owned(),
                    expected_revision: state.revision,
                    prompt: draft.prompt.clone(),
                });
            }
            if let Some(run) = latest.filter(|run| run.phase.active())
                && ui
                    .add_enabled(
                        connected && !pending && !run.cancellation_requested,
                        egui::Button::new("Stop"),
                    )
                    .clicked()
            {
                operation = Some(Operation::Stop {
                    id: id.to_owned(),
                    execution_id: run.id.clone(),
                });
            }
            if pending {
                ui.spinner();
            }
        });
        if !connected {
            if latest.is_some() {
                ui.label(
                    "Daemon connection interrupted. The displayed run state may be out of date.",
                );
            } else {
                ui.label("Waiting for the daemon.");
            }
        }
        if let Some(error) = &draft.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }

        let sessions = state.map_or(&[][..], |state| state.sessions.as_slice());
        for session in sessions {
            if connected
                && session.kind == Kind::Interactive
                && !session.active
                && session.resumable
            {
                let provider = match session.provider {
                    crate::core::settings::Provider::Codex => "Codex",
                    crate::core::settings::Provider::Claude => "Claude Code",
                };
                let short_id: String = session.id.chars().take(8).collect();
                let label = format!("Resume {provider} session {short_id}");
                terminals.task_button(ui, id, &session.id, paths, title, &label);
            }
        }
        self.plan.show(
            ui,
            id,
            state.and_then(|s| s.latest_workflow_id.map(|id| (id, s.latest_step_event_id))),
            paths,
        );
        if connected
            && let Some(run) = latest
            && run.phase.stopped()
            && run.session_id.is_some()
        {
            terminals.task_button(ui, id, &run.id, paths, title, "Open agent session");
        }
        terminals.earlier_buttons(ui, id, latest.map(|run| run.id.as_str()));
        terminals.editor_buttons(ui, id);
        if let Some(latest_output) = state.and_then(|state| state.latest_output_id) {
            if self
                .reported
                .as_ref()
                .is_some_and(|results| results.task_id != id)
            {
                self.reported = None;
            }
            self.reported
                .get_or_insert_with(|| reported::Results::new(id.to_owned()))
                .show(ui, latest_output, paths, terminals);
        } else {
            self.reported = None;
        }
        let revision = state.map(|state| state.revision);
        if let Some(choice) = delete_controls(
            ui,
            &mut self.confirm_delete,
            id,
            ready.then_some(revision).flatten(),
        ) {
            operation = Some(choice);
        }
        if let Some(operation) = operation {
            draft.error = None;
            match start_command(ui.ctx().clone(), id.to_owned(), paths.clone(), operation) {
                Ok(command) => self.command = Some(command),
                Err(error) => draft.error = Some(error.to_string()),
            }
        }
    }
}

/// Shows the Delete button, or the delete choices after the user clicks it.
fn delete_controls(
    ui: &mut Ui,
    confirm: &mut Option<String>,
    id: &str,
    revision: Option<i64>,
) -> Option<Operation> {
    ui.separator();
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
    let mut choice = None;
    ui.label("Delete this task?");
    ui.add_enabled_ui(revision.is_some(), |ui| {
        if ui
            .button("Delete task")
            .on_hover_text("Remove the task from the map. Menda keeps its records.")
            .clicked()
            && let Some(expected_revision) = revision
        {
            choice = Some(Operation::DeleteTodo {
                id: id.to_owned(),
                expected_revision,
            });
        }
        if ui
            .button(egui::RichText::new("Delete all data").color(ui.visuals().error_fg_color))
            .on_hover_text(
                "Erase the task's records, runs, and logs. The Git worktree and branch stay.",
            )
            .clicked()
            && let Some(expected_revision) = revision
        {
            choice = Some(Operation::PurgeTodo {
                id: id.to_owned(),
                expected_revision,
            });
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
                        _ => bail!("Expected a saved run state."),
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
