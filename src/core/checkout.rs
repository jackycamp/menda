//! Same-checkout Start choices, retained initial evidence, and durable preparation ownership.
use super::settings::Planned;
use super::workspace::Identity;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Choice {
    #[default]
    Current,
    NewBranch {
        name: String,
    },
    Worktree,
}
impl Choice {
    pub(crate) fn is_current(&self) -> bool {
        matches!(self, Self::Current)
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct InitialChanges {
    pub(crate) staged: bool,
    pub(crate) unstaged: bool,
    pub(crate) untracked: u32,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Preview {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) execution: Option<Box<Planned>>,
    pub(crate) directory: PathBuf,
    pub(crate) branch: String,
    pub(crate) commit: String,
    pub(crate) initial_changes: InitialChanges,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Baseline {
    pub(crate) directory: PathBuf,
    pub(crate) initial_changes: InitialChanges,
    pub(crate) hash_algorithm: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub(crate) enum State {
    Intent,
    Ready,
    Blocked { reason: String },
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Checkout {
    pub(crate) owner: String,
    pub(crate) token: String,
    pub(crate) repository: Identity,
    pub(crate) workspace: Identity,
    pub(crate) git_directory: Identity,
    pub(crate) original_branch: String,
    pub(crate) branch: String,
    pub(crate) starting_commit: String,
    pub(crate) choice: Choice,
    pub(crate) effective: Planned,
    pub(crate) baseline: Baseline,
    pub(crate) state: State,
    pub(crate) preparation_completed_at: Option<i64>,
}
impl Checkout {
    pub(crate) fn reason(&self) -> &str {
        match &self.state {
            State::Intent => "Checkout preparation intent recorded",
            State::Ready => "Checkout ready; real execution is not implemented",
            State::Blocked { reason } => reason,
        }
    }
}
