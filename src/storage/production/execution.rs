//! Each native attempt has its own durable intent and shares one supervised invocation slot.
use super::{Execution, Phase, Step, TodoStatus, fault, owner};
use crate::core::execution::{Phase as ExecutionPhase, Spec};
use crate::core::provider::{Policy, ResultContract, Session};
use crate::ipc::{Fault, Todo};
use rusqlite::{Transaction, params};
use std::path::Path;

pub(super) fn prepare(
    transaction: &Transaction<'_>,
    root: &Path,
    task: &mut Todo,
) -> Result<Execution, Fault> {
    owner(transaction, task)?;
    let workflow = task
        .workflow
        .as_ref()
        .ok_or_else(|| fault("Workflow missing"))?;
    let Phase::Queued { step } = workflow.phase else {
        return Err(fault("Native task is not queued"));
    };
    let production = task
        .production
        .as_ref()
        .ok_or_else(|| fault("Production state missing"))?;
    if production.cancellation_requested {
        return Err(fault("Cancellation prevents dispatch"));
    }
    let checkout = task
        .checkout
        .as_ref()
        .ok_or_else(|| fault("Checkout missing"))?;
    let captured = crate::snapshots::capture(&checkout.workspace.path, &checkout.starting_commit)
        .map_err(fault)?;
    if production.expected_fingerprint.as_ref() != Some(&captured.source.fingerprint) {
        return Err(fault(
            "Source changed at an invocation boundary; no provider was launched and ownership is retained",
        ));
    }
    if step == Step::Assess
        && production.review_fingerprint.as_ref() != Some(&captured.source.fingerprint)
    {
        return Err(fault(
            "Source changed since automated review; a fresh review is required",
        ));
    }
    let initial =
        super::super::snapshots::load(transaction, &task.id, &production.initial_snapshot)?;
    crate::snapshots::verify(&initial).map_err(fault)?;
    let input = if step == Step::Review {
        Some(
            crate::snapshots::retain(root, &task.id, Some(initial.id.clone()), &captured)
                .map_err(fault)?,
        )
    } else {
        None
    };
    let prompt = super::prompt::build(task, step, &captured, &initial, input.as_ref())?;
    let role = match step {
        Step::Implement => &workflow.effective.implementation,
        Step::Review => &workflow.effective.review,
        _ => &workflow.effective.lead,
    };
    let resume = if workflow.effective.resume_sessions && step != Step::Review {
        production.sessions.iter().rev().find(|s| match step {
            Step::Plan | Step::Assess => matches!(s.step, Step::Plan | Step::Assess),
            _ => s.step == step,
        })
    } else {
        None
    };
    let version =
        crate::adapters::codex::capability(&role.agent, &checkout.workspace.path).map_err(fault)?;
    let mut contract = crate::adapters::codex::contract(
        &task.id,
        step,
        role.agent.clone(),
        &checkout.workspace,
        version,
        resume,
    )
    .map_err(fault)?;
    contract.source_fingerprint = Some(captured.source.fingerprint);
    let id = uuid::Uuid::new_v4().to_string();
    let artifacts = root
        .join("artifacts")
        .join(&task.id)
        .join("executions")
        .join(&id);
    let execution = Execution {
        id: id.clone(),
        workstream_id: task.id.clone(),
        launch_token: uuid::Uuid::new_v4().to_string(),
        fixture: false,
        scenario: None,
        native_result: None,
        contract: ResultContract::Codex(contract.clone()),
        spec: Spec {
            executable: role.agent.command.clone(),
            arguments: crate::adapters::codex::arguments(
                &contract,
                &checkout.workspace.path,
                &artifacts,
            ),
            directory: checkout.workspace.path.clone(),
            prompt,
            timeout_seconds: workflow.effective.step_timeout_seconds,
            output_limit: 8 * 1024 * 1024,
            artifacts,
            permission: format!(
                "Codex {}; approval never; hooks/apps/plugins/multi_agent disabled",
                contract.policy.name()
            ),
        },
        phase: ExecutionPhase::LaunchIntended,
        process: None,
        cancellation_requested: false,
        intended_at: super::timestamp()?,
        finished_at: None,
    };
    task.workflow
        .as_mut()
        .ok_or_else(|| fault("Workflow missing"))?
        .begin(id)
        .map_err(fault)?;
    transaction.execute(
        "INSERT INTO executions(id,workstream_id,record,active) VALUES(?1,?2,?3,1)",
        params![execution.id, task.id, serde_json::to_string(&execution)?],
    )?;
    task.execution = Some(execution.clone());
    task.status = TodoStatus::Queued;
    Ok(execution)
}
pub(super) fn finish(
    transaction: &Transaction<'_>,
    root: &Path,
    task: &mut Todo,
    execution: &mut Execution,
) -> Result<(), Fault> {
    let ExecutionPhase::Finished {
        success,
        stopped,
        reason,
        ..
    } = &execution.phase
    else {
        return Err(fault("Native result has no stopped outcome"));
    };
    let (success, stopped, reason) = (*success, *stopped, reason.clone());
    let cancelled = execution.cancellation_requested
        || task
            .production
            .as_ref()
            .is_some_and(|p| p.cancellation_requested);
    if !stopped || cancelled || !success {
        task.workflow
            .as_mut()
            .ok_or_else(|| fault("Workflow missing"))?
            .block(reason);
        task.status = if cancelled && stopped {
            super::release(transaction, task)?;
            TodoStatus::Cancelled
        } else {
            TodoStatus::Blocked
        };
        return Ok(());
    }
    let ResultContract::Codex(contract) = &execution.contract else {
        return Err(fault("Native contract missing"));
    };
    let result = crate::adapters::codex::retained(execution).map_err(fault)?;
    if uuid::Uuid::parse_str(&result.session_id).is_err()
        || contract
            .requested_session
            .as_ref()
            .is_some_and(|id| id != &result.session_id)
    {
        return Err(fault("Native session identity differs from its contract"));
    }
    execution.native_result = Some(result.clone());
    let checked = (|| -> Result<_, Fault> {
        owner(transaction, task)?;
        let checkout = task
            .checkout
            .as_ref()
            .ok_or_else(|| fault("Checkout missing"))?;
        crate::snapshots::capture(&checkout.workspace.path, &checkout.starting_commit)
            .map_err(fault)
    })();
    let captured = match checked {
        Ok(captured) => captured,
        Err(error) => {
            task.workflow
                .as_mut()
                .ok_or_else(|| fault("Workflow missing"))?
                .block(error.message);
            task.status = TodoStatus::Blocked;
            return Ok(());
        }
    };
    if contract.policy == Policy::ReadOnly
        && contract.source_fingerprint.as_ref() != Some(&captured.source.fingerprint)
    {
        task.workflow
            .as_mut()
            .ok_or_else(|| fault("Workflow missing"))?
            .block(
                "Source changed during a read-only invocation; the result cannot advance this task"
                    .into(),
            );
        task.status = TodoStatus::Blocked;
        return Ok(());
    }
    let production = task
        .production
        .as_mut()
        .ok_or_else(|| fault("Production state missing"))?;
    production.sessions.push(Session {
        id: result.session_id,
        task: task.id.clone(),
        step: contract.step,
        agent: contract.agent.clone(),
        directory: task
            .checkout
            .as_ref()
            .ok_or_else(|| fault("Checkout missing"))?
            .workspace
            .clone(),
        policy: contract.policy,
    });
    let workflow = task
        .workflow
        .as_mut()
        .ok_or_else(|| fault("Workflow missing"))?;
    match workflow.finish(
        &execution.id,
        result.outcome,
        uuid::Uuid::new_v4().to_string(),
    ) {
        Ok(()) => production.expected_fingerprint = Some(captured.source.fingerprint.clone()),
        Err(reason) => workflow.block(format!("Invalid native handoff: {reason}")),
    }
    if contract.step == Step::Review
        && matches!(workflow.phase, Phase::Queued { step: Step::Assess })
    {
        production.review_fingerprint = Some(captured.source.fingerprint.clone());
    }
    if matches!(workflow.phase, Phase::NeedsReview { .. }) {
        let readiness = (|| -> Result<_, Fault> {
            if production.review_fingerprint.as_ref() != Some(&captured.source.fingerprint) {
                return Err(fault(
                    "Source differs from the automated review; readiness is blocked",
                ));
            }
            let active: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM executions WHERE workstream_id=?1 AND active=1)",
                [&task.id],
                |r| r.get(0),
            )?;
            if active {
                return Err(fault("An invocation may still modify the checkout"));
            }
            let initial =
                super::super::snapshots::load(transaction, &task.id, &production.initial_snapshot)?;
            let implementation_execution:String=transaction.query_row("SELECT id FROM executions WHERE workstream_id=?1 AND json_extract(record,'$.contract.contract.step')='implement' ORDER BY rowid DESC LIMIT 1",[&task.id],|r|r.get(0))?;
            let implementation_record =
                super::super::execution::load(transaction, &implementation_execution)?;
            let review_record = super::super::execution::load(
                transaction,
                workflow
                    .review_execution_id
                    .as_deref()
                    .ok_or_else(|| fault("Review execution missing"))?,
            )?;
            let mut execution_evidence =
                crate::adapters::codex::verification_evidence(&implementation_record)
                    .map_err(fault)?;
            execution_evidence.extend(
                crate::adapters::codex::verification_evidence(&review_record).map_err(fault)?,
            );
            let context = crate::core::snapshot::Context {
                execution_evidence,
                title: task.title.clone(),
                objective: task.objective.clone(),
                acceptance: task.acceptance.clone(),
                implementation_execution,
                review_execution: workflow
                    .review_execution_id
                    .clone()
                    .ok_or_else(|| fault("Review execution missing"))?,
                implementation: workflow
                    .implementation
                    .clone()
                    .ok_or_else(|| fault("Implementation report missing"))?,
                review: workflow
                    .review
                    .clone()
                    .ok_or_else(|| fault("Review report missing"))?,
                assessment: workflow
                    .assessment
                    .clone()
                    .ok_or_else(|| fault("Readiness rationale missing"))?,
            };
            let snapshot =
                crate::snapshots::retain_review(root, &task.id, &initial, &captured, context)
                    .map_err(fault)?;
            super::super::snapshots::record(transaction, &snapshot, "pending")?;
            Ok(snapshot)
        })();
        match readiness {
            Ok(snapshot) => {
                workflow.phase = Phase::NeedsReview {
                    review_token: snapshot.id.clone(),
                };
                production.pending_snapshot = Some(snapshot.id.clone());
                production.review_snapshot = Some(snapshot.id);
            }
            Err(error) => workflow.block(error.message),
        }
    }
    task.status = workflow.status();
    Ok(())
}
