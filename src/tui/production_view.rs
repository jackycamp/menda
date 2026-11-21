//! Native workflow controls and retained review pages use their persisted identities.
use super::{App, KeyCode, Operation, Screen, WorkflowAction, WorkflowDialog, snapshot_view};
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
pub(super) fn review(task: &Task, pages: &snapshot_view::View) -> String {
    let Some(record) = task.record.as_ref() else {
        return String::new();
    };
    pages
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
        .unwrap_or_else(|| "Loading retained review…".into())
}
