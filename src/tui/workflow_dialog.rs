use crate::core::workflow::Scenario;
use ratatui::{
    Frame,
    layout::Rect,
    widgets::{Block, Clear, Paragraph, Wrap},
};

#[derive(Clone, Debug)]
pub(super) enum Action {
    Start { scenario: usize },
    ManagedStart,
    Feedback,
    Clarification,
    Approve { review_token: String },
}
#[derive(Debug)]
pub(super) struct WorkflowDialog {
    pub(super) id: String,
    pub(super) revision: i64,
    pub(super) title: String,
    pub(super) action: Action,
    pub(super) text: String,
    pub(super) pending: bool,
    pub(super) error: Option<String>,
}
impl WorkflowDialog {
    pub(super) fn render(&self, frame: &mut Frame, area: Rect) {
        let width = area.width.saturating_sub(2).min(90);
        let height = area.height.saturating_sub(2).min(22);
        let modal = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        frame.render_widget(Clear, modal);
        let body = match &self.action {
            Action::Start { scenario } => format!(
                "Start SIMULATED workflow?\n\nScenario: {}\nTab/Shift-Tab: choose fixture scenario\n\nNo provider executable, source edit, branch, or worktree will be created. Session IDs and reports will be simulated. Completion requires your explicit approval.\n\nEnter: Start simulation",
                Scenario::ALL[*scenario].label()
            ),
            Action::ManagedStart => format!(
                "Start managed workspace provisioning?\n\n{}\n\nStart resolves the base commit and creates one task branch and worktree. Source changes stay in the source checkout. Workspace ownership persists.\n\nReal execution is not implemented. The task stops as Blocked with no agent process.\n\nEnter: provision managed workspace",
                self.text
            ),
            Action::Feedback => format!(
                "Request changes to the simulated result.\nFeedback (required):\n{}█\n\nCtrl-S: submit and return to Task Lead assessment",
                self.text
            ),
            Action::Clarification => format!(
                "Submit a clarification response.\nResponse (required):\n{}█\n\nCtrl-S: record response; then s: Resume explicitly",
                self.text
            ),
            Action::Approve { review_token } => format!(
                "Approve this SIMULATED review?\n\nReview token: {review_token}\n\nVerification: NOT RUN. No real source changes or checks exist. This approves only the labelled simulation and is not a real Git snapshot approval.\n\nEnter: approve simulation and move to Done"
            ),
        };
        let text = format!(
            "{}\n\n{body}\n\n{}\nEsc: keep task unchanged | Ctrl-C: quit",
            self.title,
            self.error.as_deref().unwrap_or(if self.pending {
                "Waiting for daemon…"
            } else {
                ""
            })
        );
        frame.render_widget(
            Paragraph::new(text).wrap(Wrap { trim: false }).block(
                Block::bordered()
                    .title(if matches!(self.action, Action::ManagedStart) {
                        "MANAGED WORKSPACE"
                    } else {
                        "SIMULATION ONLY"
                    })
                    .border_style(super::view::ACCENT),
            ),
            modal,
        );
    }
}
