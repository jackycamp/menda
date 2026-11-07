//! Native Codex invocation contracts and compatible conversation identities.
use super::outcomes::Outcome;
use super::settings::Agent;
use super::workflow::Step;
use super::workspace::Identity;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Policy {
    ReadOnly,
    WorkspaceWrite,
}
impl Policy {
    pub(crate) fn for_step(step: Step) -> Self {
        if step == Step::Implement {
            Self::WorkspaceWrite
        } else {
            Self::ReadOnly
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Session {
    pub(crate) id: String,
    pub(crate) task: String,
    pub(crate) step: Step,
    pub(crate) agent: Agent,
    pub(crate) directory: Identity,
    pub(crate) policy: Policy,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Contract {
    pub(crate) step: Step,
    pub(crate) agent: Agent,
    pub(crate) cli_version: String,
    pub(crate) policy: Policy,
    pub(crate) requested_session: Option<String>,
    #[serde(default)]
    pub(crate) source_fingerprint: Option<String>,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "provider", content = "contract", rename_all = "snake_case")]
pub(crate) enum ResultContract {
    #[default]
    Fixture,
    Codex(Contract),
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct NativeResult {
    pub(crate) session_id: String,
    pub(crate) outcome: Outcome,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct CommandEvidence {
    pub(crate) execution_id: String,
    pub(crate) command: String,
    pub(crate) exit_code: Option<i32>,
    pub(crate) output: String,
    pub(crate) output_truncated: bool,
}
