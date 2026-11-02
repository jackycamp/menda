use crate::core::models::{Attempt, AttemptResult};
use crate::core::outcomes::Outcome;
use crate::core::workflow::Phase;
use crate::model::{STEPS, Task};

pub(super) fn details(task: &Task, attempts: &[Attempt], review_only: bool) -> String {
    let Some(record) = task.record.as_ref() else {
        return String::new();
    };
    let Some(workflow) = record.workflow.as_ref() else {
        return String::new();
    };
    let mut text = format!(
        "SIMULATION ONLY — no real agent, source edit, Git diff, or test execution\n{}\nStatus: {}\nRepo: {}\n\nObjective\n{}\nAcceptance criteria\n{}\n\nWorkflow: {} v{}\nCurrent pass: {} | Revision/re-review budget: {}/{}\nSafe process retries: {}/{}\n\n",
        task.draft.title,
        task.status.label(),
        task.draft.repo,
        task.draft.objective,
        task.draft.acceptance,
        workflow.identifier,
        workflow.version,
        workflow.revision_round + 1,
        workflow.revision_round,
        workflow.effective.max_review_iterations,
        workflow.process_retries_used,
        workflow.effective.max_process_retries
    );
    if !review_only {
        text.push_str("Progress (current pass; earlier results are historical)\n");
        for (i, label) in STEPS.iter().enumerate() {
            let marker = if matches!(workflow.phase, Phase::Completed { .. })
                || task.step.is_some_and(|current| i < current)
            {
                "[done]"
            } else if task.step == Some(i) {
                if matches!(workflow.phase, Phase::Blocked { .. }) {
                    "[blocked]"
                } else {
                    "[current]"
                }
            } else {
                "[pending]"
            };
            text.push_str(&format!("{marker} {label}\n"));
        }
        text.push_str(&format!("\nEffective simulation roles (configuration only; providers NOT invoked)\nLead: {} / {} / effort {}\nImplement: {} / {} / effort {}\nReview: {} / {} / effort {}\nNo workspace is created or reserved.\n\nSimulated session IDs (not resumable in provider CLIs)\nLead: {}\nImplementation: {}\nReviews use a fresh simulated session for each invocation.\n",
            workflow.effective.lead.provider,workflow.effective.lead.agent.model.as_deref().unwrap_or("provider default"),effort(workflow.effective.lead.agent.effort),
            workflow.effective.implementation.provider,workflow.effective.implementation.agent.model.as_deref().unwrap_or("provider default"),effort(workflow.effective.implementation.agent.effort),
            workflow.effective.review.provider,workflow.effective.review.agent.model.as_deref().unwrap_or("provider default"),effort(workflow.effective.review.agent.effort),
            workflow.lead_session_id,workflow.implementation_session_id));
        if let Some(plan) = &workflow.plan {
            text.push_str(&format!(
                "\nSimulated Lead plan\n{}\nAssignment: {}\n",
                plan.plan.join("\n"),
                plan.assignment
            ));
        }
    }
    match &workflow.phase {
        Phase::Blocked {reason,requested_information,response,recoverable,..}=>text.push_str(&format!("\nATTENTION: {reason}\nRequested information: {}\nRecorded response: {}\n{}\n",requested_information.as_deref().unwrap_or("None"),response.as_deref().unwrap_or("None"),if *recoverable {"f: respond if clarification is required; s: Resume explicitly"} else {"This block cannot be cleared by Resume."})),
        Phase::NeedsReview {review_token}=>text.push_str(&format!("\nHuman approval required. Simulation will NOT complete automatically.\nSimulated review token: {review_token}\na: approve simulation | f: request changes with feedback\n")),
        Phase::Completed {approved_review_token}=>text.push_str(&format!("\nCompleted by explicit human approval of simulated review {approved_review_token}.\nNo real Git snapshot was approved.\n")),
        _=>{},
    }
    if let Some(implementation) = &workflow.implementation {
        text.push_str(&format!("\nImplementation summary\n{}\nVerification: agent-reported SIMULATED data; no commands ran\n{}\n",implementation.summary,serde_json::to_string_pretty(&implementation.verification).unwrap_or_default()));
    }
    if let Some(review) = &workflow.review {
        text.push_str(&format!("\nAutomated review (SIMULATED)\nReview execution: {}\n{}\nFindings and verification gaps\n{}\n",workflow.review_execution_id.as_deref().unwrap_or("None"),review.summary,serde_json::to_string_pretty(review).unwrap_or_default()));
    }
    if let Some(assessment) = &workflow.assessment {
        text.push_str(&format!("\nTask Lead readiness / revision rationale (SIMULATED)\n{}\n{}\nAccepted findings: {}\nDisputed findings: {}\n",assessment.reason,assessment.instructions.as_deref().unwrap_or("No revision requested"),assessment.accepted_findings.join(", "),serde_json::to_string(&assessment.disputed_findings).unwrap_or_default()));
    }
    if !workflow.clarification_history.is_empty() {
        text.push_str(&format!(
            "\nClarification responses\n{}\n",
            workflow.clarification_history.join("\n")
        ));
    }
    if !workflow.feedback_history.is_empty() {
        text.push_str(&format!(
            "\nHuman feedback history\n{}\n",
            workflow.feedback_history.join("\n")
        ));
    }
    text.push_str("\nDiff / snapshot\nNo real changes or retained Git snapshot. Simulation approval cannot approve real code.\n");
    text.push_str("\nChronological execution attempts (h: refresh)\n");
    for attempt in attempts {
        let summary = match &attempt.result {
            None => "Simulated invocation running".into(),
            Some(AttemptResult::Interrupted) => "Interrupted; manual Resume required".into(),
            Some(AttemptResult::Invalid { reason }) => format!("Invalid result: {reason}"),
            Some(AttemptResult::Completed { outcome }) => match outcome {
                Outcome::Plan(_) => "Simulated plan recorded".into(),
                Outcome::Implement(result) => result.summary.clone(),
                Outcome::Review(result) => result.summary.clone(),
                Outcome::Assess(result) => result.reason.clone(),
                Outcome::NeedsIntervention { reason, .. }
                | Outcome::SafeProcessFailure { reason } => reason.clone(),
            },
        };
        text.push_str(&format!(
            "Pass {} / {} / visit {} / {}\n  Session: {}\n  {summary}\n  Artifact: {}\n",
            attempt.pass,
            attempt.step.label(),
            attempt.attempt_number,
            attempt.id,
            attempt.session_id,
            attempt.artifact_path.as_deref().unwrap_or("Not written")
        ));
    }
    if attempts.is_empty() {
        text.push_str("No attempts loaded; press h to fetch history.\n");
    }
    text.push_str("\ns: Start/Resume | r: review | a: approve simulation | f: feedback/clarification | Esc: board\n");
    text
}
fn effort(effort: Option<crate::core::settings::Effort>) -> &'static str {
    use crate::core::settings::Effort;
    match effort {
        None => "provider default",
        Some(Effort::Low) => "low",
        Some(Effort::Medium) => "medium",
        Some(Effort::High) => "high",
        Some(Effort::Xhigh) => "xhigh",
        Some(Effort::Max) => "max",
    }
}
