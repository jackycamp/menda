//! Prompt, run controls, plan, and reported results for the selected task.

mod plan;
mod reported;

use std::collections::HashMap;
use std::sync::mpsc;

use anyhow::{Result, bail};
use eframe::egui::{self, Ui};

use crate::core::execution::{Connection, Kind, OBSERVATION_ATTEMPTS, Summary};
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

struct Command {
    task_id: String,
    clear_prompt: bool,
    reply: mpsc::Receiver<Result<State>>,
}

#[derive(Default)]
pub(super) struct Card {
    drafts: HashMap<String, Draft>,
    state: Option<(String, State)>,
    command: Option<Command>,
    reported: Option<reported::Results>,
    plan: plan::Section,
    /// The run whose Reset waits for a second confirmation.
    confirm_reset: Option<String>,
}

/// The colour of connection and Reset warnings.
const WARNING: egui::Color32 = egui::Color32::from_rgb(230, 170, 60);

impl Card {
    pub fn sync(&mut self) {
        let Some(command) = &self.command else { return };
        let reply = match command.reply.try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("Run command worker stopped."))
            }
        };
        let draft = self.drafts.entry(command.task_id.clone()).or_default();
        match reply {
            Ok(state) => {
                draft.error = None;
                if command.clear_prompt {
                    draft.prompt.clear();
                }
                if self.state.as_ref().is_none_or(|(id, prior)| {
                    id != &command.task_id || state.revision >= prior.revision
                }) {
                    self.state = Some((command.task_id.clone(), state));
                }
            }
            Err(error) => draft.error = Some(format!("{error:#}")),
        }
        self.command = None;
    }

    pub fn deselect(&mut self) {
        self.reported = None;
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
            // A reset run gives the task a clean slate, like a task without a run.
            let clean_slate = latest.is_none_or(|run| run.reset.is_some());
            terminals.manual_buttons(ui, id, paths, title, clean_slate);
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
        let resettable = latest.filter(|run| run.resettable());
        if self
            .confirm_reset
            .as_ref()
            .is_some_and(|run_id| resettable.is_none_or(|run| &run.id != run_id))
        {
            self.confirm_reset = None;
        }
        let confirming = resettable.is_some() && self.confirm_reset.is_some();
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
            if let Some(run) = resettable {
                let enabled = connected && !pending;
                if !confirming {
                    if ui
                        .add_enabled(enabled, egui::Button::new("Reset"))
                        .clicked()
                    {
                        self.confirm_reset = Some(run.id.clone());
                    }
                } else {
                    if ui
                        .add_enabled(enabled, egui::Button::new("Confirm reset"))
                        .clicked()
                    {
                        self.confirm_reset = None;
                        operation = Some(Operation::ResetRun {
                            id: id.to_owned(),
                            execution_id: run.id.clone(),
                        });
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirm_reset = None;
                    }
                }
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
        if let Some(run) = latest {
            run_status(ui, run, confirming);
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
            && run.reset.is_none()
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
        if let Some(operation) = operation {
            draft.error = None;
            match start_command(ui.ctx().clone(), id.to_owned(), paths.clone(), operation) {
                Ok(command) => self.command = Some(command),
                Err(error) => draft.error = Some(error.to_string()),
            }
        }
    }
}

/// Connection, Reset, and recovery lines for the latest run.
fn run_status(ui: &mut Ui, run: &Summary, confirming: bool) {
    let lost = run.connection() == Connection::Lost;
    if run.phase.active() {
        match run.connection() {
            Connection::Healthy => {}
            Connection::Retrying(count) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.colored_label(
                        WARNING,
                        format!(
                            "Connection to the agent was lost. Retrying ({count}/{OBSERVATION_ATTEMPTS})…"
                        ),
                    );
                });
            }
            Connection::Lost => {
                ui.colored_label(
                    WARNING,
                    "Connection to the agent was lost. Stopping the agent…",
                );
            }
        }
    }
    if run.resettable() {
        ui.colored_label(
            WARNING,
            if lost {
                "Connection to the agent was lost. Menda could not confirm that the agent stopped."
            } else {
                "Menda could not confirm that this run stopped."
            },
        );
        let rewind = if run.start_recorded {
            "Then it returns to the branch where the run started and rewinds that branch to the start commit."
        } else {
            "Menda did not record a start commit for this run, so Reset does not rewind."
        };
        if confirming {
            ui.label(format!(
                "Reset stashes all uncommitted changes in {}, including your own changes. {rewind} Reset does not clean Git worktrees that the agent made, and it does not change submodule contents.",
                run.directory.display()
            ));
        } else {
            ui.label(format!(
                "Reset checks only the agent's process group. It never stops a process. If no process in the group runs, Reset stashes the workspace changes. {rewind}"
            ));
        }
    }
    if let Some(reset) = &run.reset {
        ui.label(reset.describe());
    }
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
                    let ResponseBody::Mutation { change, .. } =
                        client::request(&paths, operation).await?
                    else {
                        bail!("Expected a saved run state.");
                    };
                    Ok(State::saved(&change.todo))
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
