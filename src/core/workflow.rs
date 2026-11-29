//! Saved records from the retired workflow. These records cannot schedule a run.
use super::outcomes::{Assessment, Implementation, Plan, Review};
use super::settings::Planned;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Step {
    Plan,
    Implement,
    Review,
    Assess,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scenario {
    #[default]
    Happy,
    Clarification,
    ReviewChanges,
    MissingVerification,
    ExhaustRevisions,
    SafeRetry,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum Phase {
    Queued {
        step: Step,
    },
    Running {
        step: Step,
        attempt_id: String,
    },
    NeedsReview {
        review_token: String,
    },
    Blocked {
        reason: String,
        requested_information: Option<String>,
        continuation: Option<Step>,
        response: Option<String>,
        recoverable: bool,
    },
    Completed {
        approved_review_token: String,
    },
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Workflow {
    pub(crate) started_at: i64,
    pub(crate) identifier: String,
    pub(crate) version: u32,
    pub(crate) simulated: bool,
    pub(crate) phase: Phase,
    pub(crate) scenario: Scenario,
    pub(crate) effective: Planned,
    pub(crate) revision_round: u32,
    pub(crate) process_retries_used: u32,
    pub(crate) invocation_count: u32,
    pub(crate) clarified: bool,
    /// Simulation labels only; native conversation identities belong to provider records.
    pub(crate) lead_session_id: String,
    pub(crate) implementation_session_id: String,
    pub(crate) plan: Option<Plan>,
    pub(crate) implementation: Option<Implementation>,
    pub(crate) review: Option<Review>,
    pub(crate) review_execution_id: Option<String>,
    pub(crate) assessment: Option<Assessment>,
    pub(crate) human_feedback: Option<String>,
    pub(crate) feedback_history: Vec<String>,
    pub(crate) clarification_history: Vec<String>,
}
