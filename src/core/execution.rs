//! Durable run specifications, provider identity, and supervision state.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FixtureScenario {
    #[default]
    Happy,
    Slow,
    Child,
    LeaderExits,
    IgnoreTerm,
    Flood,
    Malformed,
    Missing,
    Oversized,
    Nonzero,
    StdinStall,
    LateOutput,
}
impl FixtureScenario {
    pub(crate) const ALL: [Self; 12] = [
        Self::Happy,
        Self::Slow,
        Self::Child,
        Self::LeaderExits,
        Self::IgnoreTerm,
        Self::Flood,
        Self::Malformed,
        Self::Missing,
        Self::Oversized,
        Self::Nonzero,
        Self::StdinStall,
        Self::LateOutput,
    ];
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Happy => "happy",
            Self::Slow => "slow",
            Self::Child => "child",
            Self::LeaderExits => "leader_exits",
            Self::IgnoreTerm => "ignore_term",
            Self::Flood => "flood",
            Self::Malformed => "malformed",
            Self::Missing => "missing",
            Self::Oversized => "oversized",
            Self::Nonzero => "nonzero",
            Self::StdinStall => "stdin_stall",
            Self::LateOutput => "late_output",
        }
    }
}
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
    #[cfg(feature = "desktop")]
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Working => "Working",
            Self::Waiting => "Waiting on you",
            Self::Idle => "Idle",
            Self::Finished => "Finished",
            Self::Failed => "Failed",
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

/// The bounded run fields needed by a task card and its status subscription.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Summary {
    pub(crate) id: String,
    pub(crate) phase: Phase,
    pub(crate) cancellation_requested: bool,
    pub(crate) provider: super::settings::Provider,
    pub(crate) directory: PathBuf,
    pub(crate) session_id: Option<String>,
}

impl Summary {
    pub(crate) fn from_run(execution: &Execution) -> Option<Self> {
        let lead = execution.lead.as_ref()?;
        Some(Self {
            id: execution.id.clone(),
            phase: execution.phase.clone(),
            cancellation_requested: execution.cancellation_requested,
            provider: lead.provider,
            directory: lead.workspace.path.clone(),
            session_id: lead.session_id.clone(),
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Execution {
    pub(crate) id: String,
    pub(crate) workstream_id: String,
    pub(crate) launch_token: String,
    pub(crate) fixture: bool,
    pub(crate) scenario: Option<FixtureScenario>,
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
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct FixtureResult {
    pub(crate) fixture: bool,
    pub(crate) execution_id: String,
    pub(crate) launch_token: String,
    pub(crate) summary: String,
    pub(crate) verification_passed: bool,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LogStream {
    Stdout,
    Stderr,
}
impl LogStream {
    pub(crate) fn filename(self) -> &'static str {
        match self {
            Self::Stdout => "stdout.log",
            Self::Stderr => "stderr.log",
        }
    }
}
#[derive(Clone, Debug)]
pub(crate) enum Update {
    Inspect,
    Started(ProcessIdentity),
    SessionStarted(String),
    Attention(Attention),
    TaskReport(super::task_report::Report),
    Interrupted {
        stopped: bool,
        reason: String,
    },
    Finished {
        success: bool,
        stopped: bool,
        reason: String,
        exit_code: Option<i32>,
    },
}

/// Dispatch distinguishes an idle queue from a committed state change that needs publication.
#[derive(Debug)]
pub(crate) enum Dispatch {
    Idle,
    Launch(Box<Execution>),
}
