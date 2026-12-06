//! A task's agent terminal slot, the session action it offers, and its effect.

use eframe::egui::{self, Color32, Context, Ui};

use super::pty::{self, Terminal};
use super::{Phase, Request, Sessions, SlotKey};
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

#[derive(Clone, Copy, Debug)]
enum SlotState<'slot> {
    Empty,
    Opening(&'static str),
    Live(Provider),
    Ended(Ending),
    Failed(&'slot str),
    Refused(&'slot str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ending {
    resumed: bool,
    exit_code: Option<i32>,
    received_input: bool,
}

impl Ending {
    fn new(launch: &Launch, terminal: &Terminal) -> Self {
        Self {
            resumed: matches!(launch, Launch::Resume { .. }),
            exit_code: terminal.exit_code,
            received_input: terminal.received_input(),
        }
    }

    // A provider exits with an error when it cannot load the conversation, for example
    // `codex resume` with an unknown session ID. Menda still records a confirmed stop.
    fn refusal_reason(self) -> Option<String> {
        match self {
            Self {
                resumed: true,
                exit_code: Some(code),
                received_input: false,
            } if code != 0 => Some(pty::exit_message(Some(code))),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Notice {
    // `reason` explains why Menda refused the last resume in this window.
    Unresumable { reason: Option<String> },
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AgentAction {
    // The user chooses the provider of a new session.
    Open(Option<Notice>),
    Opening(&'static str),
    Show(Provider),
    Resume {
        provider: Provider,
        execution_id: String,
    },
    RunningElsewhere,
}

impl AgentAction {
    // `None` when the user must choose a provider.
    pub(super) fn label(&self) -> Option<&'static str> {
        match self {
            Self::Open(_) => None,
            Self::Opening(label) => Some(label),
            Self::Show(_) | Self::Resume { .. } | Self::RunningElsewhere => Some(RESUME),
        }
    }

    pub(super) fn hover(&self) -> Option<String> {
        match self {
            Self::Open(_) | Self::Opening(_) => None,
            Self::Show(provider) => Some(format!("Show the hidden {} terminal.", name(*provider))),
            Self::Resume { provider, .. } => {
                Some(format!("Resume the {} conversation.", name(*provider)))
            }
            Self::RunningElsewhere => Some("The session is running outside this window.".into()),
        }
    }

    pub(super) fn enabled(&self) -> bool {
        matches!(self, Self::Show(_) | Self::Resume { .. })
    }
}

// `session` is the task's first session: its newest active session, else its newest session.
#[must_use]
fn action(session: Option<&SessionStatus>, slot: SlotState<'_>) -> AgentAction {
    match slot {
        SlotState::Opening(label) => return AgentAction::Opening(label),
        SlotState::Live(provider) => return AgentAction::Show(provider),
        SlotState::Failed(message) => {
            return AgentAction::Open(Some(Notice::Failed(message.to_owned())));
        }
        SlotState::Refused(reason) => {
            return AgentAction::Open(Some(Notice::Unresumable {
                reason: Some(reason.to_owned()),
            }));
        }
        SlotState::Ended(ending) => {
            if let Some(reason) = ending.refusal_reason() {
                return AgentAction::Open(Some(Notice::Unresumable {
                    reason: Some(reason),
                }));
            }
        }
        SlotState::Empty => {}
    }
    match session {
        None => AgentAction::Open(None),
        Some(session) if session.active => AgentAction::RunningElsewhere,
        Some(session) if session.resumable => AgentAction::Resume {
            provider: session.provider,
            execution_id: session.id.clone(),
        },
        Some(_) => AgentAction::Open(Some(Notice::Unresumable { reason: None })),
    }
}

impl Sessions {
    #[must_use]
    pub(super) fn agent_action(&self, task: &str, session: Option<&SessionStatus>) -> AgentAction {
        action(session, self.agent_slot(task))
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
            (Phase::Failed(message), Launch::Start(_)) => SlotState::Failed(message),
            (Phase::Failed(message), Launch::Resume { .. }) => SlotState::Refused(message),
        }
    }

    // A closed failed resume stays refused, so the task does not offer the same resume again.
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
            Some(reason) => slot.phase = Phase::Failed(reason),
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
        app_data: &AppData,
    ) {
        let action = self.agent_action(task.0, session);
        let mut choice = None;
        let clicked = match action.label() {
            None => {
                match &action {
                    AgentAction::Open(Some(Notice::Unresumable { reason })) => {
                        let warning = ui.colored_label(ui.visuals().warn_fg_color, UNRESUMABLE);
                        if let Some(reason) = reason {
                            warning.on_hover_text(reason);
                        }
                    }
                    AgentAction::Open(Some(Notice::Failed(message))) => {
                        ui.colored_label(Color32::LIGHT_RED, message);
                    }
                    _ => {}
                }
                ui.horizontal_wrapped(|ui| {
                    for provider in PROVIDERS {
                        let hover = format!("Start a new {} session.", name(provider));
                        if ui
                            .button(open_label(provider))
                            .on_hover_text(hover)
                            .clicked()
                        {
                            choice = Some(provider);
                        }
                    }
                });
                false
            }
            Some(label) if matches!(action, AgentAction::Opening(_)) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(label);
                });
                false
            }
            Some(label) => {
                let hover = action.hover().unwrap_or_default();
                ui.add_enabled(action.enabled(), egui::Button::new(label))
                    .on_hover_text(&hover)
                    .on_disabled_hover_text(hover)
                    .clicked()
            }
        };
        if clicked || choice.is_some() {
            self.perform(ui.ctx(), task, &action, choice, app_data);
        }
    }

    // `choice` is the provider for `AgentAction::Open`. Other actions ignore it.
    pub(super) fn perform(
        &mut self,
        ctx: &Context,
        task: (&str, &str),
        action: &AgentAction,
        choice: Option<Provider>,
        app_data: &AppData,
    ) {
        let (id, title) = task;
        let launch = match action {
            AgentAction::Show(_) => {
                self.show(ctx, SlotKey::agent(id));
                return;
            }
            AgentAction::Resume {
                provider,
                execution_id,
            } => Launch::Resume {
                provider: *provider,
                execution_id: execution_id.clone(),
            },
            AgentAction::Open(_) => match choice {
                Some(provider) => Launch::Start(provider),
                None => return,
            },
            AgentAction::Opening(_) | AgentAction::RunningElsewhere => return,
        };
        let title = format!("{title} · {}", name(launch.provider()));
        self.start(ctx, id, Request::Agent(launch), title, app_data.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXECUTION: &str = "newest-execution";
    const EXITED: Ending = Ending {
        resumed: false,
        exit_code: Some(0),
        received_input: false,
    };

    #[derive(Clone, Copy)]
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

    #[test]
    fn a_task_without_a_session_offers_both_providers() {
        let open = action(None, SlotState::Empty);
        assert_eq!(open, AgentAction::Open(None));
        assert_eq!(open.label(), None);
        assert!(!open.enabled());
    }

    #[test]
    fn a_hidden_live_terminal_is_shown_again() {
        let running = session(Provider::Claude, Record::Active);
        let show = action(Some(&running), SlotState::Live(Provider::Claude));
        assert_eq!(show, AgentAction::Show(Provider::Claude));
        assert_eq!(show.label(), Some(RESUME));
        assert!(show.enabled());
        assert_eq!(
            show.hover().as_deref(),
            Some("Show the hidden Claude Code terminal.")
        );
    }

    #[test]
    fn an_opening_slot_shows_its_label_whatever_the_session() {
        let sessions = [
            None,
            Some(session(Provider::Codex, Record::Active)),
            Some(session(Provider::Claude, Record::Resumable)),
        ];
        for session in &sessions {
            let opening = action(session.as_ref(), SlotState::Opening("Resuming session…"));
            assert_eq!(
                opening,
                AgentAction::Opening("Resuming session…"),
                "{session:?}"
            );
            assert_eq!(opening.label(), Some("Resuming session…"));
            assert!(!opening.enabled());
        }
    }

    #[test]
    fn a_closed_resumable_session_resumes_the_newest_execution() {
        let closed = session(Provider::Codex, Record::Resumable);
        for slot in [SlotState::Empty, SlotState::Ended(EXITED)] {
            let resume = action(Some(&closed), slot);
            assert_eq!(
                resume,
                AgentAction::Resume {
                    provider: Provider::Codex,
                    execution_id: EXECUTION.into(),
                },
                "{slot:?}"
            );
            assert_eq!(resume.label(), Some(RESUME));
            assert!(resume.enabled());
            assert_eq!(
                resume.hover().as_deref(),
                Some("Resume the Codex conversation.")
            );
        }
    }

    #[test]
    fn an_active_session_without_a_live_terminal_here_is_disabled() {
        let running = session(Provider::Claude, Record::Active);
        // An ended terminal's exit can still be on its way to the daemon.
        for slot in [SlotState::Empty, SlotState::Ended(EXITED)] {
            let elsewhere = action(Some(&running), slot);
            assert_eq!(elsewhere, AgentAction::RunningElsewhere, "{slot:?}");
            assert_eq!(elsewhere.label(), Some(RESUME));
            assert!(!elsewhere.enabled());
            assert_eq!(
                elsewhere.hover().as_deref(),
                Some("The session is running outside this window.")
            );
        }
    }

    #[test]
    fn a_closed_session_that_cannot_resume_warns_and_offers_both_providers() {
        let closed = session(Provider::Codex, Record::Unresumable);
        for slot in [SlotState::Empty, SlotState::Ended(EXITED)] {
            assert_eq!(
                action(Some(&closed), slot),
                AgentAction::Open(Some(Notice::Unresumable { reason: None })),
                "{slot:?}"
            );
        }
    }

    #[test]
    fn a_refused_resume_warns_with_the_reason_and_offers_both_providers() {
        let reason = "The original workspace no longer matches the saved directory.";
        let closed = session(Provider::Claude, Record::Resumable);
        for session in [None, Some(&closed)] {
            assert_eq!(
                action(session, SlotState::Refused(reason)),
                AgentAction::Open(Some(Notice::Unresumable {
                    reason: Some(reason.into())
                })),
                "{session:?}"
            );
        }
    }

    #[test]
    fn a_failed_launch_shows_its_error_and_offers_both_providers() {
        // A failed Claude start leaves a closed record with a session ID.
        let closed = session(Provider::Claude, Record::Resumable);
        for session in [None, Some(&closed)] {
            assert_eq!(
                action(session, SlotState::Failed("Could not find claude.")),
                AgentAction::Open(Some(Notice::Failed("Could not find claude.".into()))),
                "{session:?}"
            );
        }
    }

    #[test]
    fn a_resume_that_exits_with_an_error_before_any_input_warns_with_the_exit() {
        let failed = SlotState::Ended(Ending {
            resumed: true,
            exit_code: Some(1),
            received_input: false,
        });
        // The exit can reach the daemon after the terminal ends.
        let sessions = [
            session(Provider::Codex, Record::Resumable),
            session(Provider::Codex, Record::Active),
        ];
        for session in &sessions {
            assert_eq!(
                action(Some(session), failed),
                AgentAction::Open(Some(Notice::Unresumable {
                    reason: Some("Agent exited (1)".into())
                })),
                "{session:?}"
            );
        }
    }

    #[test]
    fn other_ended_terminals_leave_the_choice_to_the_saved_session() {
        let closed = session(Provider::Codex, Record::Resumable);
        let resume = AgentAction::Resume {
            provider: Provider::Codex,
            execution_id: EXECUTION.into(),
        };
        for ending in [
            Ending {
                resumed: true,
                exit_code: Some(1),
                received_input: true,
            },
            Ending {
                resumed: true,
                exit_code: Some(0),
                received_input: false,
            },
            // A signal ends the agent without an exit code.
            Ending {
                resumed: true,
                exit_code: None,
                received_input: false,
            },
            Ending {
                resumed: false,
                exit_code: Some(1),
                received_input: false,
            },
        ] {
            assert_eq!(
                action(Some(&closed), SlotState::Ended(ending)),
                resume,
                "{ending:?}"
            );
        }
    }
}
