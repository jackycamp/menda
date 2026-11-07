use super::models::TodoStatus;
use super::outcomes::*;
use super::workflow::*;

fn workflow(scenario: Scenario, limit: u32) -> Workflow {
    let mut config = crate::config::Config::defaults(std::path::Path::new("/fixture"));
    config.max_review_iterations = limit;
    // Pure tests need no repository discovery; materialize the persisted settings fixture.
    let role = crate::core::settings::Role {
        provider: config.default_agent,
        agent: config.agent(config.default_agent),
    };
    let effective = crate::core::settings::Planned {
        workspace_mode: config.default_workspace_mode,
        worktree_directory: config.worktree_directory,
        base_branch_choice: "auto".into(),
        base_branch: "main".into(),
        base_branch_issue: None,
        implementation: role.clone(),
        review: role.clone(),
        lead: role,
        max_concurrent_agents: 1,
        max_review_iterations: limit,
        max_process_retries: 1,
        step_timeout_seconds: 30,
        resume_sessions: true,
        unattended_default: false,
        unattended_opt_in: false,
    };
    Workflow::new_simulated(
        effective,
        scenario,
        "sim-lead".into(),
        "sim-implement".into(),
    )
}
fn advance(workflow: &mut Workflow) {
    let id = format!("attempt-{}", workflow.invocation_count);
    let step = workflow.begin(id.clone()).expect("queued");
    let outcome = crate::simulation::agent::invoke(workflow, step, "greeting", "Returns Hello")
        .expect("valid fixture");
    workflow
        .finish(
            &id,
            outcome,
            format!("sim-review-{}", workflow.revision_round),
        )
        .expect("valid transition");
}
fn gate(workflow: &mut Workflow) {
    for _ in 0..40 {
        if !matches!(workflow.phase, Phase::Queued { .. }) {
            return;
        }
        advance(workflow);
    }
    panic!("workflow did not reach a gate");
}

#[test]
fn happy_path_requires_explicit_approval_and_rejects_stale_tokens() {
    let mut wf = workflow(Scenario::Happy, 3);
    gate(&mut wf);
    assert_eq!(wf.status(), TodoStatus::NeedsReview);
    assert!(wf.begin("extra".into()).is_err());
    assert!(wf.approve("stale").is_err());
    assert_eq!(wf.status(), TodoStatus::NeedsReview);
    wf.approve("sim-review-0").expect("explicit approval");
    assert_eq!(wf.status(), TodoStatus::Completed);
    assert!(wf.approve("sim-review-0").is_err());
}
#[test]
fn human_feedback_returns_to_assessment_then_fresh_implementation_and_review() {
    let mut wf = workflow(Scenario::Happy, 3);
    gate(&mut wf);
    assert!(wf.request_changes(" ".into()).is_err());
    wf.request_changes("Include an empty-name example".into())
        .expect("feedback");
    assert!(matches!(wf.phase, Phase::Queued { step: Step::Assess }));
    advance(&mut wf);
    assert_eq!(wf.revision_round, 1);
    assert!(matches!(
        wf.phase,
        Phase::Queued {
            step: Step::Implement
        }
    ));
    gate(&mut wf);
    assert_eq!(wf.status(), TodoStatus::NeedsReview);
    assert_eq!(wf.feedback_history, vec!["Include an empty-name example"]);
    assert!(wf.human_feedback.is_none());
    assert!(wf.approve("sim-review-0").is_err());
    wf.approve("sim-review-1").expect("new approval");
}
#[test]
fn clarification_waits_for_response_and_explicit_resume() {
    let mut wf = workflow(Scenario::Clarification, 3);
    gate(&mut wf);
    assert_eq!(wf.status(), TodoStatus::Blocked);
    assert!(wf.resume().is_err());
    assert!(wf.respond(" ".into()).is_err());
    wf.respond("Hello".into()).expect("answer");
    assert_eq!(wf.status(), TodoStatus::Blocked);
    wf.resume().expect("authorized resume");
    gate(&mut wf);
    assert_eq!(wf.status(), TodoStatus::NeedsReview);
}
#[test]
fn review_budget_is_shared_and_exhaustion_cannot_be_cleared_by_resume() {
    let mut wf = workflow(Scenario::ExhaustRevisions, 1);
    gate(&mut wf);
    assert_eq!(wf.revision_round, 1);
    assert_eq!(wf.status(), TodoStatus::Blocked);
    assert!(wf.resume().is_err());
    assert!(wf.approve("anything").is_err());
}
#[test]
fn typed_results_require_verification_and_the_active_step_identity() {
    let mut wf = workflow(Scenario::MissingVerification, 3);
    advance(&mut wf);
    let step = wf
        .begin("implementation".into())
        .expect("implementation queued");
    assert!(
        crate::simulation::agent::invoke(&wf, step, "greeting", "Returns Hello")
            .expect_err("missing verification")
            .contains("verification")
    );
    assert!(
        wf.finish(
            "other-attempt",
            Outcome::NeedsIntervention {
                reason: "reason".into(),
                requested_information: "question".into(),
                verification: None,
            },
            "token".into()
        )
        .is_err()
    );
    assert!(
        wf.finish(
            "implementation",
            Outcome::Plan(Plan {
                plan: vec![],
                acceptance_criteria: vec![],
                exclusions: vec![],
                verification_requirements: vec![],
                assignment: String::new()
            }),
            "token".into()
        )
        .is_err()
    );
}
#[test]
fn safe_retry_budget_and_interruption_continuation_are_persistable() {
    let mut wf = workflow(Scenario::SafeRetry, 3);
    advance(&mut wf);
    assert_eq!(wf.process_retries_used, 1);
    assert_eq!(wf.status(), TodoStatus::Queued);
    let json = serde_json::to_string(&wf).expect("serialize continuation");
    let mut restored: Workflow = serde_json::from_str(&json).expect("restore continuation");
    restored.interrupt();
    assert_eq!(restored.status(), TodoStatus::Blocked);
    restored.resume().expect("manual resume");
    gate(&mut restored);
    assert_eq!(restored.status(), TodoStatus::NeedsReview);
    assert_eq!(restored.process_retries_used, 1);
}

#[test]
fn implementation_intervention_cannot_omit_verification() {
    let mut wf = workflow(Scenario::Happy, 3);
    advance(&mut wf);
    wf.begin("implementation".into()).expect("implementation");
    let error = wf
        .finish(
            "implementation",
            Outcome::NeedsIntervention {
                reason: "blocked".into(),
                requested_information: "question".into(),
                verification: None,
            },
            "token".into(),
        )
        .expect_err("verification still required");
    assert!(error.contains("verification"));
}
