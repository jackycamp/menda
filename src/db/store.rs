//! Owns the SQLite connection and the transaction for each request.

use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::Serialize;
use uuid::Uuid;

use crate::ipc::protocol::MAX_RESPONSE;
use crate::ipc::{Fault, Operation, Request, ResponseBody, TaskDraft};

use super::feed::{cursor, events, snapshot};
use super::tasks::{
    create, deletion, outputs, plans, project, projects, reports, titles, todo, todos, update,
};
use super::{layout, migrations, sessions};

pub(super) struct Store {
    config: crate::config::Config,
    connection: Connection,
    database_id: String,
    root: PathBuf,
}

impl Store {
    pub(super) fn open(path: &Path) -> Result<Self> {
        drop(crate::paths::private_file(path)?);
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        migrations::apply(&mut connection)?;
        let config =
            crate::config::Config::load_or_create(path.parent().unwrap_or(Path::new(".")))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        let database_id = connection.query_row(
            "SELECT value FROM metadata WHERE key='database_id'",
            [],
            |row| row.get(0),
        )?;
        let mut store = Self {
            config,
            connection,
            database_id,
            root: path.parent().unwrap_or(Path::new(".")).into(),
        };
        sessions::fence_historical(&mut store.connection, &store.database_id)
            .map_err(|f| anyhow::anyhow!("{}", f.message))?;
        store
            .reconcile_interactive()
            .map_err(|e| anyhow::anyhow!("{}", e.message))?;
        deletion::sweep_purged(&store.connection, &store.root);
        Ok(store)
    }

    pub(super) fn reconcile_interactive(&mut self) -> Result<bool, Fault> {
        let transaction = self.connection.transaction()?;
        let changed = sessions::interactive::reconcile(&transaction, &self.database_id)?;
        transaction.commit()?;
        Ok(changed)
    }
    pub(super) fn handle(&mut self, request: &Request) -> Result<ResponseBody, Fault> {
        request.validate()?;
        // Reads, snapshots, state changes, durable events, and idempotency records all
        // pass through this single owner. A snapshot's cursor describes its exact rows.
        let transaction =
            self.connection
                .transaction_with_behavior(if request.operation.is_mutation() {
                    TransactionBehavior::Immediate
                } else {
                    TransactionBehavior::Deferred
                })?;
        let operation_json = serde_json::to_string(&request.operation)?;
        let cached = transaction
            .query_row(
                "SELECT operation,response FROM requests WHERE request_id=?1",
                [&request.request_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        if let Some((operation, response)) = cached {
            if operation != operation_json {
                return Err(Fault::new(
                    "request_id_conflict",
                    "request_id was already used for a different mutation",
                ));
            }
            return Ok(serde_json::from_str(&response)?);
        }
        // Restores purged artifacts if this request does not commit.
        let mut purged_artifacts = None;
        let body = match &request.operation {
            Operation::ReportTask {
                execution_id,
                report,
            } => {
                let run = sessions::interactive::registered(&transaction, execution_id)?;
                reports::record(&transaction, &self.database_id, &run, report.clone())?
            }
            Operation::StartInteractive {
                id,
                provider,
                parent_execution_id,
                owner_pid,
            } => sessions::interactive::start(
                &transaction,
                &self.database_id,
                &self.config,
                id,
                *provider,
                parent_execution_id.as_deref(),
                *owner_pid,
            )?,
            Operation::SessionEvent {
                observed_at,
                execution_id,
                state,
                provider_session_id,
            } => sessions::interactive::attention(
                &transaction,
                &self.database_id,
                execution_id,
                *state,
                provider_session_id.as_deref(),
                *observed_at,
            )?,
            Operation::InteractiveStarted { execution_id, pid } => {
                sessions::interactive::started(&transaction, &self.database_id, execution_id, *pid)?
            }
            Operation::InteractiveExited {
                execution_id,
                exit_code,
            } => sessions::interactive::exited(
                &transaction,
                &self.database_id,
                execution_id,
                *exit_code,
            )?,
            Operation::GetLayout => ResponseBody::Placements {
                placements: layout::list(&transaction)?,
            },
            Operation::GetTaskOutputs { id, before } => outputs::page(&transaction, id, *before)?,
            Operation::GetTaskOutput { id, output_id } => {
                outputs::get(&transaction, id, *output_id)?
            }
            Operation::GetTaskPlan { id } => plans::graph(&transaction, id)?,
            Operation::GetTaskWorkflows { id, before } => plans::page(&transaction, id, *before)?,
            Operation::GetExecutions { id, after } => {
                let _ = todo(&transaction, id)?;
                let (executions, next) = sessions::history(&transaction, id, after.as_deref())?;
                ResponseBody::Executions {
                    id: id.clone(),
                    executions,
                    next,
                }
            }
            Operation::GetExecution { id, execution_id } => ResponseBody::Execution {
                execution: Box::new(sessions::owned(&transaction, id, execution_id)?),
            },
            Operation::GetConfig => ResponseBody::Config {
                config: Box::new(self.config.clone()),
                desktop_task_placement: true,
                desktop_task_titles: true,
            },
            Operation::RegisterProject {
                repo_path,
                name,
                hex,
            } => {
                if !Path::new(repo_path).is_absolute() {
                    return Err(Fault::new("validation", "repo_path must be absolute"));
                }
                let now = timestamp()?;
                let project = project(&transaction, repo_path, name.as_deref(), *hex, now)?;
                transaction.execute("INSERT INTO events(id,workstream_id,event_type,timestamp,payload) VALUES(?1,NULL,'ProjectRegistered',?2,?3)",
                    params![Uuid::new_v4().to_string(),now,serde_json::to_string(&crate::ipc::protocol::EventPayload::Project { project:project.clone() })?])?;
                ResponseBody::Project {
                    project: Box::new(project),
                    cursor: cursor(&transaction, &self.database_id)?,
                }
            }
            Operation::CreateTodo { draft } => {
                create(&transaction, &self.database_id, draft, None)?
            }
            Operation::CreateTerritoryTask {
                project_id,
                title,
                objective,
                hex,
            } => {
                let repo_path = transaction
                    .query_row(
                        "SELECT repo_path FROM projects WHERE id=?1",
                        [project_id],
                        |row| row.get(0),
                    )
                    .optional()?
                    .ok_or_else(|| {
                        Fault::new("not_found", "Project territory no longer exists.")
                    })?;
                let draft = TaskDraft {
                    repo_path,
                    title: title.clone(),
                    objective: objective.clone(),
                    acceptance: String::new(),
                    base_branch: None,
                };
                create(
                    &transaction,
                    &self.database_id,
                    &draft,
                    Some((project_id, *hex)),
                )?
            }
            Operation::DeleteTodo {
                id,
                expected_revision,
            } => deletion::delete(&transaction, &self.database_id, id, *expected_revision)?,
            Operation::PurgeTodo {
                id,
                expected_revision,
            } => {
                let (body, artifacts) = deletion::purge(
                    &transaction,
                    &self.database_id,
                    &self.root,
                    id,
                    *expected_revision,
                )?;
                purged_artifacts = artifacts;
                body
            }
            Operation::UpdateTodo {
                id,
                expected_revision,
                draft,
            } => update(
                &transaction,
                &self.database_id,
                id,
                *expected_revision,
                draft,
            )?,
            Operation::RenameTodo {
                id,
                expected_revision,
                title,
            } => titles::rename(
                &transaction,
                &self.database_id,
                id,
                *expected_revision,
                title,
            )?,
            Operation::ListTodos => ResponseBody::Tasks {
                todos: todos(&transaction)?,
            },
            Operation::ListProjects => ResponseBody::Projects {
                projects: projects(&transaction)?,
            },
            Operation::GetTodo { id } => ResponseBody::Task {
                todo: Box::new(todo(&transaction, id)?),
            },
            Operation::Snapshot | Operation::Subscribe { after: None } => {
                snapshot(&transaction, &self.database_id)?
            }
            Operation::Subscribe { after: Some(after) } => {
                let high = cursor(&transaction, &self.database_id)?;
                if after.database_id != high.database_id
                    || after.sequence < 0
                    || after.sequence > high.sequence
                {
                    snapshot(&transaction, &self.database_id)?
                } else {
                    events(&transaction, after, high.sequence)?
                }
            }
            Operation::Ping => {
                return Err(Fault::new(
                    "internal_error",
                    "service operation reached the database",
                ));
            }
        };
        if request.operation.is_mutation() {
            transaction.execute(
                "INSERT INTO requests(request_id,operation,response) VALUES(?1,?2,?3)",
                params![
                    request.request_id,
                    operation_json,
                    serde_json::to_string(&body)?
                ],
            )?;
        }
        transaction.commit()?;
        if let Some(artifacts) = purged_artifacts {
            artifacts.discard();
        }
        Ok(body)
    }
}

// Rejecting a leading '.' keeps task directories apart from `.purged-*` tombstones.
pub(crate) fn task_artifacts(root: &Path, id: &str) -> Result<PathBuf, Fault> {
    let mut parts = Path::new(id).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(_)), None) if !id.starts_with('.') => {
            Ok(root.join("artifacts").join(id))
        }
        _ => Err(Fault::new("invalid_task_id", "Task ID is not a file name.")),
    }
}

pub(super) fn timestamp() -> Result<i64, Fault> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs().min(i64::MAX as u64) as i64)
        .map_err(|error| Fault::new("clock_error", error.to_string()))
}

pub(super) fn read_json<T: serde::de::DeserializeOwned>(
    row: &Row<'_>,
    index: usize,
) -> rusqlite::Result<Option<T>> {
    let value: Option<String> = row.get(index)?;
    value
        .map(|value| {
            serde_json::from_str(&value).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    index,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
        })
        .transpose()
        .map(Option::flatten)
}

pub(super) fn bounded_rows<T: Serialize>(
    rows: impl Iterator<Item = rusqlite::Result<T>>,
) -> Result<Vec<T>, Fault> {
    let mut result = Vec::new();
    let mut bytes = 0;
    for row in rows {
        let value = row?;
        bytes += serde_json::to_vec(&value)?.len() + 1;
        if bytes > MAX_RESPONSE / 2 {
            return Err(Fault::new(
                "result_too_large",
                "state exceeds snapshot/list size limit; pagination is not yet supported",
            ));
        }
        result.push(value);
    }
    Ok(result)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod session_tests;

#[cfg(test)]
mod layout_tests;

#[cfg(test)]
mod deletion_tests;
