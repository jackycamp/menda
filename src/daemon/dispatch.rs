//! One ipc Operation -> db calls -> ResponseBody or Fault.

use anyhow::Result;

use super::events::{cursor, events, snapshot};
use crate::core::geom::HexCell;
use crate::db::events::{receipt, record, save_receipt};
use crate::db::project::{self, projects};
use crate::db::rows::timestamp;
use crate::db::task::{self, create, todo, todos, update};
use crate::db::{self, Database, Lock, Scope, Store, layout, session};
use crate::ipc::{EventPayload, Fault, Operation, Request, Response, ResponseBody};

impl From<db::Error> for Fault {
    fn from(error: db::Error) -> Self {
        let code = match &error {
            db::Error::Storage(_) => "storage_error",
            db::Error::Encoding(_) => "encoding_error",
            db::Error::Clock(_) => "clock_error",
            db::Error::ResultTooLarge => "result_too_large",
            db::Error::Validation(_) => "validation",
            db::Error::Folder(_) => "folder",
            db::Error::ProjectExists(_) => "project_exists",
            db::Error::LayoutFull => "layout_full",
            db::Error::HexOccupied => "hex_occupied",
            db::Error::HexReserved => "hex_reserved",
            db::Error::HexNotAvailable => "hex_not_available",
        };
        Fault::new(code, error.to_string())
    }
}

pub(crate) async fn request(database: &Database, request: Request) -> Result<Response> {
    database
        .run(move |store| {
            let body = respond(store, &request).unwrap_or_else(Into::into);
            Response::new(request.request_id, body)
        })
        .await
}

pub(super) fn respond(store: &mut Store, request: &Request) -> Result<ResponseBody, Fault> {
    request.validate()?;
    // Reads, snapshots, state changes, durable events, and idempotency records all
    // pass through this single owner. A snapshot's cursor describes its exact rows.
    let lock = if request.operation.is_mutation() {
        Lock::Immediate
    } else {
        Lock::Deferred
    };
    store.transaction(lock, |scope| handle(scope, request))
}

fn handle(scope: &mut Scope<'_>, request: &Request) -> Result<ResponseBody, Fault> {
    let operation_json = serde_json::to_string(&request.operation)?;
    if let Some(cached) = receipt(scope.transaction(), &request.request_id)? {
        if cached.operation != operation_json {
            return Err(Fault::new(
                "request_id_conflict",
                "request_id was already used for a different mutation",
            ));
        }
        return Ok(serde_json::from_str(&cached.response)?);
    }
    let body = operate(scope, &request.operation)?;
    if request.operation.is_mutation() {
        save_receipt(
            scope.transaction(),
            &request.request_id,
            &operation_json,
            &serde_json::to_string(&body)?,
        )?;
    }
    Ok(body)
}

fn operate(scope: &mut Scope<'_>, operation: &Operation) -> Result<ResponseBody, Fault> {
    let transaction = scope.transaction();
    let database_id = scope.database_id();
    Ok(match operation {
        Operation::ReportTask {
            execution_id,
            report,
        } => {
            let run = session::registered(transaction, execution_id)?;
            task::record_report(transaction, database_id, &run, report.clone())?
        }
        Operation::StartInteractive {
            id,
            provider,
            parent_execution_id,
            owner_pid,
        } => session::start(
            transaction,
            database_id,
            scope.config(),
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
        } => session::attention(
            transaction,
            database_id,
            execution_id,
            *state,
            provider_session_id.as_deref(),
            *observed_at,
        )?,
        Operation::InteractiveStarted { execution_id, pid } => {
            session::started(transaction, database_id, execution_id, *pid)?
        }
        Operation::InteractiveExited {
            execution_id,
            exit_code,
        } => session::exited(transaction, database_id, execution_id, *exit_code)?,
        Operation::GetLayout => ResponseBody::Placements {
            placements: layout::list(transaction)?,
        },
        Operation::GetTaskOutputs { id, before } => task::output_page(transaction, id, *before)?,
        Operation::GetTaskOutput { id, output_id } => task::output(transaction, id, *output_id)?,
        Operation::GetTaskPlan { id } => task::plan_graph(transaction, id)?,
        Operation::GetTaskWorkflows { id, before } => task::plan_page(transaction, id, *before)?,
        Operation::GetExecutions { id, after } => {
            let _ = todo(transaction, id)?;
            let (executions, next) = session::history(transaction, id, after.as_deref())?;
            ResponseBody::Executions {
                id: id.clone(),
                executions,
                next,
            }
        }
        Operation::GetExecution { id, execution_id } => ResponseBody::Execution {
            execution: Box::new(session::owned(transaction, id, execution_id)?),
        },
        Operation::GetConfig => ResponseBody::Config {
            config: Box::new(scope.config().clone()),
            desktop_task_placement: true,
            desktop_task_titles: true,
        },
        Operation::RegisterProject {
            repo_path,
            name,
            hex,
        } => register(scope, repo_path, name.as_deref(), *hex)?,
        Operation::CreateTodo { draft } => create(transaction, database_id, draft, None)?,
        Operation::CreateTerritoryTask {
            project_id,
            title,
            objective,
            hex,
        } => {
            task::create_in_territory(transaction, database_id, project_id, title, objective, *hex)?
        }
        Operation::DeleteTodo {
            id,
            expected_revision,
        } => task::delete(transaction, database_id, id, *expected_revision)?,
        Operation::PurgeTodo {
            id,
            expected_revision,
        } => {
            let (body, artifacts) = task::purge(
                transaction,
                database_id,
                scope.root(),
                id,
                *expected_revision,
            )?;
            scope.set_aside(artifacts, id)?;
            body
        }
        Operation::UpdateTodo {
            id,
            expected_revision,
            draft,
        } => update(transaction, database_id, id, *expected_revision, draft)?,
        Operation::RenameTodo {
            id,
            expected_revision,
            title,
        } => task::rename(transaction, database_id, id, *expected_revision, title)?,
        Operation::ListTodos => ResponseBody::Tasks {
            todos: todos(transaction)?,
        },
        Operation::ListProjects => ResponseBody::Projects {
            projects: projects(transaction)?,
        },
        Operation::GetTodo { id } => ResponseBody::Task {
            todo: Box::new(todo(transaction, id)?),
        },
        Operation::Snapshot | Operation::Subscribe { after: None } => snapshot(scope)?,
        Operation::Subscribe { after: Some(after) } => {
            let high = cursor(scope)?;
            if after.database_id != high.database_id
                || after.sequence < 0
                || after.sequence > high.sequence
            {
                snapshot(scope)?
            } else {
                events(scope, after, high.sequence)?
            }
        }
        Operation::Ping => {
            return Err(Fault::new(
                "internal_error",
                "service operation reached the database",
            ));
        }
    })
}

fn register(
    scope: &Scope<'_>,
    repo_path: &str,
    name: Option<&str>,
    hex: Option<HexCell>,
) -> Result<ResponseBody, Fault> {
    let transaction = scope.transaction();
    let now = timestamp()?;
    let project = project::project(transaction, repo_path, name, hex, now)?;
    let payload = EventPayload::Project {
        project: project.clone(),
    };
    record(
        transaction,
        None,
        "ProjectRegistered",
        &serde_json::to_string(&payload)?,
        now,
    )?;
    Ok(ResponseBody::Project {
        project: Box::new(project),
        cursor: cursor(scope)?,
    })
}
