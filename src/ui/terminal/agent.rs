//! The task's agent session: one action that the Overview button and other callers share.

use eframe::egui::Context;

use super::{Request, Sessions, Slot, SlotKey};
use crate::app_data::AppData;
use crate::core::agent::Provider;
use crate::core::exec::SessionStatus;

pub(super) const PROVIDERS: [Provider; 2] = [Provider::Codex, Provider::Claude];
pub(super) const RESUME: &str = "Resume agent session";
pub(super) const UNRESUMABLE: &str = "Session can't be auto resumed.";

pub(super) fn name(provider: Provider) -> &'static str {
    match provider {
        Provider::Codex => "Codex",
        Provider::Claude => "Claude Code",
    }
}

pub(super) fn open_label(provider: Provider) -> &'static str {
    match provider {
        Provider::Codex => "Open Codex",
        Provider::Claude => "Open Claude Code",
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Launch {
    Start(Provider),
    // The execution ID of the closed session.
    Resume(String),
}

impl Launch {
    pub(super) fn preparing_label(&self) -> &'static str {
        match self {
            Self::Start(Provider::Codex) => "Opening Codex…",
            Self::Start(Provider::Claude) => "Opening Claude Code…",
            Self::Resume(_) => "Resuming session…",
        }
    }
}

// This window's terminal slot for the task's agent.
#[derive(Clone, Copy, Debug)]
pub(super) enum SlotState<'slot> {
    Empty,
    Opening(&'static str),
    Live(Provider),
    Ended,
    Failed(&'slot str),
    Refused(&'slot str),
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
pub(super) fn action(session: Option<&SessionStatus>, slot: SlotState<'_>) -> AgentAction {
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
        SlotState::Empty | SlotState::Ended => {}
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
        match self.slots.get(&SlotKey::agent(task)) {
            None => SlotState::Empty,
            Some(Slot::Opening(pending)) => SlotState::Opening(pending.request.preparing_label()),
            Some(Slot::Open(session)) => match session.provider {
                Some(provider) if !session.terminal.ended() => SlotState::Live(provider),
                _ => SlotState::Ended,
            },
            Some(Slot::Failed {
                request: Request::Agent(Launch::Resume(_)),
                message,
                ..
            }) => SlotState::Refused(message),
            Some(Slot::Failed { message, .. }) => SlotState::Failed(message),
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
        let (provider, launch) = match action {
            AgentAction::Show(_) => {
                self.show(ctx, SlotKey::agent(id));
                return;
            }
            AgentAction::Resume {
                provider,
                execution_id,
            } => (*provider, Launch::Resume(execution_id.clone())),
            AgentAction::Open(_) => match choice {
                Some(provider) => (provider, Launch::Start(provider)),
                None => return,
            },
            AgentAction::Opening(_) | AgentAction::RunningElsewhere => return,
        };
        let title = format!("{title} · {}", name(provider));
        self.start(ctx, id, Request::Agent(launch), title, app_data.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXECUTION: &str = "newest-execution";

    fn session(provider: &str, active: bool, resumable: bool) -> SessionStatus {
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
        let running = session("claude", true, true);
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
            Some(session("codex", true, false)),
            Some(session("claude", false, true)),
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
        let closed = session("codex", false, true);
        for slot in [SlotState::Empty, SlotState::Ended] {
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
        let running = session("claude", true, true);
        // An ended terminal's exit can still be on its way to the daemon.
        for slot in [SlotState::Empty, SlotState::Ended] {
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
        let closed = session("codex", false, false);
        for slot in [SlotState::Empty, SlotState::Ended] {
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
        let closed = session("claude", false, true);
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
        let closed = session("claude", false, true);
        for session in [None, Some(&closed)] {
            assert_eq!(
                action(session, SlotState::Failed("Could not find claude.")),
                AgentAction::Open(Some(Notice::Failed("Could not find claude.".into()))),
                "{session:?}"
            );
        }
    }
}
