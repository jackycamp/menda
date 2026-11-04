//! Normal checkout Start choices and truthful preparation details.
use crate::core::checkout::{Choice, Preview};
use crate::model::Task;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
#[derive(Clone, Debug, Default)]
pub(super) struct Options {
    selection: Selection,
    name: String,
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
        format!(
            "Choose where to start:\n{} Current branch (default)\n{} New branch\n  Worktree — Coming soon (disabled)\n\nNew branch name: {}\n\n{}\n\nBoth supported choices use this same checkout and current HEAD. Pre-existing changes are retained. No agent runs; the task stops as Blocked.\n\nTab/arrows: choose | type new name | Enter: Start",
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
            preview
        )
    }
}
pub(super) fn details(task: &Task) -> String {
    let Some(checkout) = task.record.as_ref().and_then(|r| r.checkout.as_ref()) else {
        return String::new();
    };
    format!(
        "{}\nStatus: {}\nCheckout: {}\nBranch: {}\nStarting HEAD: {}\nOriginal branch: {}\nChoice: {:?}\n\nObjective\n{}\n\nPre-existing changes (present before this task)\nStaged: {} | Unstaged: {} | Untracked: {}\nInitial evidence: {}\nTracked patches and untracked hashes retained. Untracked contents are not copied. This is not a review snapshot or task output.\n\n{}\n\nNo coding agent has run. Files and branches stay in this checkout.\n{}\nEsc: board",
        task.draft.title,
        task.status.label(),
        checkout.workspace.path.display(),
        checkout.branch,
        checkout.starting_commit,
        checkout.original_branch,
        checkout.choice,
        task.draft.objective,
        checkout.baseline.initial_changes.staged,
        checkout.baseline.initial_changes.unstaged,
        checkout.baseline.initial_changes.untracked,
        checkout.baseline.directory.display(),
        checkout.reason(),
        if checkout.preparation_completed_at.is_some() {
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
        "{}\nStatus: {}\nCheckout: {}\n\nObjective\n{}\n\nAcceptance criteria\n{}\n\nStart defaults to Current branch. New branch uses the same checkout at its current HEAD. Worktree: Coming soon.\n\nCurrent branch, HEAD and pre-existing changes are checked in the Start dialog and pinned at Start. Dirty changes are allowed and retained. Save grants no execution permission.\n\n{}\n\nNo checkout ownership has been acquired. No agent has run.\n\ns: Start options | e: edit | d: delete unstarted Todo | Esc: board",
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
}
