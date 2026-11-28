//! Manual Codex sessions are independent of supervised plan, implementation, and review.
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::core::{
    models::{ExecutionMode, TodoStatus},
    workspace::Identity,
};
use crate::ipc::{Fault, ResponseBody};

pub(super) fn get(
    connection: &Connection,
    mode: ExecutionMode,
    id: &str,
) -> Result<ResponseBody, Fault> {
    if mode != ExecutionMode::Preparation {
        return Err(Fault::new(
            "execution_disabled",
            "Main sessions are only available in normal mode",
        ));
    }
    let task = super::todo(connection, id)?;
    if matches!(
        task.status,
        TodoStatus::Queued | TodoStatus::Running | TodoStatus::Cancelling
    ) || connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM executions WHERE workstream_id=?1 AND active=1)",
        [id],
        |row| row.get::<_, bool>(0),
    )? {
        return Err(Fault::new("busy", "Menda is still driving this task"));
    }
    let repo: String = connection.query_row(
        "SELECT repo_path FROM projects WHERE id=?1",
        [&task.project_id],
        |row| row.get(0),
    )?;
    let workspace = crate::worktrees::identity(Path::new(&repo))?;
    if !workspace.path.is_dir() {
        return Err(Fault::new(
            "workspace",
            "The task workspace is not a directory",
        ));
    }
    let saved: Option<(String, String)> = connection
        .query_row(
            "SELECT session_id,workspace FROM main_sessions WHERE task_id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let session_id = match saved {
        Some((id, original)) => {
            if serde_json::from_str::<Identity>(&original)? != workspace {
                return Err(Fault::new(
                    "workspace",
                    "The saved session belongs to a different checkout",
                ));
            }
            Some(id)
        }
        None => None,
    };
    Ok(ResponseBody::MainSession {
        id: task.id,
        revision: task.revision,
        workspace,
        title: task.title,
        objective: task.objective,
        session_id,
    })
}

pub(super) fn bind(
    connection: &Connection,
    mode: ExecutionMode,
    id: &str,
    revision: i64,
    workspace: &Identity,
    session_id: &str,
) -> Result<ResponseBody, Fault> {
    let current = get(connection, mode, id)?;
    let ResponseBody::MainSession {
        revision: actual,
        workspace: actual_workspace,
        session_id: existing,
        ..
    } = &current
    else {
        unreachable!("get returns main session metadata")
    };
    if *actual != revision || actual_workspace != workspace {
        return Err(Fault::new(
            "stale",
            "Task or workspace changed before saving the session",
        ));
    }
    if existing.is_some() {
        return Ok(current);
    }
    let session = uuid::Uuid::parse_str(session_id)
        .map_err(|_| Fault::new("session", "Invalid Codex session ID"))?;
    connection.execute(
        "INSERT INTO main_sessions(task_id,session_id,workspace) VALUES (?1,?2,?3)",
        params![id, session.to_string(), serde_json::to_string(workspace)?],
    )?;
    get(connection, mode, id)
}
