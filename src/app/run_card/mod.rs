//! Prompt, run controls, and live output for the selected task.

mod output;
mod plan;
mod reported;

use std::collections::HashMap;
use std::sync::mpsc;

use anyhow::{Result, bail};
use eframe::egui::{self, Ui};

use crate::core::execution::{Phase, Summary};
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

fn run_label(run: &Summary) -> &'static str {
    match run.phase {
        Phase::LaunchIntended => "Starting",
        Phase::Running => "Running",
        Phase::Cancelling => "Stopping",
        Phase::Finished { stopped: false, .. } => "Termination unconfirmed",
        Phase::Finished { success: true, .. } => "Finished",
        Phase::Finished { .. } if run.cancellation_requested => "Stopped",
        Phase::Finished { .. } => "Failed",
        Phase::Interrupted { .. } => "Interrupted",
    }
}

fn run_detail(run: &Summary) -> Option<&str> {
    match &run.phase {
        Phase::Finished { reason, .. } | Phase::Interrupted { reason, .. } => Some(reason),
        _ => None,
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
    output: Option<output::Output>,
    reported: Option<reported::Results>,
    plan: plan::Section,
}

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
        self.output = None;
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
        if state.is_some() && !command_for_task && latest.is_none_or(|run| !run.phase.active()) {
            terminals.manual_buttons(ui, id, paths, title);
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
            use crate::core::execution::Kind;
            use crate::core::settings::Provider;
            let provider = match session.provider {
                Provider::Codex => "Codex",
                Provider::Claude => "Claude Code",
            };
            let kind = match session.kind {
                Kind::Interactive => "Interactive",
                Kind::Autonomous => "Autonomous",
            };
            let mut label = format!("{provider} · {kind} · {}", session.attention.label());
            if sessions.iter().any(|other| {
                other.id != session.id
                    && other.kind == session.kind
                    && other.provider == session.provider
            }) {
                label.push_str(&format!(
                    " · {}",
                    session.id.chars().take(8).collect::<String>()
                ));
            }
            ui.label(label).on_hover_text(&session.id);
            if connected
                && session.kind == Kind::Interactive
                && !session.active
                && session.resumable
            {
                terminals.task_button(ui, id, &session.id, paths, title);
            }
        }
        if let Some(run) = latest {
            ui.label(egui::RichText::new(format!("Codex · {}", run_label(run))).strong())
                .on_hover_text(format!("Run workspace: {}", run.directory.display()));
            if let Some(detail) = run_detail(run) {
                ui.label(detail);
            }
        }
        self.plan.show(
            ui,
            id,
            state.and_then(|s| s.latest_workflow_id.map(|id| (id, s.latest_step_event_id))),
            paths,
        );
        if let Some(run) = latest {
            if self
                .output
                .as_ref()
                .is_none_or(|output| output.run_id != run.id)
            {
                self.output = Some(output::Output::start(
                    run.id.clone(),
                    paths.clone(),
                    ui.ctx().clone(),
                ));
            }
            if let Some(output) = &mut self.output {
                output.show(ui, run.phase.active(), connected);
            }
            if connected && run.phase.stopped() && run.session_id.is_some() {
                terminals.task_button(ui, id, &run.id, paths, title);
            }
        } else {
            self.output = None;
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
