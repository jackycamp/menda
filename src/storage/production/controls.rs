//! Approval and cancellation are transactions over one stopped owner and one explicit snapshot.
use super::{fault, owner, persist, release};
use crate::core::execution::Phase as ExecutionPhase;
use crate::core::models::TodoStatus;
use crate::ipc::{Fault, ResponseBody};
use rusqlite::Transaction;
fn task(transaction: &Transaction<'_>, id: &str, revision: i64) -> Result<crate::ipc::Todo, Fault> {
    let task = super::super::todo(transaction, id)?;
    if task.revision != revision {
        return Err(Fault::new(
            "stale_revision",
            "Task changed; inspect the latest revision",
        ));
    }
    if task.production.is_none() {
        return Err(fault("Task has no authorized native workflow"));
    }
    Ok(task)
}
pub(in super::super) fn approve(
    transaction: &Transaction<'_>,
    database: &str,
    id: &str,
    revision: i64,
    snapshot_id: &str,
) -> Result<ResponseBody, Fault> {
    let mut task = task(transaction, id, revision)?;
    let production = task
        .production
        .as_ref()
        .ok_or_else(|| fault("Native workflow missing"))?;
    if task.status != TodoStatus::NeedsReview
        || production.pending_snapshot.as_deref() != Some(snapshot_id)
        || production.cancellation_requested
    {
        return Err(Fault::new(
            "stale_snapshot",
            "This snapshot is not awaiting approval",
        ));
    }
    let active: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM executions WHERE workstream_id=?1 AND active=1)",
        [id],
        |r| r.get(0),
    )?;
    if active {
        return Err(fault(
            "Invocation termination is uncertain; approval cannot release ownership",
        ));
    }
    let snapshot = super::super::snapshots::load(transaction, id, snapshot_id)?;
    let valid = (|| -> Result<(), Fault> {
        owner(transaction, &task)?;
        crate::snapshots::verify(&snapshot).map_err(fault)?;
        let checkout = task
            .checkout
            .as_ref()
            .ok_or_else(|| fault("Checkout missing"))?;
        let current =
            crate::snapshots::capture(&checkout.workspace.path, &checkout.starting_commit)
                .map_err(fault)?;
        if current.source.fingerprint != snapshot.source.fingerprint {
            return Err(fault(
                "Source changed since review; a fresh review is required",
            ));
        }
        Ok(())
    })();
    super::super::snapshots::decision(transaction, id, snapshot_id, valid.is_ok())?;
    task.production
        .as_mut()
        .ok_or_else(|| fault("Native state missing"))?
        .pending_snapshot = None;
    match valid {
        Ok(()) => {
            task.workflow
                .as_mut()
                .ok_or_else(|| fault("Workflow missing"))?
                .approve(snapshot_id)
                .map_err(fault)?;
            task.production
                .as_mut()
                .ok_or_else(|| fault("Native state missing"))?
                .approved_snapshot = Some(snapshot_id.into());
            release(transaction, &task)?;
            task.status = TodoStatus::Completed;
            persist(transaction, database, task, "SnapshotApproved")
        }
        Err(error) => {
            task.workflow
                .as_mut()
                .ok_or_else(|| fault("Workflow missing"))?
                .block(error.message);
            task.status = TodoStatus::Blocked;
            persist(transaction, database, task, "SnapshotInvalidated")
        }
    }
}
pub(in super::super) fn cancel(
    transaction: &Transaction<'_>,
    database: &str,
    id: &str,
    revision: i64,
) -> Result<ResponseBody, Fault> {
    let mut task = task(transaction, id, revision)?;
    if matches!(task.status, TodoStatus::Completed | TodoStatus::Cancelled) {
        return Err(fault("This task is final"));
    }
    task.production
        .as_mut()
        .ok_or_else(|| fault("Native state missing"))?
        .cancellation_requested = true;
    let pending = task
        .production
        .as_mut()
        .ok_or_else(|| fault("Native state missing"))?
        .pending_snapshot
        .take();
    if let Some(snapshot) = pending {
        super::super::snapshots::decision(transaction, id, &snapshot, false)?;
    }
    let active: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM executions WHERE workstream_id=?1 AND active=1)",
        [id],
        |r| r.get(0),
    )?;
    if active {
        let execution = task
            .execution
            .as_mut()
            .ok_or_else(|| fault("Active invocation metadata missing"))?;
        execution.cancellation_requested = true;
        if matches!(
            execution.phase,
            ExecutionPhase::Interrupted { .. } | ExecutionPhase::Finished { stopped: false, .. }
        ) {
            task.status = TodoStatus::Blocked;
            task.workflow
                .as_mut()
                .ok_or_else(|| fault("Workflow missing"))?
                .block("Cancellation retained; process termination is uncertain".into());
        } else {
            execution.phase = ExecutionPhase::Cancelling;
            task.status = TodoStatus::Cancelling;
        }
        super::update_execution(transaction, execution)?;
    } else {
        release(transaction, &task)?;
        task.status = TodoStatus::Cancelled;
        task.workflow
            .as_mut()
            .ok_or_else(|| fault("Workflow missing"))?
            .block("Task cancelled".into());
    }
    persist(transaction, database, task, "NativeCancellationRequested")
}
pub(in super::super) fn feedback(
    transaction: &Transaction<'_>,
    database: &str,
    id: &str,
    revision: i64,
    feedback: String,
) -> Result<ResponseBody, Fault> {
    let mut task = task(transaction, id, revision)?;
    let pending = task
        .production
        .as_ref()
        .and_then(|p| p.pending_snapshot.clone())
        .ok_or_else(|| fault("No pending review"))?;
    task.workflow
        .as_mut()
        .ok_or_else(|| fault("Workflow missing"))?
        .request_changes(feedback)
        .map_err(fault)?;
    super::super::snapshots::decision(transaction, id, &pending, false)?;
    task.production
        .as_mut()
        .ok_or_else(|| fault("Native state missing"))?
        .pending_snapshot = None;
    task.status = TodoStatus::Queued;
    persist(transaction, database, task, "NativeChangesRequested")
}
