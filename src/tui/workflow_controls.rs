//! Explicit workflow confirmations for simulation and managed workspace provisioning.
use super::*;

impl App {
    pub(super) fn workflow_dialog_key(&mut self, key: KeyEvent) {
        if let Screen::Workflow(dialog) = &mut self.screen {
            if key.code == KeyCode::Esc && !dialog.pending {
                self.screen = Screen::Board;
                return;
            }
            if dialog.pending {
                return;
            }
            let submit = match dialog.action {
                WorkflowAction::Start { .. }
                | WorkflowAction::ManagedStart
                | WorkflowAction::Approve { .. } => key.code == KeyCode::Enter,
                _ => {
                    key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL)
                }
            };
            if submit {
                let operation = match &dialog.action {
                    WorkflowAction::Start { scenario } => Operation::Start {
                        id: dialog.id.clone(),
                        expected_revision: dialog.revision,
                        scenario: crate::core::workflow::Scenario::ALL[*scenario],
                    },
                    WorkflowAction::ManagedStart => Operation::Start {
                        id: dialog.id.clone(),
                        expected_revision: dialog.revision,
                        scenario: crate::core::workflow::Scenario::Happy,
                    },
                    WorkflowAction::Feedback => Operation::RequestChanges {
                        id: dialog.id.clone(),
                        expected_revision: dialog.revision,
                        feedback: dialog.text.clone(),
                    },
                    WorkflowAction::Clarification => Operation::Respond {
                        id: dialog.id.clone(),
                        expected_revision: dialog.revision,
                        response: dialog.text.clone(),
                    },
                    WorkflowAction::Approve { review_token } => Operation::Approve {
                        id: dialog.id.clone(),
                        expected_revision: dialog.revision,
                        review_token: review_token.clone(),
                    },
                };
                if let Some(live) = &self.live {
                    match live.request(operation) {
                        Ok(()) => dialog.pending = true,
                        Err(error) => dialog.error = Some(error.to_string()),
                    }
                }
            } else {
                match &mut dialog.action {
                    WorkflowAction::Start { scenario } => match key.code {
                        KeyCode::Tab | KeyCode::Down => {
                            *scenario = (*scenario + 1) % crate::core::workflow::Scenario::ALL.len()
                        }
                        KeyCode::BackTab | KeyCode::Up => {
                            *scenario = (*scenario + crate::core::workflow::Scenario::ALL.len() - 1)
                                % crate::core::workflow::Scenario::ALL.len()
                        }
                        _ => {}
                    },
                    WorkflowAction::Feedback | WorkflowAction::Clarification => match key.code {
                        KeyCode::Backspace => {
                            dialog.text.pop();
                        }
                        KeyCode::Enter => dialog.text.push('\n'),
                        KeyCode::Char(c)
                            if !key
                                .modifiers
                                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                        {
                            dialog.text.push(c)
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
        }
    }
    pub(super) fn open_workflow(&mut self, key: KeyEvent) {
        if !self.simulation {
            self.open_managed_start(key.code);
            return;
        }
        if let Some(record) = self
            .selected()
            .and_then(|i| self.source.tasks[i].record.as_ref())
        {
            let action = match key.code {
                KeyCode::Char('s') if record.workflow.is_none() => {
                    Some(WorkflowAction::Start { scenario: 0 })
                }
                KeyCode::Char('s')
                    if record.status == crate::ipc::protocol::TodoStatus::Blocked =>
                {
                    if let Some(live) = &self.live
                        && let Err(error) = live.request(Operation::Resume {
                            id: record.id.clone(),
                            expected_revision: record.revision,
                        })
                    {
                        self.notice = error.to_string();
                    }
                    None
                }
                KeyCode::Char('a') => record.workflow.as_ref().and_then(|wf| match &wf.phase {
                    crate::core::workflow::Phase::NeedsReview { review_token } => {
                        Some(WorkflowAction::Approve {
                            review_token: review_token.clone(),
                        })
                    }
                    _ => None,
                }),
                KeyCode::Char('f')
                    if record.status == crate::ipc::protocol::TodoStatus::NeedsReview =>
                {
                    Some(WorkflowAction::Feedback)
                }
                KeyCode::Char('f')
                    if record.status == crate::ipc::protocol::TodoStatus::Blocked =>
                {
                    Some(WorkflowAction::Clarification)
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
            }
        }
    }
    fn open_managed_start(&mut self, code: KeyCode) {
        if self.live.is_none() {
            self.notice = "Demo does not provision workspaces.".into();
            return;
        }
        let Some(record) = self
            .selected()
            .and_then(|i| self.source.tasks[i].record.as_ref())
        else {
            return;
        };
        if code != KeyCode::Char('s') || record.status != crate::ipc::protocol::TodoStatus::Todo {
            self.notice = record
                .managed
                .as_ref()
                .map(|m| m.reason().to_owned())
                .unwrap_or_else(|| "Real workflow controls are not implemented.".into());
            return;
        }
        let preview = record.planned.as_ref().map(|p| format!("Base: {} -> {}\nWorkspace mode: {}\nDirectory: {}\nLead: {} | Implement: {} | Review: {}",p.base_branch_choice,p.base_branch,p.workspace_mode,p.worktree_directory.display(),p.lead.provider,p.implementation.provider,p.review.provider)).unwrap_or_else(|| "Current configuration defaults resolve at Start.".into());
        self.screen = Screen::Workflow(WorkflowDialog {
            id: record.id.clone(),
            revision: record.revision,
            title: record.title.clone(),
            action: WorkflowAction::ManagedStart,
            text: preview,
            pending: false,
            error: None,
        });
    }
}

pub(super) fn managed_details(task: &crate::model::Task) -> String {
    let Some(record) = &task.record else {
        return String::new();
    };
    let Some(managed) = &record.managed else {
        return String::new();
    };
    format!(
        "{}\nStatus: {}\nRepo: {}\n\nObjective\n{}\n\nAcceptance criteria\n{}\n\nManaged workspace\n{}\nBranch: {}\nBase branch: {}\nStarting commit: {}\nOwner: {}\nProvisioning: {:?}\n\n{}\n\nOwnership is retained. No agent process, simulated workflow, or review snapshot exists. Real execution and cleanup controls are not implemented.\n\nEsc: board",
        task.draft.title,
        task.status.label(),
        task.draft.repo,
        task.draft.objective,
        task.draft.acceptance,
        managed.path.display(),
        managed.branch,
        managed.base_branch,
        managed.base_commit,
        managed.owner,
        managed.state,
        managed.reason()
    )
}
