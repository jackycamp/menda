//! Role handoffs select task evidence, never another role's native conversation.
use crate::core::snapshot::Snapshot;
use crate::core::workflow::Step;
use crate::ipc::{Fault, Todo};
use crate::snapshots::Captured;
use serde_json::json;
pub(in super::super) fn build(
    task: &Todo,
    step: Step,
    current: &Captured,
    initial: &Snapshot,
    input: Option<&Snapshot>,
) -> Result<String, Fault> {
    let workflow = task
        .workflow
        .as_ref()
        .ok_or_else(|| super::fault("Workflow missing"))?;
    let checkout = task
        .checkout
        .as_ref()
        .ok_or_else(|| super::fault("Checkout missing"))?;
    let diff = crate::git_command::text(
        &checkout.workspace.path,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--binary",
            &checkout.starting_commit,
            "--",
        ],
    )?;
    let assignment = workflow
        .assessment
        .as_ref()
        .and_then(|a| a.instructions.as_ref())
        .or_else(|| workflow.plan.as_ref().map(|p| &p.assignment));
    if step == Step::Review && input.is_none() {
        return Err(super::fault("Retained review input is missing"));
    }
    let reference = |snapshot: &Snapshot| json!({"id":snapshot.id,"manifest":snapshot.directory.join("manifest.json"),"blob_directory":snapshot.directory.join("blobs"),"source_fingerprint":snapshot.source.fingerprint});
    let task_delta = json!({"committed":crate::core::snapshot::changes(&initial.source.committed,&current.source.committed),"index":crate::core::snapshot::changes(&initial.source.index,&current.source.index),"worktree":crate::core::snapshot::changes(&initial.source.worktree,&current.source.worktree),"untracked":crate::core::snapshot::changes(&initial.source.untracked,&current.source.untracked)});
    let common = json!({"task_id":task.id,"role":step,"objective":task.objective,"acceptance":task.acceptance,"starting_commit":checkout.starting_commit,"source_fingerprint":current.source.fingerprint,"initial_snapshot":reference(initial),"review_input_snapshot":input.map(reference),"task_delta":task_delta,"initial_source_fingerprint":initial.source.fingerprint,"initial_index":initial.source.index,"initial_worktree":initial.source.worktree,"initial_untracked":initial.source.untracked,"current_index":current.source.index,"current_worktree":current.source.worktree,"current_untracked":current.source.untracked,"combined_diff":diff});
    let evidence = if matches!(step, Step::Review | Step::Assess) {
        task.execution
            .as_ref()
            .map(crate::adapters::codex::verification_evidence)
            .transpose()
            .map_err(super::fault)?
            .unwrap_or_default()
    } else {
        vec![]
    };
    let handoff = match step {
        Step::Plan => json!({"requirements":common}),
        Step::Implement => {
            json!({"requirements":common,"plan":workflow.plan,"assignment":assignment,"review":workflow.review,"assessment":workflow.assessment,"human_feedback":workflow.human_feedback})
        }
        Step::Review => {
            json!({"requirements":common,"assignment":assignment,"plan":workflow.plan,"implementation_summary":workflow.implementation.as_ref().map(|i|&i.summary),"implementation_verification":workflow.implementation.as_ref().map(|i|&i.verification),"execution_evidence":evidence})
        }
        Step::Assess => {
            json!({"requirements":common,"plan":workflow.plan,"implementation":workflow.implementation,"review":workflow.review,"review_execution_id":workflow.review_execution_id,"human_feedback":workflow.human_feedback,"execution_evidence":evidence})
        }
    };
    let instructions = "You are executing one Menda role in the selected project. Work only on this task. Preserve pre-existing staged, unstaged and untracked work; initial versions belong to the user, not your output. Do not commit, merge, reset, stash, clean, change branches or spawn other agents. Respect the native sandbox and never seek permission bypass. For Plan: return a concrete plan, acceptance_criteria, exclusions, verification_requirements and scoped assignment. For Implement: follow the assignment, make the required edits, run relevant checks, and report actual verification. For Review: independently inspect current changes against requirements, with stable finding IDs; do not edit source. Compare task_delta versions using the retained initial_snapshot and review_input_snapshot manifests and blob directories. These read-only task artifacts include original untracked bytes that are not Git objects. For Assess: reference the supplied review_execution_id, address all finding IDs, and choose revise/review_again/ready_for_human. Never claim tests passed without actual evidence. Verification evidence references may name stdout.log or stderr.log only; these retain your native command events. Record skipped or unavailable checks as gaps, with reasons. Return the supplied JSON schema envelope: status success with role result and intervention null, or status needs_intervention with result null and reason/requested_information/verification. A review with findings must use changes_requested. Do not choose arbitrary workflow steps.";
    let prompt = format!("{instructions}\n\n{handoff}");
    if prompt.len() > 64 * 1024 {
        return Err(super::fault(
            "Task context exceeds 64 KiB; no provider was launched",
        ));
    }
    Ok(prompt)
}
