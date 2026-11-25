//! Validated handoff contracts for the four executable workflow roles.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Verification {
    pub(crate) checks: Vec<Check>,
    pub(crate) gaps: Vec<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Check {
    pub(crate) command: String,
    pub(crate) working_directory: String,
    pub(crate) status: CheckStatus,
    pub(crate) exit_code: Option<i32>,
    pub(crate) reason: String,
    pub(crate) evidence: Vec<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CheckStatus {
    Passed,
    Failed,
    NotRun,
    Unknown,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Plan {
    pub(crate) plan: Vec<String>,
    pub(crate) acceptance_criteria: Vec<String>,
    pub(crate) exclusions: Vec<String>,
    pub(crate) verification_requirements: Vec<String>,
    pub(crate) assignment: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Implementation {
    pub(crate) summary: String,
    pub(crate) files_changed: Vec<String>,
    pub(crate) verification: Verification,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Finding {
    pub(crate) id: String,
    pub(crate) description: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Verdict {
    Approved,
    ChangesRequested,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Review {
    pub(crate) verdict: Verdict,
    pub(crate) summary: String,
    pub(crate) findings: Vec<Finding>,
    pub(crate) verification: Verification,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Action {
    Revise,
    ReviewAgain,
    ReadyForHuman,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Dispute {
    pub(crate) finding_id: String,
    pub(crate) rationale: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Assessment {
    pub(crate) action: Action,
    pub(crate) reason: String,
    pub(crate) instructions: Option<String>,
    pub(crate) review_execution_id: String,
    pub(crate) accepted_findings: Vec<String>,
    pub(crate) disputed_findings: Vec<Dispute>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "step", content = "result", rename_all = "snake_case")]
pub(crate) enum Outcome {
    Plan(Plan),
    Implement(Implementation),
    Review(Review),
    Assess(Assessment),
    NeedsIntervention {
        reason: String,
        requested_information: String,
        verification: Option<Verification>,
    },
    SafeProcessFailure {
        reason: String,
    },
}

impl Verification {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.checks.is_empty() && self.gaps.is_empty() {
            return Err("verification must describe checks or an explicit gap".into());
        }
        for check in &self.checks {
            if check.command.trim().is_empty() || check.working_directory.trim().is_empty() {
                return Err("verification check requires command and working directory".into());
            }
            if matches!(check.status, CheckStatus::NotRun | CheckStatus::Unknown)
                && check.reason.trim().is_empty()
            {
                return Err("not-run and unknown checks require a reason".into());
            }
            if check.status == CheckStatus::Passed && check.exit_code != Some(0) {
                return Err("a passing check requires exit code zero".into());
            }
        }
        Ok(())
    }
}
