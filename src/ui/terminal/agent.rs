//! A task's agent terminal and the session controls that Overview shows for it.

use eframe::egui::{self, Color32, Context, Ui};

use super::pty::{self, Terminal};
use super::{LaunchFailure, Sessions, SlotKey, TerminalRequest, TerminalState};
use crate::app_data::AppData;
use crate::core::agent::Provider;
use crate::core::exec::SessionStatus;
use crate::core::task::UnreadReply;

const PROVIDERS: [Provider; 2] = [Provider::Codex, Provider::Claude];
const RESUME: &str = "Resume agent session";
const UNRESUMABLE: &str = "Session can't be auto resumed.";

pub(super) fn name(provider: Provider) -> &'static str {
    match provider {
        Provider::Codex => "Codex",
        Provider::Claude => "Claude Code",
    }
}

fn open_label(provider: Provider) -> &'static str {
    match provider {
        Provider::Codex => "Open Codex",
        Provider::Claude => "Open Claude Code",
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AgentLaunch {
    Start(Provider),
    Resume {
        provider: Provider,
        execution_id: String,
    },
}

impl AgentLaunch {
    pub(super) fn provider(&self) -> Provider {
        match self {
            Self::Start(provider) | Self::Resume { provider, .. } => *provider,
        }
    }

    pub(super) fn preparing_label(&self) -> &'static str {
        match self {
            Self::Start(Provider::Codex) => "Opening Codex…",
            Self::Start(Provider::Claude) => "Opening Claude Code…",
            Self::Resume { .. } => "Resuming session…",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum TaskConnectionStatus {
    Connected,
    Disconnected,
}

#[derive(Clone, Copy, Debug)]
enum AgentTerminal<'terminal> {
    Absent,
    Launching(&'static str),
    Running(Provider),
    Exited(AgentExit),
    StartFailed(&'terminal str),
    ResumeFailed(&'terminal LaunchFailure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AgentExit {
    resumed: bool,
    exit_code: Option<i32>,
    submitted_input: bool,
}

impl AgentExit {
    fn new(launch: &AgentLaunch, terminal: &Terminal) -> Self {
        Self {
            resumed: matches!(launch, AgentLaunch::Resume { .. }),
            exit_code: terminal.exit_code,
            submitted_input: terminal.submitted_input(),
        }
    }

    // A provider exits with an error when it cannot load the conversation, for example
    // `codex resume` with an unknown session ID. Menda still records a confirmed stop.
    fn failed_resume_message(self) -> Option<String> {
        match self {
            Self {
                resumed: true,
                exit_code: Some(code),
                submitted_input: false,
            } if code != 0 => Some(pty::exit_message(Some(code))),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Notice {
    CannotAutoResume { last_resume_error: Option<String> },
    LaunchError(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum AgentAction {
    ChooseProvider,
    Launching(&'static str),
    ShowHiddenTerminal(Provider),
    Resume {
        provider: Provider,
        execution_id: String,
    },
    WaitingForConnection,
    RunningOutsideWindow,
}

impl AgentAction {
    // `ChooseProvider` has an effect only through `start_agent`, with the provider the user chose.
    fn enabled(&self) -> bool {
        match self {
            Self::ShowHiddenTerminal(_) | Self::Resume { .. } => true,
            Self::ChooseProvider
            | Self::Launching(_)
            | Self::WaitingForConnection
            | Self::RunningOutsideWindow => false,
        }
    }

    fn hover(&self) -> Option<String> {
        match self {
            Self::ChooseProvider | Self::Launching(_) => None,
            Self::ShowHiddenTerminal(provider) => {
                Some(format!("Show the hidden {} terminal.", name(*provider)))
            }
            Self::Resume { provider, .. } => {
                Some(format!("Resume the {} conversation.", name(*provider)))
            }
            Self::WaitingForConnection => Some("Waiting for saved task data.".into()),
            Self::RunningOutsideWindow => {
                Some("The session is running outside this window.".into())
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AgentControls {
    notice: Option<Notice>,
    action: AgentAction,
}

impl AgentControls {
    // `session` is the task's first session: its newest active session, else its newest session.
    #[must_use]
    fn for_task(
        session: Option<&SessionStatus>,
        connection: TaskConnectionStatus,
        terminal: AgentTerminal<'_>,
    ) -> Self {
        let error = match terminal {
            AgentTerminal::Launching(label) => return Self::new(AgentAction::Launching(label)),
            AgentTerminal::Running(provider) => {
                return Self::new(AgentAction::ShowHiddenTerminal(provider));
            }
            AgentTerminal::StartFailed(message) => {
                return Self {
                    notice: Some(Notice::LaunchError(message.to_owned())),
                    action: AgentAction::ChooseProvider,
                };
            }
            AgentTerminal::ResumeFailed(LaunchFailure::Permanent(message)) => {
                return Self::cannot_auto_resume(Some(message.clone()));
            }
            AgentTerminal::Exited(exit) => match exit.failed_resume_message() {
                Some(message) => return Self::cannot_auto_resume(Some(message)),
                None => None,
            },
            AgentTerminal::ResumeFailed(LaunchFailure::Retryable(message)) => Some(message.clone()),
            AgentTerminal::Absent => None,
        };
        let action = match session {
            None => AgentAction::ChooseProvider,
            Some(session) if !session.active && !session.resumable => {
                return Self::cannot_auto_resume(error);
            }
            Some(_) if connection == TaskConnectionStatus::Disconnected => {
                AgentAction::WaitingForConnection
            }
            Some(session) if session.active => AgentAction::RunningOutsideWindow,
            Some(session) => AgentAction::Resume {
                provider: session.provider,
                execution_id: session.id.clone(),
            },
        };
        Self {
            notice: error.map(Notice::LaunchError),
            action,
        }
    }

    fn new(action: AgentAction) -> Self {
        Self {
            notice: None,
            action,
        }
    }

    fn cannot_auto_resume(last_resume_error: Option<String>) -> Self {
        Self {
            notice: Some(Notice::CannotAutoResume { last_resume_error }),
            action: AgentAction::ChooseProvider,
        }
    }
}

impl Sessions {
    #[must_use]
    fn agent_controls(
        &self,
        task: &str,
        session: Option<&SessionStatus>,
        connection: TaskConnectionStatus,
    ) -> AgentControls {
        AgentControls::for_task(session, connection, self.agent_terminal(task))
    }

    fn agent_terminal(&self, task: &str) -> AgentTerminal<'_> {
        let Some(slot) = self.slots.get(&SlotKey::agent(task)) else {
            return AgentTerminal::Absent;
        };
        let TerminalRequest::Agent(launch) = &slot.request else {
            return AgentTerminal::Absent;
        };
        match (&slot.state, launch) {
            (TerminalState::Launching(_), _) => AgentTerminal::Launching(launch.preparing_label()),
            (TerminalState::Open(terminal), _) if terminal.ended() => {
                AgentTerminal::Exited(AgentExit::new(launch, terminal))
            }
            (TerminalState::Open(_), _) => AgentTerminal::Running(launch.provider()),
            (TerminalState::LaunchFailed(failure), AgentLaunch::Start(_)) => {
                AgentTerminal::StartFailed(failure.message())
            }
            (TerminalState::LaunchFailed(failure), AgentLaunch::Resume { .. }) => {
                AgentTerminal::ResumeFailed(failure)
            }
        }
    }

    // Only a resumed agent that exited with an error before input keeps its slot after Close
    // terminal, so the task does not offer that resume again.
    pub(super) fn close_slot(&mut self, key: SlotKey) {
        let Some(slot) = self.slots.get_mut(&key) else {
            return;
        };
        let failed_resume = match (&slot.request, &slot.state) {
            (TerminalRequest::Agent(launch), TerminalState::Open(terminal)) if terminal.ended() => {
                AgentExit::new(launch, terminal).failed_resume_message()
            }
            _ => None,
        };
        match failed_resume {
            Some(message) => {
                slot.state = TerminalState::LaunchFailed(LaunchFailure::Permanent(message));
            }
            None => {
                self.slots.remove(&key);
            }
        }
    }

    // Return the token for manual acknowledgement only if the conversation is unavailable.
    pub(in crate::ui) fn show_agent_controls(
        &mut self,
        ui: &mut Ui,
        task: (&str, &str),
        session: Option<&SessionStatus>,
        connection: TaskConnectionStatus,
        app_data: &AppData,
        reply: Option<&UnreadReply>,
    ) -> Option<i64> {
        let AgentControls { notice, action } = self.agent_controls(task.0, session, connection);
        let unavailable = reply.filter(|reply| {
            matches!(action, AgentAction::ChooseProvider)
                || matches!(notice, Some(Notice::LaunchError(_)))
                || session.is_some_and(|session| {
                    session.id != reply.execution_id
                        && reply.pending_resume.as_ref() != Some(&session.id)
                })
        });
        match notice {
            Some(Notice::CannotAutoResume { last_resume_error }) => {
                let warning = ui.colored_label(ui.visuals().warn_fg_color, UNRESUMABLE);
                if let Some(error) = last_resume_error {
                    warning.on_hover_text(error);
                }
            }
            Some(Notice::LaunchError(message)) => {
                ui.colored_label(Color32::LIGHT_RED, message);
            }
            None => {}
        }
        let clicked = match &action {
            AgentAction::ChooseProvider => {
                if let Some(provider) = provider_buttons(ui) {
                    self.start_agent(ui.ctx(), task, provider, app_data);
                }
                false
            }
            AgentAction::Launching(label) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(*label);
                });
                false
            }
            AgentAction::ShowHiddenTerminal(_)
            | AgentAction::Resume { .. }
            | AgentAction::WaitingForConnection
            | AgentAction::RunningOutsideWindow => resume_button(ui, &action),
        };
        if clicked {
            self.perform(ui.ctx(), task, action, app_data);
        }
        unavailable.map(|reply| reply.token)
    }

    pub(in crate::ui) fn open_agent(
        &mut self,
        ctx: &Context,
        task: (&str, &str),
        session: Option<&SessionStatus>,
        connection: TaskConnectionStatus,
        provider_for_new_session: Provider,
        app_data: &AppData,
    ) {
        match self.agent_controls(task.0, session, connection).action {
            AgentAction::ChooseProvider => {
                self.start_agent(ctx, task, provider_for_new_session, app_data);
            }
            action => self.perform(ctx, task, action, app_data),
        }
    }

    fn perform(
        &mut self,
        ctx: &Context,
        task: (&str, &str),
        action: AgentAction,
        app_data: &AppData,
    ) {
        if !action.enabled() {
            return;
        }
        match action {
            AgentAction::ShowHiddenTerminal(_) => self.show(ctx, SlotKey::agent(task.0)),
            AgentAction::Resume {
                provider,
                execution_id,
            } => {
                let launch = AgentLaunch::Resume {
                    provider,
                    execution_id,
                };
                self.launch_agent(ctx, task, launch, app_data);
            }
            AgentAction::ChooseProvider
            | AgentAction::Launching(_)
            | AgentAction::WaitingForConnection
            | AgentAction::RunningOutsideWindow => {}
        }
    }

    fn start_agent(
        &mut self,
        ctx: &Context,
        task: (&str, &str),
        provider: Provider,
        app_data: &AppData,
    ) {
        self.launch_agent(ctx, task, AgentLaunch::Start(provider), app_data);
    }

    fn launch_agent(
        &mut self,
        ctx: &Context,
        task: (&str, &str),
        launch: AgentLaunch,
        app_data: &AppData,
    ) {
        let (id, title) = task;
        let title = format!("{title} · {}", name(launch.provider()));
        self.start(
            ctx,
            id,
            TerminalRequest::Agent(launch),
            title,
            app_data.clone(),
        );
    }
}

fn provider_buttons(ui: &mut Ui) -> Option<Provider> {
    ui.horizontal_wrapped(|ui| {
        let mut chosen = None;
        for provider in PROVIDERS {
            let hover = format!("Start a new {} session.", name(provider));
            if ui
                .button(open_label(provider))
                .on_hover_text(hover)
                .clicked()
            {
                chosen = Some(provider);
            }
        }
        chosen
    })
    .inner
}

fn resume_button(ui: &mut Ui, action: &AgentAction) -> bool {
    let button = ui.add_enabled(action.enabled(), egui::Button::new(RESUME));
    match action.hover() {
        Some(hover) => button.on_hover_text(&hover).on_disabled_hover_text(hover),
        None => button,
    }
    .clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(provider: Provider, active: bool) -> SessionStatus {
        serde_json::from_value(serde_json::json!({
            "id": "newest-execution", "kind": "interactive", "provider": provider,
            "attention": "idle", "active": active, "resumable": true,
        }))
        .expect("session status fixture")
    }

    #[test]
    fn only_a_resume_that_exits_with_an_error_before_input_fails() {
        let exit = |resumed, exit_code, submitted_input| AgentExit {
            resumed,
            exit_code,
            submitted_input,
        };
        assert_eq!(
            exit(true, Some(1), false)
                .failed_resume_message()
                .as_deref(),
            Some("Agent exited (1)")
        );
        for other in [
            exit(true, Some(1), true),
            exit(true, Some(0), false),
            // A signal ends the agent without an exit code.
            exit(true, None, false),
            exit(false, Some(1), false),
        ] {
            assert_eq!(other.failed_resume_message(), None, "{other:?}");
        }
    }

    #[test]
    fn controls_while_saved_task_data_is_behind_this_window() {
        let resumable = session(Provider::Claude, false);
        let running = session(Provider::Claude, true);
        let exited = AgentTerminal::Exited(AgentExit {
            resumed: false,
            exit_code: Some(0),
            submitted_input: true,
        });
        let failure = LaunchFailure::Retryable("Menda is not running.".into());
        for (session, connection, terminal, expected) in [
            (
                Some(&running),
                TaskConnectionStatus::Disconnected,
                AgentTerminal::Running(Provider::Claude),
                AgentControls::new(AgentAction::ShowHiddenTerminal(Provider::Claude)),
            ),
            (
                Some(&resumable),
                TaskConnectionStatus::Disconnected,
                AgentTerminal::Absent,
                AgentControls::new(AgentAction::WaitingForConnection),
            ),
            // The exit of an ended terminal can still be on its way to the daemon.
            (
                Some(&running),
                TaskConnectionStatus::Connected,
                exited,
                AgentControls::new(AgentAction::RunningOutsideWindow),
            ),
            // A failed resume can leave an active record until its exit reaches the daemon.
            (
                Some(&running),
                TaskConnectionStatus::Connected,
                AgentTerminal::ResumeFailed(&failure),
                AgentControls {
                    notice: Some(Notice::LaunchError("Menda is not running.".into())),
                    action: AgentAction::RunningOutsideWindow,
                },
            ),
        ] {
            assert_eq!(
                AgentControls::for_task(session, connection, terminal),
                expected,
                "{connection:?} {terminal:?}"
            );
        }
    }
}
