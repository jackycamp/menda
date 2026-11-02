use crate::core::outcomes::{
    Action, Assessment, Check, CheckStatus, Finding, Implementation, Outcome, Plan, Review,
    Verdict, Verification,
};
use crate::core::workflow::{Scenario, Step, Workflow};

fn verification() -> Verification {
    Verification {
        checks: vec![Check {
            command: "cargo test".into(),
            working_directory: ".".into(),
            status: CheckStatus::NotRun,
            exit_code: None,
            reason: "SIMULATED: no command was executed".into(),
            evidence: vec![],
        }],
        gaps: vec!["All results are simulated. No source code was changed or tested.".into()],
    }
}

pub(crate) fn invoke(
    workflow: &Workflow,
    step: Step,
    objective: &str,
    acceptance: &str,
) -> Result<Outcome, String> {
    if workflow.scenario == Scenario::SafeRetry && workflow.invocation_count == 1 {
        return Ok(Outcome::SafeProcessFailure {
            reason: "SIMULATED failure before any agent work".into(),
        });
    }
    match step {
        Step::Plan if workflow.scenario == Scenario::Clarification && !workflow.clarified => {
            Ok(Outcome::NeedsIntervention {
                reason: "SIMULATED: a requirement needs clarification".into(),
                requested_information: "What greeting should the fixture demonstrate?".into(),
                verification: None,
            })
        }
        Step::Plan => Ok(Outcome::Plan(Plan {
            plan: vec!["Simulate implementation and independent review".into()],
            acceptance_criteria: [objective, acceptance]
                .into_iter()
                .filter(|value| !value.trim().is_empty())
                .map(str::to_owned)
                .collect(),
            exclusions: vec!["No real agents, source changes, branches, or worktrees".into()],
            verification_requirements: vec!["Report verification as simulated/not run".into()],
            assignment: format!(
                "SIMULATED assignment within objective: {objective}. Clarification: {}",
                workflow
                    .clarification_history
                    .last()
                    .map(String::as_str)
                    .unwrap_or("none required")
            ),
        })),
        Step::Implement if workflow.scenario == Scenario::MissingVerification => {
            // Exercise the same required-field deserialization as a malformed provider result.
            serde_json::from_str::<Implementation>(
                r#"{"summary":"SIMULATED incomplete result","files_changed":[]}"#,
            )
            .map(Outcome::Implement)
            .map_err(|error| format!("Missing verification report: {error}"))
        }
        Step::Implement => Ok(Outcome::Implement(Implementation {
            summary: format!(
                "SIMULATED implementation pass {}; no files modified",
                workflow.revision_round + 1
            ),
            files_changed: vec![],
            verification: verification(),
        })),
        Step::Review => {
            let changes = workflow.scenario == Scenario::ExhaustRevisions
                || (workflow.scenario == Scenario::ReviewChanges && workflow.revision_round == 0);
            Ok(Outcome::Review(Review {
                verdict: if changes {
                    Verdict::ChangesRequested
                } else {
                    Verdict::Approved
                },
                summary: "SIMULATED independent review of the current fixture pass".into(),
                findings: if changes {
                    vec![Finding {
                        id: "F1".into(),
                        description: "SIMULATED: extend greeting test coverage".into(),
                    }]
                } else {
                    vec![]
                },
                verification: verification(),
            }))
        }
        Step::Assess => {
            let review = workflow.review.as_ref().ok_or("current review missing")?;
            let revise = !review.findings.is_empty() || workflow.human_feedback.is_some();
            Ok(Outcome::Assess(Assessment {action:if revise {Action::Revise} else {Action::ReadyForHuman},reason:if revise {"SIMULATED: address current findings and human feedback"} else {"SIMULATED: current pass is ready for human inspection; verification remains not run"}.into(),instructions:revise.then(||format!("SIMULATED scoped revision: {}",workflow.human_feedback.as_deref().unwrap_or("address F1 without expanding scope"))),review_execution_id:workflow.review_execution_id.clone().ok_or("review identity missing")?,accepted_findings:review.findings.iter().map(|f|f.id.clone()).collect(),disputed_findings:vec![]}))
        }
    }
}
