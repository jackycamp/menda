//! One ipc Operation -> db calls -> ResponseBody or Fault.

use anyhow::Result;
use rusqlite::Transaction;
use serde::Serialize;

use super::events::{cursor, events, snapshot};
use crate::core::geom::HexCell;
use crate::db::events::{TaskChange, receipt, record, save_receipt};
use crate::db::project::{self, projects};
use crate::db::task::{self, todo, todos};
use crate::db::{self, Database, Lock, Scope, Store, layout, session};
use crate::ipc::{Change, EventPayload, Fault, Operation, Request, Response, ResponseBody};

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
            db::Error::NotFound(_) => "not_found",
            db::Error::InvalidState(_) => "invalid_state",
            db::Error::StaleRevision(_) => "stale_revision",
            db::Error::LayoutFull => "layout_full",
            db::Error::HexOccupied => "hex_occupied",
            db::Error::HexReserved => "hex_reserved",
            db::Error::HexNotAvailable => "hex_not_available",
            db::Error::InvalidTaskId => "invalid_task_id",
            db::Error::DeleteActive(_) => "delete_active",
            db::Error::DeleteUncertain(_) => "delete_uncertain",
            db::Error::PurgeFiles(_) => "purge_files",
            db::Error::Session(_) => "session",
            db::Error::Busy => "busy",
            db::Error::RegistrationPending => "registration_pending",
            db::Error::Workspace(_) => "workspace",
            db::Error::Execution => "execution",
            db::Error::HistoryLimit => "history_limit",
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
    store.transaction(lock, |scope| with_receipt(scope, request))
}

pub(crate) fn record_change(
    transaction: &Transaction<'_>,
    change: TaskChange,
) -> Result<(), db::Error> {
    record_task_change(transaction, change).map(drop)
}

fn record_event(
    transaction: &Transaction<'_>,
    task_id: Option<&str>,
    event_type: &str,
    payload: &impl Serialize,
    timestamp: i64,
) -> Result<(), db::Error> {
    record(
        transaction,
        task_id,
        event_type,
        &serde_json::to_string(payload)?,
        timestamp,
    )
}

fn record_task_change(
    transaction: &Transaction<'_>,
    change: TaskChange,
) -> Result<Change, db::Error> {
    let TaskChange {
        event_type,
        project,
        mut task,
        timestamp,
    } = change;
    task.strip_execution();
    let change = Change {
        project,
        todo: task,
    };
    record_event(
        transaction,
        Some(&change.todo.id),
        event_type,
        &change,
        timestamp,
    )?;
    Ok(change)
}

fn mutation(scope: &Scope<'_>, change: TaskChange) -> Result<ResponseBody, Fault> {
    let change = record_task_change(scope.transaction(), change)?;
    Ok(ResponseBody::Mutation {
        change: Box::new(change),
        cursor: cursor(scope)?,
    })
}

fn with_receipt(scope: &mut Scope<'_>, request: &Request) -> Result<ResponseBody, Fault> {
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

fn saved_map_view(transaction: &Transaction<'_>) -> Result<ResponseBody, db::Error> {
    Ok(ResponseBody::MapView {
        view: layout::view(transaction)?,
        window: layout::window(transaction)?,
        task_menu: layout::task_menu(transaction)?,
    })
}

fn operate(scope: &mut Scope<'_>, operation: &Operation) -> Result<ResponseBody, Fault> {
    let transaction = scope.transaction();
    Ok(match operation {
        Operation::ReportTask {
            execution_id,
            report,
        } => {
            let run = session::registered(transaction, execution_id)?;
            mutation(
                scope,
                task::record_report(transaction, &run, report.clone())?,
            )?
        }
        Operation::StartInteractive {
            id,
            provider,
            parent_execution_id,
            owner_pid,
        } => {
            let (launch, change) = session::start(
                transaction,
                scope.config(),
                id,
                *provider,
                parent_execution_id.as_deref(),
                *owner_pid,
            )?;
            record_change(transaction, change)?;
            ResponseBody::InteractiveLaunch {
                provider: launch.provider,
                execution_id: launch.execution_id,
                session_id: launch.session_id,
                directory: launch.directory,
                command: launch.command,
                prompt: launch.prompt,
            }
        }
        Operation::MarkReplyRead { id, token } => {
            match task::mark_reply_read(transaction, id, *token)? {
                Some(change) => mutation(scope, change)?,
                None => ResponseBody::SessionEventIgnored,
            }
        }
        Operation::SessionEvent {
            turn_complete,
            observed_at,
            execution_id,
            state,
            provider_session_id,
        } => match session::attention(
            transaction,
            execution_id,
            *state,
            provider_session_id.as_deref(),
            *observed_at,
            *turn_complete,
        )? {
            Some(change) => mutation(scope, change)?,
            None => ResponseBody::SessionEventIgnored,
        },
        Operation::InteractiveStarted { execution_id, pid } => {
            mutation(scope, session::started(transaction, execution_id, *pid)?)?
        }
        Operation::InteractiveExited {
            execution_id,
            exit_code,
        } => mutation(
            scope,
            session::exited(transaction, execution_id, *exit_code)?,
        )?,
        Operation::GetLayout => ResponseBody::Placements {
            placements: layout::list(transaction)?,
        },
        Operation::GetMapView => saved_map_view(transaction)?,
        Operation::SaveMapView {
            view,
            window,
            task_menu,
        } => {
            if let Some(view) = view {
                layout::save_view(transaction, view)?;
            }
            if let Some(window) = window {
                layout::save_window(transaction, window)?;
            }
            if let Some(task_menu) = task_menu {
                layout::save_task_menu(transaction, task_menu)?;
            }
            saved_map_view(transaction)?
        }
        Operation::GetTaskOutputs { id, before } => {
            let (outputs, next) = task::output_page(transaction, id, *before)?;
            ResponseBody::TaskOutputs { outputs, next }
        }
        Operation::GetTaskOutput { id, output_id } => ResponseBody::TaskOutput {
            output: task::output(transaction, id, *output_id)?,
        },
        Operation::GetTaskPlan { id } => ResponseBody::TaskPlan {
            graph: task::plan_graph(transaction, id)?,
        },
        Operation::GetTaskWorkflows { id, before } => {
            let (workflows, next) = task::plan_page(transaction, id, *before)?;
            ResponseBody::TaskWorkflows { workflows, next }
        }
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
        Operation::CreateTodo { draft } => {
            mutation(scope, task::create(transaction, draft, None)?)?
        }
        Operation::CreateTaskFromSession {
            execution_id,
            title,
            objective,
        } => {
            let run = session::registered(transaction, execution_id)?;
            mutation(
                scope,
                task::create_from_session(transaction, &run, title, objective)?,
            )?
        }
        Operation::CreateTerritoryTask {
            project_id,
            title,
            objective,
            hex,
        } => mutation(
            scope,
            task::create_in_territory(
                transaction,
                project_id,
                title,
                objective,
                hex.map_or(layout::Spot::NearAnchor, layout::Spot::At),
            )?,
        )?,
        Operation::DeleteTodo {
            id,
            expected_revision,
        } => {
            let deleted = task::delete(transaction, id, *expected_revision)?;
            deletion(scope, Some(id), "WorkstreamDeleted", id, deleted.timestamp)?
        }
        Operation::PurgeTodo {
            id,
            expected_revision,
        } => {
            let purged = task::purge(transaction, scope.root(), id, *expected_revision)?;
            // The deletion event has no task reference, so it outlives the purge and tells subscribers.
            let body = deletion(scope, None, "WorkstreamPurged", id, purged.timestamp)?;
            scope.set_aside(purged.artifacts, id)?;
            body
        }
        Operation::UpdateTodo {
            id,
            expected_revision,
            draft,
        } => {
            let (change, placement) = task::update(transaction, id, *expected_revision, draft)?;
            if let Some(placement) = placement {
                record_event(
                    transaction,
                    None,
                    "MapPositionChanged",
                    &EventPayload::Layout { placement },
                    change.timestamp,
                )?;
            }
            mutation(scope, change)?
        }
        Operation::RenameTodo {
            id,
            expected_revision,
            title,
        } => mutation(
            scope,
            task::rename(transaction, id, *expected_revision, title)?,
        )?,
        Operation::MoveTask { id, from, to } => {
            let layout::Moved {
                placement,
                timestamp,
            } = layout::move_task(transaction, id, *from, *to)?;
            record_event(
                transaction,
                None,
                "MapPositionChanged",
                &EventPayload::Layout {
                    placement: placement.clone(),
                },
                timestamp,
            )?;
            ResponseBody::Moved {
                placement,
                cursor: cursor(scope)?,
            }
        }
        Operation::SetTaskStatus {
            id,
            expected_revision,
            status,
        } => mutation(
            scope,
            task::set_manual_status(transaction, id, *expected_revision, *status)?,
        )?,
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
    let registration = project::register(transaction, repo_path, name, hex)?;
    let payload = EventPayload::Project {
        project: registration.project.clone(),
    };
    record_event(
        transaction,
        None,
        "ProjectRegistered",
        &payload,
        registration.timestamp,
    )?;
    Ok(ResponseBody::Project {
        project: Box::new(registration.project),
        cursor: cursor(scope)?,
    })
}

fn deletion(
    scope: &Scope<'_>,
    task_id: Option<&str>,
    event_type: &str,
    id: &str,
    now: i64,
) -> Result<ResponseBody, Fault> {
    let payload = EventPayload::Deleted {
        deleted_todo_id: id.into(),
    };
    record_event(scope.transaction(), task_id, event_type, &payload, now)?;
    Ok(ResponseBody::Deleted {
        deleted_todo_id: id.into(),
        cursor: cursor(scope)?,
    })
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    #[test]
    fn database_errors_keep_their_fault_codes_and_messages() {
        let clock = UNIX_EPOCH
            .duration_since(SystemTime::now())
            .expect_err("the clock is after 1970");
        let clock_message = clock.to_string();
        let encoding = serde_json::from_str::<i64>("x").expect_err("not JSON");
        let encoding_message = encoding.to_string();
        let cases = [
            (
                db::Error::Storage(rusqlite::Error::QueryReturnedNoRows),
                "storage_error",
                "Query returned no rows".to_owned(),
            ),
            (
                db::Error::Encoding(encoding),
                "encoding_error",
                encoding_message,
            ),
            (db::Error::Clock(clock), "clock_error", clock_message),
            (
                db::Error::ResultTooLarge,
                "result_too_large",
                "state exceeds snapshot/list size limit; pagination is not yet supported".into(),
            ),
            (
                db::Error::Validation("That hex is outside the map bounds.".into()),
                "validation",
                "That hex is outside the map bounds.".into(),
            ),
            (
                db::Error::Folder("Select an existing folder.".into()),
                "folder",
                "Select an existing folder.".into(),
            ),
            (
                db::Error::ProjectExists("Fixture".into()),
                "project_exists",
                "That folder already belongs to Fixture.".into(),
            ),
            (
                db::Error::NotFound("Todo does not exist"),
                "not_found",
                "Todo does not exist".into(),
            ),
            (
                db::Error::InvalidState("This interactive session is not active."),
                "invalid_state",
                "This interactive session is not active.".into(),
            ),
            (
                db::Error::StaleRevision(
                    "Task changed; inspect its latest revision before deleting",
                ),
                "stale_revision",
                "Task changed; inspect its latest revision before deleting".into(),
            ),
            (
                db::Error::LayoutFull,
                "layout_full",
                "No empty hex is available for this territory.".into(),
            ),
            (
                db::Error::HexOccupied,
                "hex_occupied",
                "That hex is occupied. Choose an empty hex.".into(),
            ),
            (
                db::Error::HexReserved,
                "hex_reserved",
                "That hex is reserved for an existing territory.".into(),
            ),
            (
                db::Error::HexNotAvailable,
                "hex_not_available",
                "That hex is not available in this territory.".into(),
            ),
            (
                db::Error::InvalidTaskId,
                "invalid_task_id",
                "Task ID is not a file name.".into(),
            ),
            (
                db::Error::DeleteActive("Close this task's terminal first."),
                "delete_active",
                "Close this task's terminal first.".into(),
            ),
            (
                db::Error::DeleteUncertain(
                    "Execution ownership differs from this task. Keep it for inspection.",
                ),
                "delete_uncertain",
                "Execution ownership differs from this task. Keep it for inspection.".into(),
            ),
            (
                db::Error::PurgeFiles(
                    "Could not move /artifacts/task aside, so the task was kept: denied".into(),
                ),
                "purge_files",
                "Could not move /artifacts/task aside, so the task was kept: denied".into(),
            ),
            (
                db::Error::Session("Missing provider session."),
                "session",
                "Missing provider session.".into(),
            ),
            (
                db::Error::Busy,
                "busy",
                "The saved session must be stopped before resume.".into(),
            ),
            (
                db::Error::RegistrationPending,
                "registration_pending",
                "The desktop is registering the terminal process.".into(),
            ),
            (
                db::Error::Workspace(
                    "The original workspace no longer matches the saved directory.".into(),
                ),
                "workspace",
                "The original workspace no longer matches the saved directory.".into(),
            ),
            (
                db::Error::Execution,
                "execution",
                "Saved execution identity does not match its owner.".into(),
            ),
            (
                db::Error::HistoryLimit,
                "history_limit",
                "A saved execution exceeds the history page size.".into(),
            ),
        ];
        for (error, code, message) in cases {
            let fault = Fault::from(error);
            assert_eq!(
                (fault.code.as_str(), fault.message.as_str()),
                (code, message.as_str())
            );
        }
    }
}
