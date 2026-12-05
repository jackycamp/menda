//! Durable managed-workspace intent and ownership, separate from agent execution.
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::settings::Planned;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Identity {
    pub(crate) path: PathBuf,
    pub(crate) device: u64,
    pub(crate) inode: u64,
}

impl Identity {
    /// Read the canonical path and native identity without changing the workspace.
    pub(crate) fn read(path: &Path) -> std::io::Result<Self> {
        let path = path.canonicalize()?;
        let metadata = path.metadata()?;
        Ok(Self {
            path,
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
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

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Owned {
    pub(crate) workspace: Identity,
    pub(crate) git_directory: Identity,
}
