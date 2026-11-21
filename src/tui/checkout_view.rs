//! Normal checkout Start choices and truthful preparation details.
use crate::core::checkout::{Choice, Preview};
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
}
