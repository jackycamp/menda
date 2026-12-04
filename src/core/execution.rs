//! Durable session records, provider identity, and attention state.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Spec {
    pub(crate) executable: PathBuf,
    pub(crate) arguments: Vec<String>,
    pub(crate) directory: PathBuf,
    pub(crate) prompt: String,
    pub(crate) timeout_seconds: u32,
    pub(crate) output_limit: u64,
    pub(crate) artifacts: PathBuf,
    pub(crate) permission: String,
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
#[cfg(any(feature = "desktop", test))]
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
/// Signals cross processes. Capture the time at observation, before queuing delivery.
pub(crate) fn attention_time() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .min(i64::MAX as u128) as i64
}
#[cfg(any(feature = "desktop", test))]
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SessionStatus {
    #[serde(default)]
    pub(crate) resumable: bool,
    pub(crate) id: String,
    pub(crate) kind: Kind,
    pub(crate) provider: super::settings::Provider,
    pub(crate) attention: Attention,
    pub(crate) active: bool,
}
#[cfg(any(feature = "desktop", test))]
impl Execution {
    pub(crate) fn interactive(&self) -> bool {
        self.kind == Kind::Interactive
    }
}
/// Session identity learned from the lead provider, not inferred from conversation text.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Lead {
    pub(crate) provider: super::settings::Provider,
    pub(crate) workspace: super::workspace::Identity,
    pub(crate) session_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Execution {
    pub(crate) id: String,
    pub(crate) workstream_id: String,
    pub(crate) launch_token: String,
    pub(crate) fixture: bool,
    #[serde(default)]
    pub(crate) kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) parent_execution_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) lead: Option<Lead>,
    pub(crate) spec: Spec,
    pub(crate) phase: Phase,
    pub(crate) process: Option<ProcessIdentity>,
    pub(crate) cancellation_requested: bool,
    pub(crate) intended_at: i64,
    pub(crate) finished_at: Option<i64>,
}
