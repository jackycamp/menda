//! Commit intent before Git effects, retain reservations, and reconcile without relaunching.
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use uuid::Uuid;

use super::{Store, cursor, read_project, record_change, timestamp, todo};
use crate::core::models::TodoStatus;
use crate::core::settings::WorkspaceMode;
use crate::core::workspace::{Managed, State};
use crate::ipc::{Change, Fault, Operation, Request, ResponseBody, Todo};

impl Store {
    pub(super) fn start_managed(&mut self, request: &Request) -> Result<ResponseBody, Fault> {
        let operation = serde_json::to_string(&request.operation)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some((saved, response)) = transaction
            .query_row(
                "SELECT operation,response FROM requests WHERE request_id=?1",
                [&request.request_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
        {
            same_operation(&saved, &operation)?;
            return Ok(serde_json::from_str(&response)?);
        }
        if let Some((saved, id)) = transaction
            .query_row(
                "SELECT operation,workstream_id FROM provisioning_requests WHERE request_id=?1",
                [&request.request_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
        {
            same_operation(&saved, &operation)?;
            // A durable receipt fences the uncertain operation. Replays never execute Git.
            let response = current(&transaction, &self.database_id, todo(&transaction, &id)?)?;
            cache(&transaction, request, &operation, &response)?;
            transaction.commit()?;
            return Ok(response);
        }
        let (id, expected_revision, fixture) = match &request.operation {
            Operation::Start {
                id,
                expected_revision,
                scenario,
                ..
            } if self.mode == crate::core::models::ExecutionMode::Preparation
                && *scenario == crate::core::workflow::Scenario::Happy =>
            {
                (id, expected_revision, None)
            }
            Operation::StartFixture {
                id,
                expected_revision,
                scenario,
                ..
            } if self.mode == crate::core::models::ExecutionMode::FixtureExecution => {
                (id, expected_revision, Some(*scenario))
            }
            _ => {
                return Err(Fault::new(
                    "execution_disabled",
                    "select the matching explicit mode and Start operation",
                ));
            }
        };
        if fixture.is_some() {
            let busy: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM executions WHERE active=1)",
                [],
                |r| r.get(0),
            )?;
            if busy {
                return Err(Fault::new(
                    "capacity",
                    "one fixture invocation is already active or uncertain",
                ));
            }
        }
        let mut task = todo(&transaction, id)?;
        if task.status != TodoStatus::Todo
            || task.managed.is_some()
            || task.checkout.is_some()
            || task.workflow.is_some()
        {
            return Err(Fault::new(
                "invalid_state",
                "task already started; its workspace reservation is retained",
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
        let mut effective = self.config.planned(
            &project.repo_path,
            task.planned.as_ref().map(|p| p.base_branch_choice.as_str()),
        )?;
        if fixture.is_some() {
            effective.workspace_mode = WorkspaceMode::Worktree;
        }
        if effective.workspace_mode != WorkspaceMode::Worktree {
            return Err(Fault::new(
                "workspace_mode",
                "existing-workspace execution is not implemented; select managed worktrees",
            ));
        }
        if let Some(issue) = &effective.base_branch_issue {
            return Err(Fault::new("base_branch", issue));
        }
        let source = std::path::PathBuf::from(&project.repo_path);
        let repository = crate::worktrees::repository(&source)?;
        let base_commit = crate::worktrees::commit(&source, &effective.base_branch)?;
        let path = crate::worktrees::destination(
            &effective.worktree_directory,
            &task.project_id,
            id,
            &source,
        )?;
        let managed = Managed {
            owner: id.clone(),
            token: Uuid::new_v4().to_string(),
            repository,
            source,
            base_branch: effective.base_branch.clone(),
            base_commit,
            branch: format!("menda/{id}"),
            path,
            effective,
            state: State::Intent,
            owned: None,
        };
        transaction.execute("INSERT INTO workspace_reservations(workstream_id,repository,branch,path,token) VALUES(?1,?2,?3,?4,?5)", params![id,serde_json::to_string(&managed.repository)?,managed.branch,managed.path.to_string_lossy(),managed.token])
            .map_err(|error| Fault::new("workspace_conflict", format!("workspace or branch is reserved: {error}")))?;
        task.managed = Some(managed.clone());
        task.planned = Some(managed.effective.clone());
        persist(
            &transaction,
            &self.database_id,
            task,
            "WorkspaceProvisioningIntended",
        )?;
        transaction.execute("INSERT INTO provisioning_requests(request_id,operation,workstream_id) VALUES(?1,?2,?3)",params![request.request_id,operation,id])?;
        transaction.commit()?;
        // Intent, pinned settings, and ownership are durable before the first Git write.
        let result = crate::worktrees::provision(&managed);
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut task = todo(&transaction, id)?;
        let workspace = task
            .managed
            .as_mut()
            .ok_or_else(|| Fault::new("workspace", "provisioning intent missing"))?;
        match result {
            Ok(owned) => {
                workspace.owned = Some(owned);
                workspace.state = State::Ready;
            }
            Err(error) => {
                workspace.state = State::Blocked {
                    reason: format!(
                        "Provisioning blocked: {}. Resources and ownership are retained; no automatic retry.",
                        error.message
                    ),
                }
            }
        }
        if matches!(task.managed.as_ref().map(|m| &m.state), Some(State::Ready))
            && let Some(scenario) = fixture
        {
            super::execution::prepare(&transaction, &mut task, &self.root, scenario)?;
        }
        let kind = if task.execution.is_some() {
            "ExecutionLaunchIntended"
        } else {
            "WorkspaceProvisioningFinished"
        };
        let response = persist(&transaction, &self.database_id, task, kind)?;
        cache(&transaction, request, &operation, &response)?;
        transaction.commit()?;
        Ok(response)
    }

    pub(super) fn reconcile_managed(&mut self) -> Result<(), Fault> {
        let ids = {
            let mut statement = self
                .connection
                .prepare("SELECT id FROM tasks WHERE managed IS NOT NULL AND deleted_at IS NULL")?;
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for id in ids {
            let mut task = todo(&self.connection, &id)?;
            let managed = task
                .managed
                .as_mut()
                .ok_or_else(|| Fault::new("workspace", "managed record missing"))?;
            let previous = managed.clone();
            match crate::worktrees::reconcile(managed) {
                Ok(owned) => {
                    managed.owned = Some(owned);
                    managed.state = State::Ready;
                }
                Err(error) => {
                    managed.state = State::Blocked {
                        reason: format!(
                            "Workspace reconciliation blocked: {}. Ownership retained; manual intervention required.",
                            error.message
                        ),
                    }
                }
            }
            if *managed != previous {
                let transaction = self
                    .connection
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                persist(&transaction, &self.database_id, task, "WorkspaceReconciled")?;
                transaction.commit()?;
            }
        }
        Ok(())
    }
}

fn same_operation(saved: &str, operation: &str) -> Result<(), Fault> {
    if saved != operation {
        return Err(Fault::new(
            "request_id_conflict",
            "request_id already used for a different mutation",
        ));
    }
    Ok(())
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
fn current(
    transaction: &Transaction<'_>,
    database: &str,
    todo: Todo,
) -> Result<ResponseBody, Fault> {
    let project = transaction.query_row(
        "SELECT id,name,repo_path,created_at,registration FROM projects WHERE id=?1",
        [&todo.project_id],
        read_project,
    )?;
    Ok(ResponseBody::Mutation {
        change: Box::new(Change { project, todo }),
        cursor: cursor(transaction, database)?,
    })
}
fn persist(
    transaction: &Transaction<'_>,
    database: &str,
    mut task: Todo,
    kind: &str,
) -> Result<ResponseBody, Fault> {
    if task.execution.is_none() && task.status != TodoStatus::Cancelled {
        task.status = TodoStatus::Blocked;
    }
    if let Some(managed) = &task.managed {
        super::reservations::retain_managed(transaction, &task.id, managed)?;
    }
    task.revision += 1;
    task.updated_at = timestamp()?;
    transaction.execute(
        "UPDATE tasks SET status=?6,revision=?1,updated_at=?2,managed=?3,planned=?4 WHERE id=?5",
        params![
            task.revision,
            task.updated_at,
            serde_json::to_string(&task.managed)?,
            serde_json::to_string(&task.planned)?,
            task.id,
            serde_json::to_value(task.status)?.as_str()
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
