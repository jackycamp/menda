//! One agent run: spec, phase, kind, process identity, workspace identity.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Spec {
    pub(crate) executable: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) arguments: Option<Vec<String>>,
    pub(crate) directory: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) timeout_seconds: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) output_limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) artifacts: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) permission: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct ProcessIdentity {
    pub(crate) pid: u32,
    pub(crate) group: u32,
    pub(crate) start_observation: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub(crate) enum Phase {
    LaunchIntended,
    Running,
    Cancelling,
    Finished {
        success: bool,
        stopped: bool,
        reason: String,
        exit_code: Option<i32>,
    },
    Interrupted {
        reason: String,
        #[serde(default)]
        stopped: bool,
    },
}
impl Phase {
    pub(crate) fn active(&self) -> bool {
        matches!(
            self,
            Self::LaunchIntended | Self::Running | Self::Cancelling
        )
    }

    pub(crate) fn stopped(&self) -> bool {
        matches!(
            self,
            Self::Finished { stopped: true, .. } | Self::Interrupted { stopped: true, .. }
        )
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    #[default]
    Autonomous,
    Interactive,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Attention {
    Working,
    Waiting,
    Idle,
    Finished,
    Failed,
}
// Signals cross processes. Capture the time at observation, before queuing delivery.
pub(crate) fn attention_time() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .min(i64::MAX as u128) as i64
}
impl Attention {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::Idle => "idle",
            Self::Finished => "finished",
            Self::Failed => "failed",
        }
    }
}
// Live attention at the time Menda stopped an unfinished session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum InterruptedAttention {
    Working,
    Waiting,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Interruption {
    pub(crate) run_id: String,
    pub(crate) attention: InterruptedAttention,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SessionStatus {
    #[serde(default)]
    pub(crate) resumable: bool,
    pub(crate) id: String,
    kind: Kind,
    pub(crate) provider: super::agent::Provider,
    pub(crate) attention: Attention,
    pub(crate) active: bool,
}
impl Execution {
    pub(crate) fn interactive(&self) -> bool {
        self.kind == Kind::Interactive
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct ProviderSession {
    pub(crate) provider: super::agent::Provider,
    pub(crate) workspace: WorkspaceIdentity,
    pub(crate) session_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Execution {
    pub(crate) id: String,
    #[serde(rename = "workstream_id")]
    pub(crate) task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) launch_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) fixture: Option<bool>,
    #[serde(default)]
    pub(crate) kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) parent_execution_id: Option<String>,
    #[serde(default, rename = "lead", skip_serializing_if = "Option::is_none")]
    pub(crate) provider_session: Option<ProviderSession>,
    pub(crate) spec: Spec,
    pub(crate) phase: Phase,
    pub(crate) process: Option<ProcessIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cancellation_requested: Option<bool>,
    pub(crate) intended_at: i64,
    pub(crate) finished_at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
// Serde puts this name in the error text for malformed stored workspace data.
#[serde(rename = "Identity")]
pub(crate) struct WorkspaceIdentity {
    pub(crate) path: PathBuf,
    device: u64,
    inode: u64,
}

impl WorkspaceIdentity {
    pub(crate) fn matches_directory(&self) -> bool {
        self.path.is_dir() && Self::read(&self.path).is_ok_and(|found| found == *self)
    }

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
