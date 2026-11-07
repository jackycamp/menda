//! Normal authorized workflows reuse the canonical runner and retain checkout ownership through review.
mod controls;
pub(super) use controls::{approve, cancel, feedback};
mod execution;
pub(super) mod prompt;
use super::{Store, read_project, record_change, timestamp, todo};
use crate::core::execution::Execution;
use crate::core::models::TodoStatus;
use crate::core::production::Production;
use crate::core::settings::{Planned, Provider};
use crate::core::workflow::{Phase, Step, Workflow};
use crate::ipc::{Change, Fault, ResponseBody, Todo};
use rusqlite::{Connection, Transaction, params};
use std::path::Path;
fn fault(reason: impl Into<String>) -> Fault {
    Fault::new("production", reason)
}
pub(super) fn preflight(effective: &Planned, directory: &Path) -> Result<(), Fault> {
    if !effective.unattended_default && !effective.unattended_opt_in {
        return Err(Fault::new(
            "consent_required",
            "Authorize the configured agents before Start",
        ));
    }
    for role in [
        &effective.lead,
        &effective.implementation,
        &effective.review,
    ] {
        if role.provider != Provider::Codex {
            return Err(Fault::new(
                "provider_unavailable",
                "This workflow requires Codex for Lead, implementation and review",
            ));
        }
        crate::adapters::codex::capability(&role.agent, directory).map_err(fault)?;
    }
    Ok(())
}
pub(super) fn begin(
    transaction: &Transaction<'_>,
    root: &Path,
    task: &mut Todo,
) -> Result<(), Fault> {
    let checkout = task
        .checkout
        .as_ref()
        .ok_or_else(|| fault("Prepared checkout missing"))?;
    if root
        .canonicalize()
        .map_err(|e| fault(e.to_string()))?
        .starts_with(&checkout.workspace.path)
    {
        return Err(fault(
            "Application storage must be outside the project checkout",
        ));
    }
    let captured = crate::snapshots::capture(&checkout.workspace.path, &checkout.starting_commit)
        .map_err(fault)?;
    let initial = crate::snapshots::retain(root, &task.id, None, &captured).map_err(fault)?;
    super::snapshots::record(transaction, &initial, "initial")?;
    let mut workflow = Workflow::new_production(checkout.effective.clone());
    workflow.started_at = timestamp()?;
    task.workflow = Some(workflow);
    task.production = Some(Production {
        initial_snapshot: initial.id,
        expected_fingerprint: Some(captured.source.fingerprint),
        pending_snapshot: None,
        approved_snapshot: None,
        review_snapshot: None,
        review_fingerprint: None,
        cancellation_requested: false,
        sessions: vec![],
    });
    task.status = TodoStatus::Queued;
    Ok(())
}
fn owner(connection: &Connection, task: &Todo) -> Result<(), Fault> {
    let checkout = task
        .checkout
        .as_ref()
        .ok_or_else(|| fault("Checkout ownership missing"))?;
    let token: Option<String> = connection
        .query_row(
            "SELECT token FROM workspace_reservations WHERE workstream_id=?1",
            [&task.id],
            |r| r.get(0),
        )
        .optional()?;
    if token.as_deref() != Some(&checkout.token)
        || checkout.owner != task.id
        || checkout.preparation_completed_at.is_none()
    {
        return Err(fault("Task does not own a completed checkout preparation"));
    }
    let observed = crate::checkout::inspect(
        checkout
            .workspace
            .path
            .to_str()
            .ok_or_else(|| fault("Checkout path is not UTF-8"))?,
    )?;
    if observed.workspace != checkout.workspace
        || observed.git_directory != checkout.git_directory
        || observed.repository != checkout.repository
        || observed.branch != checkout.branch
    {
        return Err(fault(
            "Checkout branch or native directory ownership changed",
        ));
    }
    Ok(())
}
use rusqlite::OptionalExtension;
fn release(transaction: &Transaction<'_>, task: &Todo) -> Result<(), Fault> {
    let checkout = task
        .checkout
        .as_ref()
        .ok_or_else(|| fault("Checkout missing"))?;
    let changed = transaction.execute(
        "DELETE FROM workspace_reservations WHERE workstream_id=?1 AND token=?2",
        params![task.id, checkout.token],
    )?;
    if changed != 1 {
        return Err(fault(
            "Reservation differs; no other owner's reservation was released",
        ));
    }
    Ok(())
}
fn persist(
    transaction: &Transaction<'_>,
    database: &str,
    mut task: Todo,
    kind: &str,
) -> Result<ResponseBody, Fault> {
    task.revision += 1;
    task.updated_at = timestamp()?;
    transaction.execute("UPDATE todos SET status=?1,revision=?2,updated_at=?3,workflow=?4,production=?5 WHERE id=?6",params![serde_json::to_value(task.status)?.as_str(),task.revision,task.updated_at,serde_json::to_string(&task.workflow)?,serde_json::to_string(&task.production)?,task.id])?;
    let project = transaction.query_row(
        "SELECT id,name,repo_path,created_at,registration FROM projects WHERE id=?1",
        [&task.project_id],
        read_project,
    )?;
    record_change(
        transaction,
        database,
        kind,
        Change {
            project,
            todo: task,
        },
        timestamp()?,
    )
}
fn update_execution(transaction: &Transaction<'_>, execution: &Execution) -> Result<(), Fault> {
    transaction.execute(
        "UPDATE executions SET record=?1,active=?2 WHERE id=?3",
        params![
            serde_json::to_string(execution)?,
            !matches!(
                execution.phase,
                crate::core::execution::Phase::Finished { stopped: true, .. }
            ),
            execution.id
        ],
    )?;
    Ok(())
}
pub(super) fn validate_launch(connection: &Connection, execution: &Execution) -> Result<(), Fault> {
    let task = todo(connection, &execution.workstream_id)?;
    owner(connection, &task)?;
    let crate::core::provider::ResultContract::Codex(contract) = &execution.contract else {
        return Err(fault("Native contract missing"));
    };
    let checkout = task
        .checkout
        .as_ref()
        .ok_or_else(|| fault("Checkout missing"))?;
    if execution.spec.directory != checkout.workspace.path {
        return Err(fault("Invocation directory differs from owned checkout"));
    }
    let current = crate::snapshots::capture(&checkout.workspace.path, &checkout.starting_commit)
        .map_err(fault)?;
    if contract.source_fingerprint.as_ref() != Some(&current.source.fingerprint) {
        return Err(fault(
            "Source changed after invocation intent; no process was launched",
        ));
    }
    Ok(())
}
impl Store {
    pub(super) fn prepare_next_production(
        &mut self,
    ) -> Result<crate::core::execution::Dispatch, Fault> {
        if self.mode != crate::core::models::ExecutionMode::Preparation {
            return Ok(crate::core::execution::Dispatch::Idle);
        }
        let transaction = self.connection.transaction()?;
        let busy: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM executions WHERE active=1)",
            [],
            |r| r.get(0),
        )?;
        if busy {
            return Ok(crate::core::execution::Dispatch::Idle);
        }
        let id:Option<String>=transaction.query_row("SELECT id FROM todos WHERE deleted_at IS NULL AND status='queued' AND json_type(production)='object' AND json_extract(workflow,'$.phase.state')='queued' ORDER BY created_at,rowid LIMIT 1",[],|r|r.get(0)).optional()?;
        let Some(id) = id else {
            return Ok(crate::core::execution::Dispatch::Idle);
        };
        let mut task = todo(&transaction, &id)?;
        let execution = execution::prepare(&transaction, &self.root, &mut task);
        match execution {
            Ok(execution) => {
                persist(
                    &transaction,
                    &self.database_id,
                    task,
                    "NativeInvocationIntended",
                )?;
                transaction.commit()?;
                Ok(crate::core::execution::Dispatch::Launch(Box::new(
                    execution,
                )))
            }
            Err(error) => {
                task.workflow
                    .as_mut()
                    .ok_or_else(|| fault("Workflow missing"))?
                    .block(error.message);
                task.status = TodoStatus::Blocked;
                persist(
                    &transaction,
                    &self.database_id,
                    task,
                    "NativeDispatchBlocked",
                )?;
                transaction.commit()?;
                Ok(crate::core::execution::Dispatch::Changed)
            }
        }
    }
    pub(super) fn native_update(
        &mut self,
        mut execution: Execution,
        update: crate::core::execution::Update,
    ) -> Result<Option<Execution>, Fault> {
        use crate::core::execution::{Phase as ExecutionPhase, Update};
        if matches!(update, Update::Inspect) {
            return Ok(Some(execution));
        }
        if matches!(execution.phase, ExecutionPhase::Finished { .. }) {
            return Ok(Some(execution));
        }
        let transaction = self.connection.transaction()?;
        let mut task = todo(&transaction, &execution.workstream_id)?;
        let kind = match update {
            Update::Started(process) => {
                execution.process = Some(process);
                execution.phase = if execution.cancellation_requested {
                    ExecutionPhase::Cancelling
                } else {
                    ExecutionPhase::Running
                };
                task.status = if execution.cancellation_requested {
                    TodoStatus::Cancelling
                } else {
                    TodoStatus::Running
                };
                "NativeInvocationStarted"
            }
            Update::Finished {
                success,
                stopped,
                reason,
                exit_code,
            } => {
                execution.phase = ExecutionPhase::Finished {
                    success: success && !execution.cancellation_requested,
                    stopped,
                    reason,
                    exit_code,
                };
                execution.finished_at = Some(timestamp()?);
                update_execution(&transaction, &execution)?;
                execution::finish(&transaction, &self.root, &mut task, &mut execution)?;
                "NativeInvocationFinished"
            }
            Update::Inspect => unreachable!("inspection returned before transaction"),
        };
        update_execution(&transaction, &execution)?;
        task.execution = Some(execution.clone());
        persist(&transaction, &self.database_id, task, kind)?;
        transaction.commit()?;
        Ok(Some(execution))
    }
    pub(super) fn interrupt_production(&mut self) -> Result<(), Fault> {
        let ids = {
            let mut statement=self.connection.prepare("SELECT id FROM todos WHERE deleted_at IS NULL AND json_type(production)='object' AND status NOT IN ('completed','cancelled')")?;
            statement
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for id in ids {
            let mut task = todo(&self.connection, &id)?;
            let active: bool = self.connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM executions WHERE workstream_id=?1 AND active=1)",
                [&id],
                |r| r.get(0),
            )?;
            let workflow = task
                .workflow
                .as_mut()
                .ok_or_else(|| fault("Native workflow missing"))?;
            if matches!(workflow.phase, Phase::Queued { .. } | Phase::Running { .. }) || active {
                workflow.block("Execution interrupted; manual intervention required. No replacement was launched.".into());
                task.status = TodoStatus::Blocked;
                let transaction = self.connection.transaction()?;
                persist(
                    &transaction,
                    &self.database_id,
                    task,
                    "NativeWorkflowInterrupted",
                )?;
                transaction.commit()?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
