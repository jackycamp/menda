//! Native history, current logs and retained review pages use their persisted identities.
use super::{
    App, KeyCode, Operation, Screen, WorkflowAction, WorkflowDialog, execution_log, snapshot_view,
};
use crate::model::Task;
impl App {
    pub(super) fn open_native_control(&mut self, code: KeyCode) {
        let Some(record) = self
            .selected()
            .and_then(|i| self.source.tasks[i].record.as_ref())
        else {
            return;
        };
        let Some(production) = record.production.as_ref() else {
            return;
        };
        let action = match code {
            KeyCode::Char('a') if record.status == crate::core::models::TodoStatus::NeedsReview => {
                let Some(snapshot) = production.pending_snapshot.as_ref() else {
                    return;
                };
                if self.review.page(record).is_none() {
                    self.notice = "Open the retained review before approving.".into();
                    return;
                }
                Some(WorkflowAction::ApproveSnapshot {
                    snapshot_id: snapshot.clone(),
                })
            }
            KeyCode::Char('f') if record.status == crate::core::models::TodoStatus::NeedsReview => {
                Some(WorkflowAction::NativeFeedback)
            }
            KeyCode::Char('c')
                if !matches!(
                    record.status,
                    crate::core::models::TodoStatus::Completed
                        | crate::core::models::TodoStatus::Cancelled
                ) =>
            {
                Some(WorkflowAction::CancelProduction)
            }
            _ => None,
        };
        if let Some(action) = action {
            self.screen = Screen::Workflow(WorkflowDialog {
                id: record.id.clone(),
                revision: record.revision,
                title: record.title.clone(),
                action,
                text: String::new(),
                pending: false,
                error: None,
            });
        } else {
            self.notice = record
                .workflow
                .as_ref()
                .and_then(|w| match &w.phase {
                    crate::core::workflow::Phase::Blocked { reason, .. } => Some(reason.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| "Action unavailable for this task.".into());
        }
    }
    pub(super) fn request_review(&mut self, next: bool) {
        let Some(task) = self
            .selected()
            .and_then(|i| self.source.tasks[i].record.as_ref())
        else {
            return;
        };
        let Some(snapshot) = snapshot_view::snapshot(task) else {
            return;
        };
        let offset = if next {
            self.review
                .page(task)
                .filter(|p| !p.eof)
                .map(|p| p.next_offset)
                .unwrap_or(0)
        } else {
            0
        };
        if let Some(live) = &self.live {
            match live.request(Operation::ReadSnapshot {
                id: task.id.clone(),
                snapshot_id: snapshot.into(),
                offset,
                limit: 16384,
            }) {
                Ok(()) => {
                    self.review.requested(&task.id, snapshot, offset);
                    self.scroll = 0
                }
                Err(error) => self.notice = error.to_string(),
            }
        }
    }
}
pub(super) fn details(
    task: &Task,
    history: Option<&Vec<crate::core::execution::Execution>>,
    logs: &execution_log::View,
    review: bool,
    pages: &snapshot_view::View,
) -> String {
    let Some(record) = task.record.as_ref() else {
        return String::new();
    };
    if review {
        return pages
            .page(record)
            .map(|page| {
                let prefix = format!("Snapshot: {}\n", page.snapshot_id);
                let body = page.text.strip_prefix(&prefix).unwrap_or(&page.text);
                let approval = if record.status == crate::core::models::TodoStatus::NeedsReview {
                    "a: approve | f: request changes | "
                } else {
                    ""
                };
                format!(
                    "{prefix}{body}\n\n{approval}{}[: first page | Esc: board",
                    if page.eof { "" } else { "]: next page | " }
                )
            })
            .unwrap_or_else(|| "Loading retained review…".into());
    }
    let Some(workflow) = record.workflow.as_ref() else {
        return String::new();
    };
    let phase = match &workflow.phase {
        crate::core::workflow::Phase::Queued { step } => format!("{} queued", step.label()),
        crate::core::workflow::Phase::Running { step, .. } => step.label().into(),
        crate::core::workflow::Phase::Blocked { reason, .. } => reason.clone(),
        crate::core::workflow::Phase::NeedsReview { .. } => "Awaiting approval".into(),
        crate::core::workflow::Phase::Completed { .. } => "Approved".into(),
    };
    let mut text = format!(
        "{}\nStatus: {}\n{}\n\nObjective\n{}\n\nAcceptance criteria\n{}\n\n",
        task.draft.title,
        task.status.label(),
        phase,
        task.draft.objective,
        task.draft.acceptance
    );
    if let Some(checkout) = &record.checkout {
        text.push_str(&format!("Checkout: {}\nBranch: {}\nStarting HEAD: {}\nPre-existing changes: staged {}; unstaged {}; untracked {}\n",checkout.workspace.path.display(),checkout.branch,checkout.starting_commit,checkout.baseline.initial_changes.staged,checkout.baseline.initial_changes.unstaged,checkout.baseline.initial_changes.untracked));
    }
    text.push_str("\nExecution history\n");
    if let Some(history) = history {
        for execution in history {
            if let crate::core::provider::ResultContract::Codex(contract) = &execution.contract {
                text.push_str(&format!(
                    "{} | {} | {:?}\n",
                    contract.step.label(),
                    execution.id,
                    execution.phase
                ));
            }
        }
    }
    if let Some(execution) = &record.execution {
        let session = execution
            .native_result
            .as_ref()
            .map(|r| r.session_id.as_str())
            .unwrap_or("not yet reported");
        text.push_str(&format!(
            "\nCurrent execution: {}\nCodex session: {}\n{}\n",
            execution.id, session, execution.spec.permission
        ));
        if let Some(page) = logs.page(&execution.id) {
            text.push_str(&format!(
                "\n{:?} {}..{}\n{}\n",
                page.stream, page.offset, page.next_offset, page.text
            ));
        }
    }
    if let Some(id) = snapshot_view::snapshot(record) {
        text.push_str(&format!("\nSnapshot: {id}\nr: retained review\n"));
    }
    if !matches!(
        record.status,
        crate::core::models::TodoStatus::Completed | crate::core::models::TodoStatus::Cancelled
    ) {
        text.push_str("c: Cancel | ");
    }
    text.push_str("h: refresh history | o: stdout | O: stderr | ]: next stdout | Esc: board");
    text
}
