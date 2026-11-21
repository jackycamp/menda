use crate::core::workflow::Scenario;
use ratatui::{
    Frame,
    layout::Rect,
    widgets::{Block, Clear, Paragraph, Wrap},
};

#[derive(Clone, Debug)]
pub(super) enum Action {
    Start { scenario: usize },
    CheckoutStart(super::checkout_view::Options),
    CancelCheckout,
    CancelProduction,
    NativeFeedback,
    ApproveSnapshot { snapshot_id: String },
    FixtureStart { scenario: usize },
    CancelFixture,
    Feedback,
    Clarification { question: String },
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
        let height =
            area.height
                .saturating_sub(2)
                .min(if matches!(self.action, Action::CheckoutStart(_)) {
                    34
                } else {
                    22
                });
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
            Action::FixtureStart{scenario}=>format!("Start FIXTURE subprocess?\n\nScenario: {}\nTab/Shift-Tab selects a fixed fixture.\n\nThis provisions a real managed worktree, writes fixture files and logs, and runs a local fixture executable. No provider or coding agent runs. Success does not complete a production task.\n\nEnter: authorize fixture invocation",crate::core::execution::FixtureScenario::ALL[*scenario].name()),
            Action::CancelFixture=>"Cancel FIXTURE invocation?\n\nCancellation is durable before acknowledgment. The daemon stops its owned process group and retains files and logs. Uncertain termination stays blocked with ownership retained.\n\nEnter: Cancel fixture".into(),
            Action::CheckoutStart(options)=>options.body(),
            Action::CancelProduction=>"Cancel this task?\n\nFiles, branch and logs are kept.\n\nEnter: Cancel task".into(),
            Action::NativeFeedback=>format!("Request changes\nFeedback (required):\n{}█\n\nCtrl-S: submit",self.text),
            Action::ApproveSnapshot{snapshot_id}=>format!("Approve snapshot {snapshot_id}?\n\nEnter: approve | Esc: keep reviewing"),
            Action::CancelCheckout=>"Cancel this task?\n\nRelease this checkout. Keep all files and the branch.\n\nEnter: Cancel task".into(),
            Action::Feedback => format!(
                "Request changes to the simulated result.\nFeedback (required):\n{}█\n\nCtrl-S: submit and return to Task Lead assessment",
                self.text
            ),
            Action::Clarification { question } => format!(
                "{question}\n\nResponse (required):\n{}█\n\nCtrl-S: record response; then s: Resume explicitly",
                self.text
            ),
            Action::Approve { review_token } => format!(
                "Approve this SIMULATED review?\n\nReview token: {review_token}\n\nVerification: NOT RUN. No real source changes or checks exist. This approves only the labelled simulation and is not a real Git snapshot approval.\n\nEnter: approve simulation and move to Done"
            ),
        };
        let text = if matches!(self.action, Action::CheckoutStart(_)) {
            format!(
                "{body}\n{}\nEsc: cancel",
                self.error.as_deref().unwrap_or(if self.pending {
                    "Waiting for daemon…"
                } else {
                    ""
                })
            )
        } else {
            format!(
                "{}\n\n{body}\n\n{}\nEsc: keep task unchanged | Ctrl-C: quit",
                self.title,
                self.error.as_deref().unwrap_or(if self.pending {
                    "Waiting for daemon…"
                } else {
                    ""
                })
            )
        };
        let start_title = format!("START OPTIONS | {}", self.title);
        frame.render_widget(
            Paragraph::new(text).wrap(Wrap { trim: false }).block(
                Block::bordered()
                    .title(
                        if matches!(
                            self.action,
                            Action::FixtureStart { .. } | Action::CancelFixture
                        ) {
                            "FIXTURE EXECUTION"
                        } else if matches!(self.action, Action::CheckoutStart(_)) {
                            start_title.as_str()
                        } else if matches!(self.action, Action::ApproveSnapshot { .. }) {
                            "APPROVE SNAPSHOT"
                        } else if matches!(self.action, Action::NativeFeedback) {
                            "REQUEST CHANGES"
                        } else if matches!(
                            self.action,
                            Action::CancelCheckout | Action::CancelProduction
                        ) {
                            "CANCEL TASK"
                        } else {
                            "SIMULATION ONLY"
                        },
                    )
                    .border_style(super::view::ACCENT),
            ),
            modal,
        );
    }
}
