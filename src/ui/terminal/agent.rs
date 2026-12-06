//! A task's agent terminal slot, the session action it offers, and its effect.

use eframe::egui::{self, Color32, Context, Ui};

use super::pty::{self, Terminal};
use super::{Failure, Phase, Request, Sessions, SlotKey};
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
pub(super) enum Launch {
    Start(Provider),
    Resume {
        provider: Provider,
        execution_id: String,
    },
}

impl Launch {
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

// `Waiting` means the menu shows saved task data from before the feed disconnected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum SavedData {
    Current,
    Waiting,
}

#[derive(Clone, Copy, Debug)]
enum SlotState<'slot> {
    Empty,
    Opening(&'static str),
    Live(Provider),
    Ended(Ending),
    StartFailed(&'slot str),
    ResumeRefused(&'slot str),
    ResumeFailed(&'slot str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ending {
    resumed: bool,
    exit_code: Option<i32>,
    submitted_input: bool,
}

impl Ending {
    fn new(launch: &Launch, terminal: &Terminal) -> Self {
        Self {
            resumed: matches!(launch, Launch::Resume { .. }),
            exit_code: terminal.exit_code,
            submitted_input: terminal.submitted_input(),
        }
    }

    // A provider exits with an error when it cannot load the conversation, for example
    // `codex resume` with an unknown session ID. Menda still records a confirmed stop.
    fn refusal_reason(self) -> Option<String> {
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
    // `reason` is why the last resume in this window failed, or `None` if none failed here.
    Unresumable { reason: Option<String> },
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum AgentAction {
    // The user chooses the provider of a new session.
    Open,
    Opening(&'static str),
    Show(Provider),
    Resume {
        provider: Provider,
        execution_id: String,
    },
    Waiting,
    RunningElsewhere,
}

impl AgentAction {
    // `Open` has an effect only through `start_agent`, with the provider the user chose.
    fn enabled(&self) -> bool {
        match self {
            Self::Show(_) | Self::Resume { .. } => true,
            Self::Open | Self::Opening(_) | Self::Waiting | Self::RunningElsewhere => false,
        }
    }

    fn hover(&self) -> Option<String> {
        match self {
            Self::Open | Self::Opening(_) => None,
            Self::Show(provider) => Some(format!("Show the hidden {} terminal.", name(*provider))),
            Self::Resume { provider, .. } => {
                Some(format!("Resume the {} conversation.", name(*provider)))
            }
            Self::Waiting => Some("Waiting for saved task data.".into()),
            Self::RunningElsewhere => Some("The session is running outside this window.".into()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AgentOffer {
    notice: Option<Notice>,
    action: AgentAction,
}

impl AgentOffer {
    fn new(action: AgentAction) -> Self {
        Self {
            notice: None,
            action,
        }
    }

    fn unresumable(reason: Option<String>) -> Self {
        Self {
            notice: Some(Notice::Unresumable { reason }),
            action: AgentAction::Open,
        }
    }
}

// `session` is the task's first session: its newest active session, else its newest session.
#[must_use]
fn offer(session: Option<&SessionStatus>, data: SavedData, slot: SlotState<'_>) -> AgentOffer {
    let error = match slot {
        SlotState::Opening(label) => return AgentOffer::new(AgentAction::Opening(label)),
        SlotState::Live(provider) => return AgentOffer::new(AgentAction::Show(provider)),
        SlotState::StartFailed(message) => {
            return AgentOffer {
                notice: Some(Notice::Error(message.to_owned())),
                action: AgentAction::Open,
            };
        }
        SlotState::ResumeRefused(reason) => {
            return AgentOffer::unresumable(Some(reason.to_owned()));
        }
        SlotState::Ended(ending) => match ending.refusal_reason() {
            Some(reason) => return AgentOffer::unresumable(Some(reason)),
            None => None,
        },
        SlotState::ResumeFailed(message) => Some(message.to_owned()),
        SlotState::Empty => None,
    };
    let action = match session {
        None => AgentAction::Open,
        Some(session) if !session.active && !session.resumable => {
            return AgentOffer::unresumable(error);
        }
        Some(_) if data == SavedData::Waiting => AgentAction::Waiting,
        Some(session) if session.active => AgentAction::RunningElsewhere,
        Some(session) => AgentAction::Resume {
            provider: session.provider,
            execution_id: session.id.clone(),
        },
    };
    AgentOffer {
        notice: error.map(Notice::Error),
        action,
    }
}

impl Sessions {
    #[must_use]
    fn agent_offer(
        &self,
        task: &str,
        session: Option<&SessionStatus>,
        data: SavedData,
    ) -> AgentOffer {
        offer(session, data, self.agent_slot(task))
    }

    fn agent_slot(&self, task: &str) -> SlotState<'_> {
        let Some(slot) = self.slots.get(&SlotKey::agent(task)) else {
            return SlotState::Empty;
        };
        let Request::Agent(launch) = &slot.request else {
            return SlotState::Empty;
        };
        match (&slot.phase, launch) {
            (Phase::Opening(_), _) => SlotState::Opening(launch.preparing_label()),
            (Phase::Open(terminal), _) if terminal.ended() => {
                SlotState::Ended(Ending::new(launch, terminal))
            }
            (Phase::Open(_), _) => SlotState::Live(launch.provider()),
            (Phase::Failed(failure), Launch::Start(_)) => SlotState::StartFailed(failure.message()),
            (Phase::Failed(Failure::Refused(reason)), Launch::Resume { .. }) => {
                SlotState::ResumeRefused(reason)
            }
            (Phase::Failed(Failure::Error(message)), Launch::Resume { .. }) => {
                SlotState::ResumeFailed(message)
            }
        }
    }

    // Only a resumed agent that exited with an error before input stays refused after Close
    // terminal, so the task does not offer that resume again.
    pub(super) fn close_slot(&mut self, key: SlotKey) {
        let Some(slot) = self.slots.get_mut(&key) else {
            return;
        };
        let reason = match (&slot.request, &slot.phase) {
            (Request::Agent(launch), Phase::Open(terminal)) if terminal.ended() => {
                Ending::new(launch, terminal).refusal_reason()
            }
            _ => None,
        };
        match reason {
            Some(reason) => slot.phase = Phase::Failed(Failure::Refused(reason)),
            None => {
                self.slots.remove(&key);
            }
        }
    }

    pub(in crate::ui) fn agent_controls(
        &mut self,
        ui: &mut Ui,
        task: (&str, &str),
        session: Option<&SessionStatus>,
        data: SavedData,
        app_data: &AppData,
    ) {
        let AgentOffer { notice, action } = self.agent_offer(task.0, session, data);
        match notice {
            Some(Notice::Unresumable { reason }) => {
                let warning = ui.colored_label(ui.visuals().warn_fg_color, UNRESUMABLE);
                if let Some(reason) = reason {
                    warning.on_hover_text(reason);
                }
            }
            Some(Notice::Error(message)) => {
                ui.colored_label(Color32::LIGHT_RED, message);
            }
            None => {}
        }
        let clicked = match &action {
            AgentAction::Open => {
                if let Some(provider) = provider_buttons(ui) {
                    self.start_agent(ui.ctx(), task, provider, app_data);
                }
                false
            }
            AgentAction::Opening(label) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(*label);
                });
                false
            }
            AgentAction::Show(_)
            | AgentAction::Resume { .. }
            | AgentAction::Waiting
            | AgentAction::RunningElsewhere => resume_button(ui, &action),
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
            AgentAction::Show(_) => self.show(ctx, SlotKey::agent(task.0)),
            AgentAction::Resume {
                provider,
                execution_id,
            } => {
                let launch = Launch::Resume {
                    provider,
                    execution_id,
                };
                self.launch_agent(ctx, task, launch, app_data);
            }
            AgentAction::Open
            | AgentAction::Opening(_)
            | AgentAction::Waiting
            | AgentAction::RunningElsewhere => {}
        }
    }

    fn start_agent(
        &mut self,
        ctx: &Context,
        task: (&str, &str),
        provider: Provider,
        app_data: &AppData,
    ) {
        self.launch_agent(ctx, task, Launch::Start(provider), app_data);
    }

    fn launch_agent(
        &mut self,
        ctx: &Context,
        task: (&str, &str),
        launch: Launch,
        app_data: &AppData,
    ) {
        let (id, title) = task;
        let title = format!("{title} · {}", name(launch.provider()));
        self.start(ctx, id, Request::Agent(launch), title, app_data.clone());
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
    const EXITED: Ending = Ending {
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

    fn with_error(action: AgentAction, message: &str) -> AgentOffer {
        AgentOffer {
            notice: Some(Notice::Error(message.into())),
            action,
        }
    }

    #[test]
    fn a_task_without_a_session_offers_both_providers() {
        for data in [SavedData::Current, SavedData::Waiting] {
            assert_eq!(
                offer(None, data, SlotState::Empty),
                AgentOffer::new(AgentAction::Open),
                "{data:?}"
            );
        }
    }

    #[test]
    fn a_hidden_live_terminal_is_shown_again_even_while_waiting_for_saved_data() {
        let running = session(Provider::Claude, Record::Active);
        for data in [SavedData::Current, SavedData::Waiting] {
            assert_eq!(
                offer(Some(&running), data, SlotState::Live(Provider::Claude)),
                AgentOffer::new(AgentAction::Show(Provider::Claude)),
                "{data:?}"
            );
        }
    }

    #[test]
    fn a_closed_resumable_session_resumes_the_newest_execution() {
        let closed = session(Provider::Codex, Record::Resumable);
        for slot in [SlotState::Empty, SlotState::Ended(EXITED)] {
            assert_eq!(
                offer(Some(&closed), SavedData::Current, slot),
                AgentOffer::new(resume(Provider::Codex)),
                "{slot:?}"
            );
        }
    }

    #[test]
    fn a_resume_waits_for_saved_data_from_a_connected_feed() {
        for record in [Record::Resumable, Record::Active] {
            let saved = session(Provider::Codex, record);
            assert_eq!(
                offer(Some(&saved), SavedData::Waiting, SlotState::Empty),
                AgentOffer::new(AgentAction::Waiting),
                "{record:?}"
            );
        }
    }

    #[test]
    fn an_active_session_without_a_live_terminal_here_is_running_elsewhere() {
        let running = session(Provider::Claude, Record::Active);
        // An ended terminal's exit can still be on its way to the daemon.
        for slot in [SlotState::Empty, SlotState::Ended(EXITED)] {
            assert_eq!(
                offer(Some(&running), SavedData::Current, slot),
                AgentOffer::new(AgentAction::RunningElsewhere),
                "{slot:?}"
            );
        }
    }

    #[test]
    fn a_closed_session_that_cannot_resume_warns_and_offers_both_providers() {
        let closed = session(Provider::Codex, Record::Unresumable);
        for slot in [SlotState::Empty, SlotState::Ended(EXITED)] {
            for data in [SavedData::Current, SavedData::Waiting] {
                assert_eq!(
                    offer(Some(&closed), data, slot),
                    AgentOffer::unresumable(None),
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
                offer(
                    session,
                    SavedData::Current,
                    SlotState::ResumeRefused(reason)
                ),
                AgentOffer::unresumable(Some(reason.into())),
                "{session:?}"
            );
        }
    }

    #[test]
    fn another_failed_resume_shows_its_error_and_the_action_for_the_saved_session() {
        let message = "Could not find claude.";
        let failed = SlotState::ResumeFailed(message);
        let resumable = session(Provider::Claude, Record::Resumable);
        let running = session(Provider::Claude, Record::Active);
        let unresumable = session(Provider::Claude, Record::Unresumable);
        for (session, data, expected) in [
            (
                Some(&resumable),
                SavedData::Current,
                with_error(resume(Provider::Claude), message),
            ),
            (
                Some(&resumable),
                SavedData::Waiting,
                with_error(AgentAction::Waiting, message),
            ),
            // The failed launch can leave an active record until its exit reaches the daemon.
            (
                Some(&running),
                SavedData::Current,
                with_error(AgentAction::RunningElsewhere, message),
            ),
            (
                Some(&unresumable),
                SavedData::Current,
                AgentOffer::unresumable(Some(message.into())),
            ),
            (
                None,
                SavedData::Current,
                with_error(AgentAction::Open, message),
            ),
        ] {
            assert_eq!(
                offer(session, data, failed),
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
                offer(
                    session,
                    SavedData::Current,
                    SlotState::StartFailed("Could not find claude.")
                ),
                with_error(AgentAction::Open, "Could not find claude."),
                "{session:?}"
            );
        }
    }

    #[test]
    fn a_resume_that_exits_with_an_error_before_any_input_warns_with_the_exit() {
        let failed = SlotState::Ended(Ending {
            resumed: true,
            exit_code: Some(1),
            submitted_input: false,
        });
        // The exit can reach the daemon after the terminal ends.
        for record in [Record::Resumable, Record::Active] {
            let saved = session(Provider::Codex, record);
            assert_eq!(
                offer(Some(&saved), SavedData::Current, failed),
                AgentOffer::unresumable(Some("Agent exited (1)".into())),
                "{record:?}"
            );
        }
    }

    #[test]
    fn other_ended_terminals_leave_the_choice_to_the_saved_session() {
        let closed = session(Provider::Codex, Record::Resumable);
        for ending in [
            Ending {
                resumed: true,
                exit_code: Some(1),
                submitted_input: true,
            },
            Ending {
                resumed: true,
                exit_code: Some(0),
                submitted_input: false,
            },
            // A signal ends the agent without an exit code.
            Ending {
                resumed: true,
                exit_code: None,
                submitted_input: false,
            },
            Ending {
                resumed: false,
                exit_code: Some(1),
                submitted_input: false,
            },
        ] {
            assert_eq!(
                offer(Some(&closed), SavedData::Current, SlotState::Ended(ending)),
                AgentOffer::new(resume(Provider::Codex)),
                "{ending:?}"
            );
        }
    }

    #[test]
    fn each_slot_phase_gives_its_offer() {
        let opening = || Phase::Opening(mpsc::channel().1);
        let resume_launch = Launch::Resume {
            provider: Provider::Claude,
            execution_id: EXECUTION.into(),
        };
        let reason = "The original workspace no longer matches the saved directory.";
        let resumable = session(Provider::Claude, Record::Resumable);
        let cases = [
            (
                Launch::Start(Provider::Codex),
                opening(),
                AgentOffer::new(AgentAction::Opening("Opening Codex…")),
            ),
            (
                Launch::Start(Provider::Claude),
                opening(),
                AgentOffer::new(AgentAction::Opening("Opening Claude Code…")),
            ),
            (
                resume_launch.clone(),
                opening(),
                AgentOffer::new(AgentAction::Opening("Resuming session…")),
            ),
            (
                Launch::Start(Provider::Codex),
                Phase::Failed(Failure::Error("Could not find codex.".into())),
                with_error(AgentAction::Open, "Could not find codex."),
            ),
            (
                Launch::Start(Provider::Claude),
                Phase::Failed(Failure::Refused(reason.into())),
                with_error(AgentAction::Open, reason),
            ),
            (
                resume_launch.clone(),
                Phase::Failed(Failure::Refused(reason.into())),
                AgentOffer::unresumable(Some(reason.into())),
            ),
            (
                resume_launch,
                Phase::Failed(Failure::Error("Menda is not running.".into())),
                with_error(resume(Provider::Claude), "Menda is not running."),
            ),
        ];
        for (launch, phase, expected) in cases {
            let mut sessions = Sessions::default();
            let request = Request::Agent(launch);
            let description = format!("{request:?}");
            let slot = Slot {
                request,
                title: "Task · Agent".into(),
                phase,
            };
            sessions.slots.insert(SlotKey::agent("task"), slot);
            assert_eq!(
                sessions.agent_offer("task", Some(&resumable), SavedData::Current),
                expected,
                "{description}"
            );
        }
        assert_eq!(
            Sessions::default().agent_offer("task", Some(&resumable), SavedData::Current),
            AgentOffer::new(resume(Provider::Claude)),
            "a task without a slot"
        );
    }

    #[test]
    fn each_action_owns_its_availability_and_hover() {
        for (action, enabled, hover) in [
            (AgentAction::Open, false, None),
            (AgentAction::Opening("Resuming session…"), false, None),
            (
                AgentAction::Show(Provider::Claude),
                true,
                Some("Show the hidden Claude Code terminal."),
            ),
            (
                resume(Provider::Codex),
                true,
                Some("Resume the Codex conversation."),
            ),
            (
                AgentAction::Waiting,
                false,
                Some("Waiting for saved task data."),
            ),
            (
                AgentAction::RunningElsewhere,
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
            AgentAction::Open,
            AgentAction::Opening("Resuming session…"),
            AgentAction::Waiting,
            AgentAction::RunningElsewhere,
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
            Failure::new(refused),
            Failure::Refused("Missing provider session ID.".into())
        );
        for error in [
            anyhow::anyhow!("Could not find /bin/claude."),
            anyhow::anyhow!("agent launch worker exited"),
            anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::ConnectionRefused)),
        ] {
            let message = format!("{error:#}");
            assert_eq!(Failure::new(error), Failure::Error(message));
        }
    }
}
