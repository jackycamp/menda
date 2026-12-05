//! Native identity of a directory used by an agent session or file output.
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Identity {
    pub(crate) path: PathBuf,
    pub(crate) device: u64,
    pub(crate) inode: u64,
}

impl Identity {
    /// Check that this path still refers to the same directory.
    pub(crate) fn matches_directory(&self) -> bool {
        self.path.is_dir() && Self::read(&self.path).is_ok_and(|found| found == *self)
    }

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
