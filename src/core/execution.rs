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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) start: Option<StartPoint>,
}

pub(crate) const OBSERVATION_ATTEMPTS: u8 = 5;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct StartPoint {
    pub(crate) commit: String,
    pub(crate) branch: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Stash {
    pub(crate) commit: String,
    pub(crate) message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) earlier: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Rewind {
    Rewound {
        previous_head: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        previous_branch_tip: Option<String>,
    },
    AtStart,
    NoStartRecorded,
    NotRepository,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Reset {
    pub(crate) at: i64,
    pub(crate) stash: Option<Stash>,
    pub(crate) rewind: Rewind,
}

impl Reset {
    pub(crate) fn describe(&self) -> String {
        format!(
            "Run reset.{}",
            describe_cleanup(self.stash.as_ref(), &self.rewind)
        )
    }
}

pub(crate) fn describe_cleanup(stash: Option<&Stash>, rewind: &Rewind) -> String {
    let short = |sha: &str| sha.chars().take(8).collect::<String>();
    let mut text = String::new();
    match stash {
        Some(stash) => {
            text.push_str(&format!(
                " Changes saved in stash \"{}\" ({}).",
                stash.message,
                short(&stash.commit)
            ));
            if let Some(earlier) = &stash.earlier {
                text.push_str(&format!(
                    " An earlier attempt saved changes in stash {} with the same message.",
                    short(earlier)
                ));
            }
        }
        None if *rewind == Rewind::NotRepository => {}
        None => text.push_str(" There were no uncommitted changes to save."),
    }
    match rewind {
        Rewind::Rewound {
            previous_head,
            previous_branch_tip,
        } => {
            text.push_str(&format!(" Previous HEAD: {}.", short(previous_head)));
            if let Some(tip) = previous_branch_tip {
                text.push_str(&format!(" Previous branch tip: {}.", short(tip)));
            }
        }
        Rewind::AtStart => text.push_str(" HEAD was already at the start commit."),
        Rewind::NoStartRecorded => {
            text.push_str(" Menda did not record a start commit, so it did not rewind.");
        }
        Rewind::NotRepository => {
            text.push_str(" The workspace is not a Git repository, so Menda did not change files.")
        }
    }
    text
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResetBlocker {
    Interactive,
    Active,
    AlreadyReset,
    Stopped,
    NoProcess,
}

fn reset_blocker(
    kind: Kind,
    phase: &Phase,
    reset: Option<&Reset>,
    process_recorded: bool,
) -> Option<ResetBlocker> {
    if kind == Kind::Interactive {
        Some(ResetBlocker::Interactive)
    } else if phase.active() {
        Some(ResetBlocker::Active)
    } else if reset.is_some() {
        Some(ResetBlocker::AlreadyReset)
    } else if phase.stopped() {
        Some(ResetBlocker::Stopped)
    } else if !process_recorded {
        Some(ResetBlocker::NoProcess)
    } else {
        None
    }
}

impl Execution {
    pub(crate) fn reset_blocker(&self) -> Option<ResetBlocker> {
        reset_blocker(
            self.kind,
            &self.phase,
            self.reset.as_ref(),
            self.process.is_some(),
        )
    }
}

#[cfg(feature = "desktop")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Connection {
    Healthy,
    Retrying(u8),
    Lost,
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
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) observation_failures: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) process_recorded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reset: Option<Reset>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) start_recorded: bool,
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
            observation_failures: execution.observation_failures,
            process_recorded: execution.process.is_some(),
            reset: execution.reset.clone(),
            start_recorded: lead.start.is_some(),
        })
    }

    #[cfg(feature = "desktop")]
    pub(crate) fn connection(&self) -> Connection {
        match self.observation_failures {
            0 => Connection::Healthy,
            n if n < OBSERVATION_ATTEMPTS => Connection::Retrying(n),
            _ => Connection::Lost,
        }
    }

    /// Summaries are autonomous only; the interactive check is in [`Execution::reset_blocker`].
    #[cfg(feature = "desktop")]
    pub(crate) fn resettable(&self) -> bool {
        reset_blocker(
            Kind::Autonomous,
            &self.phase,
            self.reset.as_ref(),
            self.process_recorded,
        )
        .is_none()
    }
}

fn is_zero(value: &u8) -> bool {
    *value == 0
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
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) observation_failures: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reset: Option<Reset>,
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
    StartPoint(StartPoint),
    Started(ProcessIdentity),
    Observation {
        failures: u8,
    },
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
