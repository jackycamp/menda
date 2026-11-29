//! Normal Start uses the selected checkout; New branch intent precedes its only Git mutation.
use super::{Store, cursor, read_project, record_change, timestamp, todo};
use crate::core::checkout::{Checkout, Choice, State};
use crate::core::models::TodoStatus;
use crate::core::settings::WorkspaceMode;
use crate::ipc::{Change, Fault, Operation, Request, ResponseBody, Todo};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use uuid::Uuid;
fn conflict() -> Fault {
    Fault::new(
        "request_id_conflict",
        "request_id belongs to a different operation",
    )
}
fn cached(
    transaction: &Transaction<'_>,
    database: &str,
    request: &Request,
    operation: &str,
) -> Result<Option<ResponseBody>, Fault> {
    if let Some((saved, response)) = transaction
        .query_row(
            "SELECT operation,response FROM requests WHERE request_id=?1",
            [&request.request_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    {
        if saved != operation {
            return Err(conflict());
        }
        return Ok(Some(serde_json::from_str(&response)?));
    }
    if let Some((saved, id)) = transaction
        .query_row(
            "SELECT operation,workstream_id FROM provisioning_requests WHERE request_id=?1",
            [&request.request_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    {
        if saved != operation {
            return Err(conflict());
        }
        let response = current(transaction, database, &id)?;
        cache(transaction, request, operation, &response)?;
        return Ok(Some(response));
    }
    Ok(None)
}
fn cache(
    transaction: &Transaction<'_>,
    request: &Request,
    operation: &str,
    response: &ResponseBody,
) -> Result<(), Fault> {
    transaction.execute(
        "INSERT INTO requests(request_id,operation,response) VALUES(?1,?2,?3)",
        params![
            request.request_id,
            operation,
            serde_json::to_string(response)?
        ],
    )?;
    Ok(())
}
fn current(transaction: &Transaction<'_>, database: &str, id: &str) -> Result<ResponseBody, Fault> {
    let task = todo(transaction, id)?;
    let project = transaction.query_row(
        "SELECT id,name,repo_path,created_at,registration FROM projects WHERE id=?1",
        [&task.project_id],
        read_project,
    )?;
    Ok(ResponseBody::Mutation {
        change: Box::new(Change {
            project,
            todo: task,
        }),
        cursor: cursor(transaction, database)?,
    })
}
fn persist(
    transaction: &Transaction<'_>,
    database: &str,
    mut task: Todo,
    kind: &str,
) -> Result<ResponseBody, Fault> {
    task.revision += 1;
    task.updated_at = timestamp()?;
    transaction.execute(
        "UPDATE todos SET status=?1,revision=?2,updated_at=?3,checkout=?4,planned=?5,workflow=?7,production=?8 WHERE id=?6",
        params![
            serde_json::to_value(task.status)?.as_str(),
            task.revision,
            task.updated_at,
            serde_json::to_string(&task.checkout)?,
            serde_json::to_string(&task.planned)?,
            task.id,
            serde_json::to_string(&task.workflow)?,serde_json::to_string(&task.exec)?
        ],
    )?;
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
impl Store {
    pub(super) fn start_checkout(&mut self, request: &Request) -> Result<ResponseBody, Fault> {
        self.start_checkout_mode(request, true)
    }
    #[cfg(test)]
    pub(super) fn preparation_request(&mut self, request: &Request) -> Result<ResponseBody, Fault> {
        if matches!(request.operation, Operation::Start { .. }) {
            self.start_checkout_mode(request, false)
        } else {
            self.handle(request)
        }
    }
    fn start_checkout_mode(
        &mut self,
        request: &Request,
        execute: bool,
    ) -> Result<ResponseBody, Fault> {
        let operation = serde_json::to_string(&request.operation)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(response) = cached(&transaction, &self.database_id, request, &operation)? {
            transaction.commit()?;
            return Ok(response);
        }
        let Operation::Start {
            id,
            expected_revision,
            scenario,
            choice,
            consent,
        } = &request.operation
        else {
            return Err(Fault::new(
                "internal_error",
                "normal Start operation required",
            ));
        };
        if *scenario != crate::core::workflow::Scenario::Happy {
            return Err(Fault::new(
                "execution_disabled",
                "simulation scenarios require explicit simulation mode",
            ));
        }
        if matches!(choice, Choice::Worktree) {
            return Err(Fault::new(
                "worktree_unavailable",
                "Worktree is Coming soon; choose Current branch or New branch",
            ));
        }
        let mut task = todo(&transaction, id)?;
        if task.status != TodoStatus::Todo
            || task.checkout.is_some()
            || task.managed.is_some()
            || task.workflow.is_some()
            || task.execution.is_some()
        {
            return Err(Fault::new(
                "invalid_state",
                "task already started; its checkout reservation is retained",
            ));
        }
        if task.revision != *expected_revision {
            return Err(Fault::new(
                "stale_revision",
                "task changed; inspect the latest revision before Start",
            ));
        }
        task.validate_supervised_start()
            .map_err(|message| Fault::new("validation", message))?;
        let project = transaction.query_row(
            "SELECT id,name,repo_path,created_at,registration FROM projects WHERE id=?1",
            [&task.project_id],
            read_project,
        )?;
        let observed = crate::checkout::inspect(&project.repo_path)?;
        super::reservations::reject_retained_lock(&transaction, &observed.git_directory)?;
        let branch = crate::checkout::validate_choice(&observed, choice)?;
        let mut effective = self.config.planned(&project.repo_path, Some("current"))?;
        effective.workspace_mode = WorkspaceMode::Existing;
        effective.base_branch = observed.branch.clone();
        effective.base_branch_issue = None;
        effective.unattended_opt_in = *consent;
        if execute {
            effective.max_concurrent_agents = 1;
            effective.max_process_retries = 0;
            super::exec::preflight(&effective, &observed.workspace.path)?;
        }
        let token = Uuid::new_v4().to_string();
        // Canonical path and both native identities prevent aliases from obtaining another owner.
        transaction.execute("INSERT INTO workspace_reservations(workstream_id,repository,branch,path,token,workspace_identity,git_directory_identity) VALUES(?1,?2,?3,?4,?5,?6,?7)",params![id,serde_json::to_string(&observed.repository)?,branch,observed.workspace.path.to_string_lossy(),token,super::reservations::native_key(&observed.workspace),super::reservations::native_key(&observed.git_directory)])
            .map_err(|error|Fault::new("workspace_conflict",format!("another task owns this checkout or branch: {error}")))?;
        let initial = crate::checkout::capture(&observed.workspace.path)?;
        let baseline = crate::checkout::retain(&self.root, id, &token, &initial)?;
        let ready = choice.is_current();
        let checkout = Checkout {
            owner: id.clone(),
            token,
            repository: observed.repository,
            workspace: observed.workspace,
            git_directory: observed.git_directory,
            original_branch: observed.branch,
            branch,
            starting_commit: observed.commit,
            choice: choice.clone(),
            effective: effective.clone(),
            baseline,
            state: if ready { State::Ready } else { State::Intent },
            preparation_completed_at: if ready { Some(timestamp()?) } else { None },
        };
        if ready {
            crate::checkout::reconcile(&checkout)?;
            if crate::checkout::capture(&checkout.workspace.path)? != initial {
                return Err(Fault::new(
                    "checkout_changed",
                    "checkout changed while capturing initial evidence; Start did not mutate Git",
                ));
            }
        }
        task.checkout = Some(checkout.clone());
        task.planned = Some(effective);
        task.status = TodoStatus::Blocked;
        if ready {
            if execute {
                super::exec::begin(&transaction, &self.root, &mut task)?;
            }
            let response = persist(&transaction, &self.database_id, task, "CheckoutPrepared")?;
            cache(&transaction, request, &operation, &response)?;
            transaction.commit()?;
            return Ok(response);
        }
        persist(
            &transaction,
            &self.database_id,
            task,
            "CheckoutPreparationIntended",
        )?;
        transaction.execute("INSERT INTO provisioning_requests(request_id,operation,workstream_id) VALUES(?1,?2,?3)",params![request.request_id,operation,id])?;
        transaction.commit()?;
        let result = crate::checkout::switch(&checkout, &initial);
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut task = todo(&transaction, id)?;
        let checkout = task
            .checkout
            .as_mut()
            .ok_or_else(|| Fault::new("checkout", "checkout preparation intent missing"))?;
        match result {
            Ok(()) => {
                checkout.state = State::Ready;
                checkout.preparation_completed_at = Some(timestamp()?);
            }
            Err(error) => {
                checkout.state = State::Blocked {
                    reason: format!(
                        "New branch preparation blocked: {}. Intent and ownership retained; no automatic retry.",
                        error.message
                    ),
                }
            }
        }
        let prepared = execute
            && task
                .checkout
                .as_ref()
                .is_some_and(|c| matches!(c.state, State::Ready));
        if prepared
            && let Err(error) = super::exec::begin(&transaction, &self.root, &mut task)
            && let Some(checkout) = task.checkout.as_mut()
        {
            checkout.state = State::Blocked {
                reason: error.message,
            };
        }
        let response = persist(
            &transaction,
            &self.database_id,
            task,
            "CheckoutPreparationFinished",
        )?;
        cache(&transaction, request, &operation, &response)?;
        transaction.commit()?;
        Ok(response)
    }
    pub(super) fn reconcile_checkouts(&mut self) -> Result<(), Fault> {
        let ids = {
            let mut statement=self.connection.prepare("SELECT id FROM todos WHERE checkout IS NOT NULL AND deleted_at IS NULL AND status NOT IN ('cancelled','completed') AND (production IS NULL OR production='null')")?;
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for id in ids {
            let mut task = todo(&self.connection, &id)?;
            let checkout = task
                .checkout
                .as_mut()
                .ok_or_else(|| Fault::new("checkout", "checkout record missing"))?;
            let previous = checkout.state.clone();
            checkout.state = if checkout.preparation_completed_at.is_none() {
                State::Blocked{reason:"Interrupted New branch intent has no committed completion proof; manual intervention required. Matching branch names do not establish ownership. No branch was adopted, switched or retried.".into()}
            } else {
                match crate::checkout::reconcile(checkout) {
                    Ok(()) => State::Ready,
                    Err(error) => State::Blocked {
                        reason: format!(
                            "Checkout reconciliation blocked: {}. Original changes and ownership retained.",
                            error.message
                        ),
                    },
                }
            };
            if previous != checkout.state {
                let transaction = self.connection.transaction()?;
                persist(&transaction, &self.database_id, task, "CheckoutReconciled")?;
                transaction.commit()?;
            }
        }
        Ok(())
    }
}
pub(super) fn cancel(
    transaction: &Transaction<'_>,
    database: &str,
    id: &str,
    revision: i64,
) -> Result<ResponseBody, Fault> {
    let mut task = todo(transaction, id)?;
    if task.revision != revision {
        return Err(Fault::new(
            "stale_revision",
            "task changed; inspect the latest revision before Cancel",
        ));
    }
    if task.status == TodoStatus::Cancelled {
        return Err(Fault::new(
            "invalid_state",
            "checkout task is already cancelled",
        ));
    }
    let checkout = task.checkout.as_ref().ok_or_else(|| {
        Fault::new(
            "execution_disabled",
            "normal Cancel applies only to a prepared checkout",
        )
    })?;
    let launched:bool=transaction.query_row("SELECT EXISTS(SELECT 1 FROM executions WHERE workstream_id=?1) OR EXISTS(SELECT 1 FROM attempts WHERE workstream_id=?1)",[id],|row|row.get(0))?;
    if checkout.owner != task.id
        || checkout.preparation_completed_at.is_none()
        || launched
        || task.execution.is_some()
        || task.workflow.is_some()
    {
        return Err(Fault::new(
            "checkout_uncertain",
            "preparation completion is unproven or execution history exists; ownership must remain reserved",
        ));
    }
    transaction.execute(
        "DELETE FROM workspace_reservations WHERE workstream_id=?1",
        [id],
    )?;
    task.status = TodoStatus::Cancelled;
    persist(transaction, database, task, "CheckoutCancelled")
}
