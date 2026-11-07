//! Normal checkout Start choices and truthful preparation details.
use crate::core::checkout::{Choice, Preview};
use crate::model::Task;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
#[derive(Clone, Debug, Default)]
pub(super) struct Options {
    selection: Selection,
    name: String,
    authorized: bool,
    pub(super) preview: Option<Preview>,
}
#[derive(Clone, Copy, Debug, Default)]
enum Selection {
    #[default]
    Current,
    NewBranch,
}
impl Options {
    pub(super) fn input(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('a') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.authorized = !self.authorized;
            return;
        }
        match key.code {
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Down | KeyCode::Up => {
                self.selection = match self.selection {
                    Selection::Current => Selection::NewBranch,
                    Selection::NewBranch => Selection::Current,
                }
            }
            KeyCode::Char('u')
                if matches!(self.selection, Selection::NewBranch)
                    && key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.name.clear()
            }
            KeyCode::Backspace if matches!(self.selection, Selection::NewBranch) => {
                self.name.pop();
            }
            KeyCode::Char(c)
                if matches!(self.selection, Selection::NewBranch)
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.name.push(c)
            }
            _ => {}
        }
    }
    pub(super) fn receive(&mut self, preview: Preview) {
        self.authorized = preview
            .execution
            .as_ref()
            .is_some_and(|e| e.unattended_default);
        self.preview = Some(preview);
    }
    pub(super) fn consent(&self) -> Result<bool, &'static str> {
        if !self.authorized {
            return Err("Use Ctrl-A to authorize the configured agents before Start.");
        }
        Ok(true)
    }
    pub(super) fn choice(&self) -> Result<Choice, &'static str> {
        if self.preview.is_none() {
            return Err("Wait for current checkout information before Start.");
        }
        match self.selection {
            Selection::Current => Ok(Choice::Current),
            Selection::NewBranch if self.name.trim().is_empty() => Err("Enter a new branch name."),
            Selection::NewBranch => Ok(Choice::NewBranch {
                name: self.name.clone(),
            }),
        }
    }
    pub(super) fn body(&self) -> String {
        let preview=self.preview.as_ref().map(|p|format!("Checkout: {}\nCurrent branch: {}\nHEAD: {}\nPre-existing: staged {}; unstaged {}; untracked {}",p.directory.display(),p.branch,p.commit,p.initial_changes.staged,p.initial_changes.unstaged,p.initial_changes.untracked)).unwrap_or_else(||"Checking current checkout…".into());
        let roles=self.preview.as_ref().and_then(|p|p.execution.as_ref()).map(|e|format!("Lead: {} / {} / read-only\nImplement: {} / {} / workspace-write\nReview: {} / {} / read-only",e.lead.provider,e.lead.agent.model.as_deref().unwrap_or("provider default"),e.implementation.provider,e.implementation.agent.model.as_deref().unwrap_or("provider default"),e.review.provider,e.review.agent.model.as_deref().unwrap_or("provider default"))).unwrap_or_default();
        format!(
            "{} Current branch (default)\n{} New branch\n  Worktree — Coming soon (disabled)\nNew branch name: {}\n[{}] Allow unattended agents for this task (Ctrl-A)\n{}\n{}\nTab/arrows: choose | type new name | Enter: Start",
            if matches!(self.selection, Selection::Current) {
                ">"
            } else {
                " "
            },
            if matches!(self.selection, Selection::NewBranch) {
                ">"
            } else {
                " "
            },
            self.name,
            if self.authorized { "x" } else { " " },
            roles,
            preview
        )
    }
}
pub(super) fn details(task: &Task) -> String {
    let Some(checkout) = task.record.as_ref().and_then(|r| r.checkout.as_ref()) else {
        return String::new();
    };
    format!(
        "{}\nStatus: {}\nCheckout: {}\nBranch: {}\nStarting HEAD: {}\n\nObjective\n{}\n\nAcceptance criteria\n{}\n\nPre-existing changes\nStaged: {} | Unstaged: {} | Untracked: {}\n\n{}\n{}\nEsc: board",
        task.draft.title,
        task.status.label(),
        checkout.workspace.path.display(),
        checkout.branch,
        checkout.starting_commit,
        task.draft.objective,
        task.draft.acceptance,
        checkout.baseline.initial_changes.staged,
        checkout.baseline.initial_changes.unstaged,
        checkout.baseline.initial_changes.untracked,
        if task.status == crate::model::Status::Cancelled {
            "Task cancelled; checkout reservation released"
        } else if matches!(checkout.state, crate::core::checkout::State::Ready) {
            "Task execution is unavailable"
        } else {
            checkout.reason()
        },
        if task.status == crate::model::Status::Cancelled {
            "Files and branch are retained"
        } else if checkout.preparation_completed_at.is_some() {
            "c: Cancel and release this checkout without changing files"
        } else {
            "Unproven preparation: cancellation cannot release ownership; manual intervention required"
        }
    )
}
pub(super) fn todo_details(task: &Task) -> String {
    let roles = task
        .record
        .as_ref()
        .and_then(|r| r.planned.as_ref())
        .map(|p| {
            format!(
                "Lead: {} | Implement: {} | Review: {}\nTimeout: {}s",
                p.lead.provider,
                p.implementation.provider,
                p.review.provider,
                p.step_timeout_seconds
            )
        })
        .unwrap_or_default();
    format!(
        "{}\nStatus: {}\nCheckout: {}\n\nObjective\n{}\n\nAcceptance criteria\n{}\n\nStart on the Current branch or a New branch. Worktree: Coming soon.\n\n{}\n\ns: Start options | e: edit | d: delete unstarted Todo | Esc: board",
        task.draft.title,
        task.status.label(),
        task.draft.repo,
        task.draft.objective,
        task.draft.acceptance,
        roles
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_is_default_and_worktree_cannot_be_selected_or_submitted() {
        let mut options = Options {
            preview: Some(Preview {
                execution: None,
                directory: "/fixture/repo".into(),
                branch: "feature".into(),
                commit: "pinned".into(),
                initial_changes: crate::core::checkout::InitialChanges {
                    staged: true,
                    unstaged: true,
                    untracked: 1,
                },
            }),
            ..Options::default()
        };
        assert_eq!(options.choice().expect("default"), Choice::Current);
        assert!(options.body().contains("Worktree — Coming soon (disabled)"));
        options.input(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert!(options.choice().is_err(), "new branch needs a name");
        for c in "new/topic".chars() {
            options.input(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        assert_eq!(
            options.choice().expect("new branch"),
            Choice::NewBranch {
                name: "new/topic".into()
            }
        );
        options.input(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(
            options.choice().expect("disabled worktree is skipped"),
            Choice::Current
        );
        options.input(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(
            options.choice().expect("name retained"),
            Choice::NewBranch {
                name: "new/topic".into()
            }
        );
        assert!(!options.body().contains("Base branch"));
    }
    #[test]
    fn prepared_and_cancelled_details_retain_requirements_and_truthful_actions() {
        use crate::core::checkout::{Baseline, Checkout, InitialChanges, State};
        use crate::core::settings::{Planned, Role, WorkspaceMode};
        use crate::core::workspace::Identity;
        let config = crate::config::Config::defaults(std::path::Path::new("/fixture/app"));
        let role = Role {
            provider: config.default_agent,
            agent: config.agent(config.default_agent),
        };
        let effective = Planned {
            workspace_mode: WorkspaceMode::Existing,
            worktree_directory: "/fixture/unused".into(),
            base_branch_choice: "current".into(),
            base_branch: "feature".into(),
            base_branch_issue: None,
            implementation: role.clone(),
            review: role.clone(),
            lead: role,
            max_concurrent_agents: 1,
            max_review_iterations: 1,
            max_process_retries: 0,
            step_timeout_seconds: 10,
            resume_sessions: false,
            unattended_default: false,
            unattended_opt_in: false,
        };
        let identity = Identity {
            path: "/fixture/repo".into(),
            device: 1,
            inode: 2,
        };
        let checkout = Checkout {
            owner: "task".into(),
            token: "token".into(),
            repository: identity.clone(),
            workspace: identity.clone(),
            git_directory: identity,
            original_branch: "feature".into(),
            branch: "feature".into(),
            starting_commit: "pinned".into(),
            choice: Choice::Current,
            effective,
            baseline: Baseline {
                directory: "/fixture/evidence".into(),
                initial_changes: InitialChanges {
                    staged: false,
                    unstaged: false,
                    untracked: 0,
                },
                hash_algorithm: "sha1".into(),
            },
            state: State::Ready,
            preparation_completed_at: Some(1),
        };
        let mut task = Task::todo(crate::model::Draft {
            repo: "/fixture/repo".into(),
            title: "Task".into(),
            objective: "Objective".into(),
            acceptance: "Keep the saved acceptance criteria".into(),
        });
        task.status = crate::model::Status::Blocked;
        task.record = Some(crate::ipc::Todo {
            production: None,
            checkout: Some(checkout),
            execution: None,
            managed: None,
            planned: None,
            workflow: None,
            id: "task".into(),
            project_id: "project".into(),
            title: task.draft.title.clone(),
            objective: task.draft.objective.clone(),
            acceptance: task.draft.acceptance.clone(),
            status: crate::core::models::TodoStatus::Blocked,
            revision: 2,
            created_at: 1,
            updated_at: 1,
        });
        let prepared = details(&task);
        assert!(prepared.contains("Acceptance criteria\nKeep the saved acceptance criteria"));
        assert!(prepared.contains("c: Cancel and release"));
        task.status = crate::model::Status::Cancelled;
        task.record.as_mut().expect("record").status = crate::core::models::TodoStatus::Cancelled;
        let cancelled = details(&task);
        assert!(cancelled.contains("Keep the saved acceptance criteria"));
        assert!(cancelled.contains("checkout reservation released"));
        assert!(!cancelled.contains("c: Cancel"));
        assert!(!cancelled.contains("Checkout ready"));
    }
}
