//! Explicit guards for one fixed workflow; transitions never launch tools.
use super::outcomes::{Action, Assessment, Implementation, Outcome, Plan, Review};
use super::settings::Planned;
use super::status::TodoStatus;
use serde::{Deserialize, Serialize};

pub(crate) const WORKFLOW_VERSION: u32 = 1;
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Step {
    Plan,
    Implement,
    Review,
    Assess,
}
impl Step {
    pub(crate) fn index(self) -> usize {
        match self {
            Self::Plan => 0,
            Self::Implement => 1,
            Self::Review => 2,
            Self::Assess => 3,
        }
    }
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Plan => "Plan",
            Self::Implement => "Implement",
            Self::Review => "Review",
            Self::Assess => "Assess findings",
        }
    }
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
impl Scenario {
    pub(crate) const ALL: [Self; 6] = [
        Self::Happy,
        Self::Clarification,
        Self::ReviewChanges,
        Self::MissingVerification,
        Self::ExhaustRevisions,
        Self::SafeRetry,
    ];
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Happy => "Happy path",
            Self::Clarification => "Needs clarification",
            Self::ReviewChanges => "Reviewer requests revision",
            Self::MissingVerification => "Missing verification (blocks)",
            Self::ExhaustRevisions => "Revision budget exhausted",
            Self::SafeRetry => "Safe process retry",
        }
    }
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
impl Workflow {
    pub(crate) fn new_simulated(
        effective: Planned,
        scenario: Scenario,
        lead_session_id: String,
        implementation_session_id: String,
    ) -> Self {
        Self {
            started_at: 0,
            identifier: "implement-review".into(),
            version: WORKFLOW_VERSION,
            simulated: true,
            phase: Phase::Queued { step: Step::Plan },
            scenario,
            effective,
            revision_round: 0,
            process_retries_used: 0,
            invocation_count: 0,
            clarified: false,
            lead_session_id,
            implementation_session_id,
            plan: None,
            implementation: None,
            review: None,
            review_execution_id: None,
            assessment: None,
            human_feedback: None,
            feedback_history: vec![],
            clarification_history: vec![],
        }
    }
    pub(crate) fn new_production(effective: Planned) -> Self {
        let mut workflow =
            Self::new_simulated(effective, Scenario::Happy, String::new(), String::new());
        workflow.simulated = false;
        workflow
    }
    pub(crate) fn status(&self) -> TodoStatus {
        match self.phase {
            Phase::Queued { .. } => TodoStatus::Queued,
            Phase::Running { .. } => TodoStatus::Running,
            Phase::NeedsReview { .. } => TodoStatus::NeedsReview,
            Phase::Blocked { .. } => TodoStatus::Blocked,
            Phase::Completed { .. } => TodoStatus::Completed,
        }
    }
    pub(crate) fn validate_version(&self) -> Result<(), String> {
        if self.identifier != "implement-review"
            || self.version != WORKFLOW_VERSION
            || (!self.simulated
                && (!self.lead_session_id.is_empty() || !self.implementation_session_id.is_empty()))
        {
            return Err("incompatible workflow; explicit migration required".into());
        }
        Ok(())
    }
    pub(crate) fn begin(&mut self, attempt_id: String) -> Result<Step, String> {
        self.validate_version()?;
        let Phase::Queued { step } = self.phase else {
            return Err("task is not queued".into());
        };
        self.invocation_count = self
            .invocation_count
            .checked_add(1)
            .ok_or("invocation counter exhausted")?;
        self.phase = Phase::Running { step, attempt_id };
        Ok(step)
    }
    pub(crate) fn block(&mut self, reason: String) {
        let continuation = match self.phase {
            Phase::Queued { step } | Phase::Running { step, .. } => Some(step),
            _ => None,
        };
        self.phase = Phase::Blocked {
            reason,
            requested_information: None,
            continuation,
            response: None,
            recoverable: false,
        };
    }
    pub(crate) fn finish(
        &mut self,
        attempt_id: &str,
        outcome: Outcome,
        review_token: String,
    ) -> Result<(), String> {
        self.validate_version()?;
        let Phase::Running {
            step,
            attempt_id: expected,
        } = &self.phase
        else {
            return Err("no active attempt".into());
        };
        if expected != attempt_id {
            return Err("attempt is stale".into());
        }
        let step = *step;
        match outcome {
            Outcome::NeedsIntervention {
                reason,
                requested_information,
                verification,
            } => {
                if matches!(step, Step::Implement | Step::Review) {
                    verification
                        .as_ref()
                        .ok_or("implementation/review intervention requires a verification report")?
                        .validate()?;
                }
                if reason.trim().is_empty() || requested_information.trim().is_empty() {
                    return Err("intervention requires a reason and requested information".into());
                }
                self.phase = Phase::Blocked {
                    reason,
                    requested_information: Some(requested_information),
                    continuation: Some(step),
                    response: None,
                    recoverable: true,
                };
            }
            Outcome::SafeProcessFailure { reason } => {
                if !self.simulated {
                    self.block(format!(
                        "Native process failed; side effects require inspection: {reason}"
                    ));
                    return Ok(());
                }
                if self.process_retries_used >= self.effective.max_process_retries {
                    self.block(format!("Process retry budget exhausted: {reason}"));
                } else {
                    self.process_retries_used += 1;
                    self.phase = Phase::Queued { step };
                }
            }
            Outcome::Plan(plan) if step == Step::Plan => {
                if plan.plan.is_empty()
                    || plan.assignment.trim().is_empty()
                    || plan.acceptance_criteria.is_empty()
                    || plan.verification_requirements.is_empty()
                {
                    return Err("planning result is incomplete".into());
                }
                self.plan = Some(plan);
                self.phase = Phase::Queued {
                    step: Step::Implement,
                };
            }
            Outcome::Implement(result) if step == Step::Implement => {
                result.verification.validate()?;
                if result.summary.trim().is_empty() {
                    return Err("implementation requires a summary".into());
                }
                self.human_feedback = None;
                self.implementation = Some(result);
                self.review = None;
                self.review_execution_id = None;
                self.assessment = None;
                self.phase = Phase::Queued { step: Step::Review };
            }
            Outcome::Review(review) if step == Step::Review => {
                review.verification.validate()?;
                let mut ids = std::collections::HashSet::new();
                if review.summary.trim().is_empty()
                    || review.findings.iter().any(|f| {
                        f.id.trim().is_empty()
                            || f.description.trim().is_empty()
                            || !ids.insert(f.id.as_str())
                    })
                {
                    return Err("review findings require unique IDs and descriptions".into());
                }
                self.review = Some(review);
                self.review_execution_id = Some(attempt_id.into());
                self.phase = Phase::Queued { step: Step::Assess };
            }
            Outcome::Assess(assessment) if step == Step::Assess => {
                self.assess(assessment, review_token)?;
            }
            _ => return Err("outcome does not match the active workflow step".into()),
        }
        Ok(())
    }
    fn assess(&mut self, assessment: Assessment, review_token: String) -> Result<(), String> {
        if self.review_execution_id.as_deref() != Some(&assessment.review_execution_id)
            || self.review.is_none()
            || assessment.reason.trim().is_empty()
        {
            return Err("assessment must reference the current review and give a rationale".into());
        }
        let review = self.review.as_ref().ok_or("current review missing")?;
        let mut addressed = std::collections::HashSet::new();
        for id in assessment
            .accepted_findings
            .iter()
            .chain(assessment.disputed_findings.iter().map(|d| &d.finding_id))
        {
            if !review.findings.iter().any(|f| &f.id == id) || !addressed.insert(id) {
                return Err("assessment references an unknown or duplicate finding".into());
            }
        }
        if addressed.len() != review.findings.len()
            || assessment
                .disputed_findings
                .iter()
                .any(|d| d.rationale.trim().is_empty())
        {
            return Err("all findings must be addressed; disputes require rationale".into());
        }
        match assessment.action {
            Action::ReadyForHuman => {
                if self.human_feedback.is_some() || !assessment.accepted_findings.is_empty() {
                    return Err(
                        "unresolved human feedback or accepted findings prevent readiness".into(),
                    );
                }
                self.phase = Phase::NeedsReview { review_token };
            }
            Action::Revise | Action::ReviewAgain => {
                if assessment.action == Action::Revise
                    && assessment
                        .instructions
                        .as_deref()
                        .is_none_or(|s| s.trim().is_empty())
                {
                    return Err("revision requires scoped instructions".into());
                }
                if self.revision_round >= self.effective.max_review_iterations {
                    self.block(
                        "Revision/re-review budget exhausted; human intervention required".into(),
                    );
                } else {
                    self.revision_round += 1;
                    self.phase = Phase::Queued {
                        step: if assessment.action == Action::Revise {
                            Step::Implement
                        } else {
                            Step::Review
                        },
                    };
                }
            }
        }
        self.assessment = Some(assessment);
        Ok(())
    }
    pub(crate) fn request_changes(&mut self, feedback: String) -> Result<(), String> {
        self.validate_version()?;
        if !matches!(self.phase, Phase::NeedsReview { .. }) {
            return Err("task is not waiting for human review".into());
        }
        if feedback.trim().is_empty() {
            return Err("change requests require feedback".into());
        }
        self.feedback_history.push(feedback.clone());
        self.human_feedback = Some(feedback);
        self.phase = Phase::Queued { step: Step::Assess };
        Ok(())
    }
    pub(crate) fn approve(&mut self, token: &str) -> Result<(), String> {
        self.validate_version()?;
        let Phase::NeedsReview { review_token } = &self.phase else {
            return Err("task is not waiting for human approval".into());
        };
        if review_token != token || self.human_feedback.is_some() {
            return Err("approval is stale or feedback is unresolved".into());
        }
        self.phase = Phase::Completed {
            approved_review_token: token.into(),
        };
        Ok(())
    }
    pub(crate) fn respond(&mut self, response: String) -> Result<(), String> {
        self.validate_version()?;
        let Phase::Blocked {
            requested_information: Some(_),
            response: answer,
            recoverable: true,
            ..
        } = &mut self.phase
        else {
            return Err("task has no open clarification request".into());
        };
        if response.trim().is_empty() {
            return Err("clarification response cannot be empty".into());
        }
        self.clarification_history.push(response.clone());
        *answer = Some(response);
        Ok(())
    }
    pub(crate) fn resume(&mut self) -> Result<(), String> {
        self.validate_version()?;
        let Phase::Blocked {
            continuation: Some(step),
            requested_information,
            response,
            recoverable: true,
            ..
        } = &self.phase
        else {
            return Err("this block cannot be cleared by Resume".into());
        };
        if requested_information.is_some() && response.is_none() {
            return Err("submit clarification before Resume".into());
        }
        self.clarified |= response.is_some();
        self.phase = Phase::Queued { step: *step };
        Ok(())
    }
    pub(crate) fn interrupt(&mut self) {
        if !self.simulated {
            self.block("Execution interrupted; manual intervention required".into());
            return;
        }
        let step = match self.phase {
            Phase::Queued { step } | Phase::Running { step, .. } => Some(step),
            _ => None,
        };
        if let Some(step) = step {
            self.phase = Phase::Blocked {
                reason: "Simulation interrupted; explicit Resume required".into(),
                requested_information: None,
                continuation: Some(step),
                response: None,
                recoverable: true,
            };
        }
    }
}
