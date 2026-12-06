//! A task's agent terminal and the session controls that Overview shows for it.

use eframe::egui::{self, Color32, Context, Ui};

use super::pty::{self, Terminal};
use super::{LaunchFailure, Sessions, SlotKey, TerminalRequest, TerminalState};
use crate::app_data::AppData;
use crate::core::agent::Provider;
use crate::core::exec::SessionStatus;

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

    pub(in crate::ui) fn show_agent_controls(
        &mut self,
        ui: &mut Ui,
        task: (&str, &str),
        session: Option<&SessionStatus>,
        connection: TaskConnectionStatus,
        app_data: &AppData,
    ) {
        let AgentControls { notice, action } = self.agent_controls(task.0, session, connection);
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
    use std::sync::mpsc;

    use super::super::Slot;
    use super::super::launch::Refused;
    use super::*;

    const EXECUTION: &str = "newest-execution";
    const EXITED: AgentExit = AgentExit {
        resumed: false,
        exit_code: Some(0),
        submitted_input: false,
    };

    #[derive(Clone, Copy, Debug)]
    enum Record {
        Active,
        Resumable,
        Unresumable,
    }

    fn session(provider: Provider, record: Record) -> SessionStatus {
        let (active, resumable) = match record {
            Record::Active => (true, true),
            Record::Resumable => (false, true),
            Record::Unresumable => (false, false),
        };
        serde_json::from_value(serde_json::json!({
            "id": EXECUTION, "kind": "interactive", "provider": provider,
            "attention": "idle", "active": active, "resumable": resumable,
        }))
        .expect("session status fixture")
    }

    fn resume(provider: Provider) -> AgentAction {
        AgentAction::Resume {
            provider,
            execution_id: EXECUTION.into(),
        }
    }

    fn with_error(action: AgentAction, message: &str) -> AgentControls {
        AgentControls {
            notice: Some(Notice::LaunchError(message.into())),
            action,
        }
    }

    #[test]
    fn a_task_without_a_session_offers_both_providers() {
        for data in [
            TaskConnectionStatus::Connected,
            TaskConnectionStatus::Disconnected,
        ] {
            assert_eq!(
                AgentControls::for_task(None, data, AgentTerminal::Absent),
                AgentControls::new(AgentAction::ChooseProvider),
                "{data:?}"
            );
        }
    }

    #[test]
    fn a_hidden_live_terminal_is_shown_again_even_while_waiting_for_saved_data() {
        let running = session(Provider::Claude, Record::Active);
        for data in [
            TaskConnectionStatus::Connected,
            TaskConnectionStatus::Disconnected,
        ] {
            assert_eq!(
                AgentControls::for_task(
                    Some(&running),
                    data,
                    AgentTerminal::Running(Provider::Claude)
                ),
                AgentControls::new(AgentAction::ShowHiddenTerminal(Provider::Claude)),
                "{data:?}"
            );
        }
    }

    #[test]
    fn a_closed_resumable_session_resumes_the_newest_execution() {
        let closed = session(Provider::Codex, Record::Resumable);
        for slot in [AgentTerminal::Absent, AgentTerminal::Exited(EXITED)] {
            assert_eq!(
                AgentControls::for_task(Some(&closed), TaskConnectionStatus::Connected, slot),
                AgentControls::new(resume(Provider::Codex)),
                "{slot:?}"
            );
        }
    }

    #[test]
    fn a_resume_waits_for_saved_data_from_a_connected_feed() {
        for record in [Record::Resumable, Record::Active] {
            let saved = session(Provider::Codex, record);
            assert_eq!(
                AgentControls::for_task(
                    Some(&saved),
                    TaskConnectionStatus::Disconnected,
                    AgentTerminal::Absent
                ),
                AgentControls::new(AgentAction::WaitingForConnection),
                "{record:?}"
            );
        }
    }

    #[test]
    fn an_active_session_without_a_live_terminal_here_is_running_elsewhere() {
        let running = session(Provider::Claude, Record::Active);
        // An ended terminal's exit can still be on its way to the daemon.
        for slot in [AgentTerminal::Absent, AgentTerminal::Exited(EXITED)] {
            assert_eq!(
                AgentControls::for_task(Some(&running), TaskConnectionStatus::Connected, slot),
                AgentControls::new(AgentAction::RunningOutsideWindow),
                "{slot:?}"
            );
        }
    }

    #[test]
    fn a_closed_session_that_cannot_resume_warns_and_offers_both_providers() {
        let closed = session(Provider::Codex, Record::Unresumable);
        for slot in [AgentTerminal::Absent, AgentTerminal::Exited(EXITED)] {
            for data in [
                TaskConnectionStatus::Connected,
                TaskConnectionStatus::Disconnected,
            ] {
                assert_eq!(
                    AgentControls::for_task(Some(&closed), data, slot),
                    AgentControls::cannot_auto_resume(None),
                    "{slot:?} {data:?}"
                );
            }
        }
    }

    #[test]
    fn a_refused_resume_warns_with_the_reason_and_offers_both_providers() {
        let reason = "The original workspace no longer matches the saved directory.";
        let closed = session(Provider::Claude, Record::Resumable);
        for session in [None, Some(&closed)] {
            assert_eq!(
                AgentControls::for_task(
                    session,
                    TaskConnectionStatus::Connected,
                    AgentTerminal::ResumeFailed(&LaunchFailure::Permanent(reason.into()))
                ),
                AgentControls::cannot_auto_resume(Some(reason.into())),
                "{session:?}"
            );
        }
    }

    #[test]
    fn another_failed_resume_shows_its_error_and_the_action_for_the_saved_session() {
        let message = "Could not find claude.";
        let failure = LaunchFailure::Retryable(message.into());
        let failed = AgentTerminal::ResumeFailed(&failure);
        let resumable = session(Provider::Claude, Record::Resumable);
        let running = session(Provider::Claude, Record::Active);
        let unresumable = session(Provider::Claude, Record::Unresumable);
        for (session, data, expected) in [
            (
                Some(&resumable),
                TaskConnectionStatus::Connected,
                with_error(resume(Provider::Claude), message),
            ),
            (
                Some(&resumable),
                TaskConnectionStatus::Disconnected,
                with_error(AgentAction::WaitingForConnection, message),
            ),
            // The failed launch can leave an active record until its exit reaches the daemon.
            (
                Some(&running),
                TaskConnectionStatus::Connected,
                with_error(AgentAction::RunningOutsideWindow, message),
            ),
            (
                Some(&unresumable),
                TaskConnectionStatus::Connected,
                AgentControls::cannot_auto_resume(Some(message.into())),
            ),
            (
                None,
                TaskConnectionStatus::Connected,
                with_error(AgentAction::ChooseProvider, message),
            ),
        ] {
            assert_eq!(
                AgentControls::for_task(session, data, failed),
                expected,
                "{session:?} {data:?}"
            );
        }
    }

    #[test]
    fn a_failed_start_shows_its_error_and_offers_both_providers() {
        // A failed Claude start can leave a closed record with a session ID.
        let closed = session(Provider::Claude, Record::Resumable);
        for session in [None, Some(&closed)] {
            assert_eq!(
                AgentControls::for_task(
                    session,
                    TaskConnectionStatus::Connected,
                    AgentTerminal::StartFailed("Could not find claude.")
                ),
                with_error(AgentAction::ChooseProvider, "Could not find claude."),
                "{session:?}"
            );
        }
    }

    #[test]
    fn a_resume_that_exits_with_an_error_before_any_input_warns_with_the_exit() {
        let failed = AgentTerminal::Exited(AgentExit {
            resumed: true,
            exit_code: Some(1),
            submitted_input: false,
        });
        // The exit can reach the daemon after the terminal ends.
        for record in [Record::Resumable, Record::Active] {
            let saved = session(Provider::Codex, record);
            assert_eq!(
                AgentControls::for_task(Some(&saved), TaskConnectionStatus::Connected, failed),
                AgentControls::cannot_auto_resume(Some("Agent exited (1)".into())),
                "{record:?}"
            );
        }
    }

    #[test]
    fn other_ended_terminals_leave_the_choice_to_the_saved_session() {
        let closed = session(Provider::Codex, Record::Resumable);
        for ending in [
            AgentExit {
                resumed: true,
                exit_code: Some(1),
                submitted_input: true,
            },
            AgentExit {
                resumed: true,
                exit_code: Some(0),
                submitted_input: false,
            },
            // A signal ends the agent without an exit code.
            AgentExit {
                resumed: true,
                exit_code: None,
                submitted_input: false,
            },
            AgentExit {
                resumed: false,
                exit_code: Some(1),
                submitted_input: false,
            },
        ] {
            assert_eq!(
                AgentControls::for_task(
                    Some(&closed),
                    TaskConnectionStatus::Connected,
                    AgentTerminal::Exited(ending)
                ),
                AgentControls::new(resume(Provider::Codex)),
                "{ending:?}"
            );
        }
    }

    #[test]
    fn each_slot_phase_gives_its_offer() {
        let opening = || TerminalState::Launching(mpsc::channel().1);
        let resume_launch = AgentLaunch::Resume {
            provider: Provider::Claude,
            execution_id: EXECUTION.into(),
        };
        let reason = "The original workspace no longer matches the saved directory.";
        let resumable = session(Provider::Claude, Record::Resumable);
        let cases = [
            (
                AgentLaunch::Start(Provider::Codex),
                opening(),
                AgentControls::new(AgentAction::Launching("Opening Codex…")),
            ),
            (
                AgentLaunch::Start(Provider::Claude),
                opening(),
                AgentControls::new(AgentAction::Launching("Opening Claude Code…")),
            ),
            (
                resume_launch.clone(),
                opening(),
                AgentControls::new(AgentAction::Launching("Resuming session…")),
            ),
            (
                AgentLaunch::Start(Provider::Codex),
                TerminalState::LaunchFailed(LaunchFailure::Retryable(
                    "Could not find codex.".into(),
                )),
                with_error(AgentAction::ChooseProvider, "Could not find codex."),
            ),
            (
                AgentLaunch::Start(Provider::Claude),
                TerminalState::LaunchFailed(LaunchFailure::Permanent(reason.into())),
                with_error(AgentAction::ChooseProvider, reason),
            ),
            (
                resume_launch.clone(),
                TerminalState::LaunchFailed(LaunchFailure::Permanent(reason.into())),
                AgentControls::cannot_auto_resume(Some(reason.into())),
            ),
            (
                resume_launch,
                TerminalState::LaunchFailed(LaunchFailure::Retryable(
                    "Menda is not running.".into(),
                )),
                with_error(resume(Provider::Claude), "Menda is not running."),
            ),
        ];
        for (launch, state, expected) in cases {
            let mut sessions = Sessions::default();
            let request = TerminalRequest::Agent(launch);
            let description = format!("{request:?}");
            let slot = Slot {
                request,
                title: "Task · Agent".into(),
                state,
            };
            sessions.slots.insert(SlotKey::agent("task"), slot);
            assert_eq!(
                sessions.agent_controls("task", Some(&resumable), TaskConnectionStatus::Connected),
                expected,
                "{description}"
            );
        }
        assert_eq!(
            Sessions::default().agent_controls(
                "task",
                Some(&resumable),
                TaskConnectionStatus::Connected
            ),
            AgentControls::new(resume(Provider::Claude)),
            "a task without a slot"
        );
    }

    #[test]
    fn each_action_owns_its_availability_and_hover() {
        for (action, enabled, hover) in [
            (AgentAction::ChooseProvider, false, None),
            (AgentAction::Launching("Resuming session…"), false, None),
            (
                AgentAction::ShowHiddenTerminal(Provider::Claude),
                true,
                Some("Show the hidden Claude Code terminal."),
            ),
            (
                resume(Provider::Codex),
                true,
                Some("Resume the Codex conversation."),
            ),
            (
                AgentAction::WaitingForConnection,
                false,
                Some("Waiting for saved task data."),
            ),
            (
                AgentAction::RunningOutsideWindow,
                false,
                Some("The session is running outside this window."),
            ),
        ] {
            assert_eq!(action.enabled(), enabled, "{action:?}");
            assert_eq!(action.hover().as_deref(), hover, "{action:?}");
        }
    }

    #[test]
    fn performing_a_disabled_action_starts_nothing() {
        let directory = tempfile::tempdir().expect("private test directory");
        let app_data = AppData::prepare(&directory.path().join("data")).expect("prepare test data");
        let ctx = Context::default();
        let mut sessions = Sessions::default();
        for action in [
            AgentAction::ChooseProvider,
            AgentAction::Launching("Resuming session…"),
            AgentAction::WaitingForConnection,
            AgentAction::RunningOutsideWindow,
        ] {
            sessions.perform(&ctx, ("task", "Task"), action.clone(), &app_data);
            assert!(sessions.slots.is_empty(), "{action:?} adds no slot");
            assert!(sessions.shown.is_none(), "{action:?} shows nothing");
        }
    }

    #[test]
    fn only_a_daemon_error_reply_is_a_refusal() {
        let refused = anyhow::Error::from(Refused("Missing provider session ID.".into()));
        assert_eq!(
            LaunchFailure::new(refused),
            LaunchFailure::Permanent("Missing provider session ID.".into())
        );
        for error in [
            anyhow::anyhow!("Could not find /bin/claude."),
            anyhow::anyhow!("agent launch worker exited"),
            anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::ConnectionRefused)),
        ] {
            let message = format!("{error:#}");
            assert_eq!(LaunchFailure::new(error), LaunchFailure::Retryable(message));
        }
    }
}
