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
                | WorkflowAction::CheckoutStart(_)
                | WorkflowAction::CancelCheckout
                | WorkflowAction::CancelProduction
                | WorkflowAction::ApproveSnapshot { .. }
                | WorkflowAction::FixtureStart { .. }
                | WorkflowAction::CancelFixture
                | WorkflowAction::Approve { .. } => key.code == KeyCode::Enter,
                _ => {
                    key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL)
                }
            };
            if submit {
                let operation = match &dialog.action {
                    WorkflowAction::Start { scenario } => Operation::Start {
                        consent: false,
                        choice: Default::default(),
                        id: dialog.id.clone(),
                        expected_revision: dialog.revision,
                        scenario: crate::core::workflow::Scenario::ALL[*scenario],
                    },
                    WorkflowAction::FixtureStart { scenario } => Operation::StartFixture {
                        id: dialog.id.clone(),
                        expected_revision: dialog.revision,
                        scenario: crate::core::execution::FixtureScenario::ALL[*scenario],
                    },
                    WorkflowAction::CancelFixture => Operation::Cancel {
                        id: dialog.id.clone(),
                        expected_revision: dialog.revision,
                    },
                    WorkflowAction::CheckoutStart(options) => {
                        let consent = match options.consent() {
                            Ok(consent) => consent,
                            Err(message) => {
                                dialog.error = Some(message.into());
                                return;
                            }
                        };
                        let choice = match options.choice() {
                            Ok(choice) => choice,
                            Err(message) => {
                                dialog.error = Some(message.into());
                                return;
                            }
                        };
                        Operation::Start {
                            consent,
                            id: dialog.id.clone(),
                            expected_revision: dialog.revision,
                            scenario: crate::core::workflow::Scenario::Happy,
                            choice,
                        }
                    }
                    WorkflowAction::CancelProduction => Operation::Cancel {
                        id: dialog.id.clone(),
                        expected_revision: dialog.revision,
                    },
                    WorkflowAction::ApproveSnapshot { snapshot_id } => Operation::ApproveSnapshot {
                        id: dialog.id.clone(),
                        expected_revision: dialog.revision,
                        snapshot_id: snapshot_id.clone(),
                    },
                    WorkflowAction::NativeFeedback => Operation::RequestChanges {
                        id: dialog.id.clone(),
                        expected_revision: dialog.revision,
                        feedback: dialog.text.clone(),
                    },
                    WorkflowAction::CancelCheckout => Operation::Cancel {
                        id: dialog.id.clone(),
                        expected_revision: dialog.revision,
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
                    WorkflowAction::CheckoutStart(options) => options.input(key),
                    WorkflowAction::FixtureStart { scenario } => match key.code {
                        KeyCode::Tab | KeyCode::Down => {
                            *scenario =
                                (*scenario + 1) % crate::core::execution::FixtureScenario::ALL.len()
                        }
                        KeyCode::BackTab | KeyCode::Up => {
                            *scenario =
                                (*scenario + crate::core::execution::FixtureScenario::ALL.len() - 1)
                                    % crate::core::execution::FixtureScenario::ALL.len()
                        }
                        _ => {}
                    },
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
                    WorkflowAction::Feedback
                    | WorkflowAction::Clarification
                    | WorkflowAction::NativeFeedback => match key.code {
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
        if self.fixture_execution {
            self.open_fixture_control(key.code);
            return;
        }
        if !self.simulation {
            self.open_checkout_control(key.code);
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
    fn open_checkout_control(&mut self, code: KeyCode) {
        if self
            .selected()
            .and_then(|i| self.source.tasks[i].record.as_ref())
            .is_some_and(|r| r.production.is_some())
        {
            self.open_native_control(code);
            return;
        }
        if self.live.is_none() {
            self.notice = "Demo does not prepare real checkouts.".into();
            return;
        }
        let Some(record) = self
            .selected()
            .and_then(|index| self.source.tasks[index].record.as_ref())
        else {
            return;
        };
        let action = if code == KeyCode::Char('s')
            && record.status == crate::core::models::TodoStatus::Todo
        {
            if let Some(live) = &self.live
                && let Err(error) = live.request(Operation::GetStartOptions {
                    id: record.id.clone(),
                })
            {
                self.notice = error.to_string();
                return;
            }
            WorkflowAction::CheckoutStart(super::checkout_view::Options::default())
        } else if code == KeyCode::Char('c')
            && record
                .checkout
                .as_ref()
                .is_some_and(|checkout| checkout.preparation_completed_at.is_some())
            && record.status != crate::core::models::TodoStatus::Cancelled
        {
            WorkflowAction::CancelCheckout
        } else {
            self.notice = record
                .checkout
                .as_ref()
                .map(|checkout| checkout.reason().to_owned())
                .unwrap_or_else(|| {
                    "Use Start on an unstarted Todo. Real execution is unavailable.".into()
                });
            return;
        };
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

pub(super) fn managed_details(task: &crate::model::Task) -> String {
    let Some(record) = &task.record else {
        return String::new();
    };
    let Some(managed) = &record.managed else {
        return String::new();
    };
    format!(
        "{}\nStatus: {}\nRepo: {}\n\nObjective\n{}\n\nAcceptance criteria\n{}\n\nManaged workspace\n{}\nBranch: {}\nBase branch: {}\nStarting commit: {}\nOwner: {}\nProvisioning: {:?}\n\n{}\n\nEsc: board",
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

impl App {
    fn open_fixture_control(&mut self, code: KeyCode) {
        let Some(record) = self
            .selected()
            .and_then(|i| self.source.tasks[i].record.as_ref())
        else {
            return;
        };
        let action = if code == KeyCode::Char('s')
            && record.status == crate::core::models::TodoStatus::Todo
        {
            WorkflowAction::FixtureStart { scenario: 0 }
        } else if code == KeyCode::Char('c') && record.execution.is_some() {
            WorkflowAction::CancelFixture
        } else {
            self.notice =
                "Fixture mode: s starts a Todo; c cancels an invocation. No provider or Resume."
                    .into();
            return;
        };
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
    pub(super) fn read_execution_log(&mut self, code: KeyCode) {
        let Some(execution) = self
            .selected()
            .and_then(|i| self.source.tasks[i].record.as_ref())
            .and_then(|r| r.execution.as_ref())
        else {
            return;
        };
        let stream = if code == KeyCode::Char('O') {
            crate::core::execution::LogStream::Stderr
        } else {
            crate::core::execution::LogStream::Stdout
        };
        let offset = if code == KeyCode::Char(']') {
            self.logs.stdout_offset(&execution.id)
        } else {
            0
        };
        let request = super::execution_log::Request {
            execution_id: execution.id.clone(),
            stream,
            offset,
        };
        if let Some(live) = &self.live {
            match live.request(request.operation()) {
                Ok(()) => self.logs.requested(request),
                Err(error) => self.notice = error.to_string(),
            }
        }
    }
}
