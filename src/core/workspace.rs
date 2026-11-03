//! Durable managed-workspace intent and ownership, separate from agent execution.
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::settings::Planned;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Identity {
    pub(crate) path: PathBuf,
    pub(crate) device: u64,
    pub(crate) inode: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Managed {
    pub(crate) owner: String,
    pub(crate) token: String,
    pub(crate) repository: Identity,
    pub(crate) source: PathBuf,
    pub(crate) base_branch: String,
    pub(crate) base_commit: String,
    pub(crate) branch: String,
    pub(crate) path: PathBuf,
    pub(crate) effective: Planned,
    pub(crate) state: State,
    pub(crate) owned: Option<Owned>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub(crate) enum State {
    Intent,
    Ready,
    Blocked { reason: String },
}

impl Managed {
    pub(crate) fn reason(&self) -> &str {
        match &self.state {
            State::Intent => "Workspace provisioning intent recorded",
            State::Ready => "Workspace ready; real execution is not implemented",
            State::Blocked { reason } => reason,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Owned {
    pub(crate) workspace: Identity,
    pub(crate) git_directory: Identity,
}
