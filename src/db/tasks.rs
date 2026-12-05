//! Project and task rows and mutations.

pub(super) mod deletion;
pub(super) mod outputs;
pub(super) mod plans;
pub(super) mod reports;
pub(super) mod titles;

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use uuid::Uuid;

use crate::core::layout::HexCell;
use crate::core::task_title;
use crate::ipc::protocol::{EventPayload, TaskStatus};
use crate::ipc::{Change, Fault, Project, ResponseBody, Task, TaskDraft};

use super::clock::timestamp;
use super::feed::{cursor, record_change};
use super::layout::{self, hex};
use super::rows::{bounded_rows, read_json};

/// Byte limit for a project name shown on the map.
const MAX_PROJECT_NAME: usize = 120;

pub(super) fn register_project(
    transaction: &Transaction<'_>,
    database_id: &str,
    repo_path: &str,
    name: Option<&str>,
    hex: Option<HexCell>,
) -> Result<ResponseBody, Fault> {
    let now = timestamp()?;
    let project = project(transaction, repo_path, name, hex, now)?;
    let payload = EventPayload::Project {
        project: project.clone(),
    };
    transaction.execute(
        "INSERT INTO events(id,workstream_id,event_type,timestamp,payload) VALUES(?1,NULL,'ProjectRegistered',?2,?3)",
        params![Uuid::new_v4().to_string(), now, serde_json::to_string(&payload)?],
    )?;
    Ok(ResponseBody::Project {
        project: Box::new(project),
        cursor: cursor(transaction, database_id)?,
    })
}

fn project(
    transaction: &Transaction<'_>,
    repo_path: &str,
    name: Option<&str>,
    hex: Option<HexCell>,
    now: i64,
) -> Result<Project, Fault> {
    let name = name.map(str::trim);
    if name.is_some_and(|n| {
        n.is_empty() || n.len() > MAX_PROJECT_NAME || n.chars().any(char::is_control)
    }) {
        return Err(Fault::new(
            "validation",
            format!(
                "Use a project name between 1 and {MAX_PROJECT_NAME} bytes, without control characters."
            ),
        ));
    }
    let original_path = repo_path;
    let folder = Path::new(original_path);
    if !folder.is_absolute() {
        return Err(Fault::new(
            "validation",
            "Use an absolute project folder path.",
        ));
    }
    let canonical = folder.canonicalize().map_err(|error| {
        Fault::new(
            "folder",
            format!("Cannot open project folder {}. {error}", folder.display()),
        )
    })?;
    if !canonical.is_dir() {
        return Err(Fault::new("folder", "Select an existing folder."));
    }
    let repo_path = canonical
        .to_str()
        .ok_or_else(|| Fault::new("folder", "Folder path must be UTF-8."))?;
    let existing = transaction
        .query_row(
            "SELECT id,name,repo_path,created_at,registration FROM projects WHERE repo_path=?1 OR repo_path=?2 ORDER BY (repo_path=?1) DESC LIMIT 1",
            params![repo_path,original_path],
            read_project,
        )
        .optional()?;
    if let Some(mut project) = existing {
        if hex.is_some() || name.is_some_and(|name| name != project.name) {
            return Err(Fault::new(
                "project_exists",
                format!("That folder already belongs to {}.", project.name),
            ));
        }
        if project.repo_path != repo_path {
            project.repo_path = repo_path.into();
            transaction.execute(
                "UPDATE projects SET repo_path=?1 WHERE id=?2",
                params![project.repo_path, project.id],
            )?;
        }
        return Ok(project);
    }
    let project = Project {
        registration: None,
        id: Uuid::new_v4().to_string(),
        name: name.map_or_else(
            || {
                Path::new(repo_path).file_name().map_or_else(
                    || repo_path.to_owned(),
                    |name| name.to_string_lossy().into_owned(),
                )
            },
            str::to_owned,
        ),
        repo_path: repo_path.into(),
        created_at: now,
    };
    transaction.execute(
        "INSERT INTO projects(id,name,repo_path,created_at) VALUES(?1,?2,?3,?4)",
        params![
            project.id,
            project.name,
            project.repo_path,
            project.created_at
        ],
    )?;
    hex::project(transaction, &project.id, hex)?;
    Ok(project)
}

pub(super) fn create(
    transaction: &Transaction<'_>,
    database_id: &str,
    draft: &TaskDraft,
    territory: Option<(&str, Option<HexCell>)>,
) -> Result<ResponseBody, Fault> {
    if territory.is_none() {
        draft
            .validate()
            .map_err(|message| Fault::new("validation", message))?;
    }
    let now = timestamp()?;
    let project = project(transaction, &draft.repo_path, None, None, now)?;
    if territory.is_some_and(|(id, _)| id != project.id) {
        return Err(Fault::new(
            "folder",
            "The selected project's folder now resolves to a different project.",
        ));
    }
    let id = Uuid::new_v4();
    let title = if draft.title.trim().is_empty() {
        task_title::generate(id)
    } else {
        draft.title.clone()
    };
    let todo = Task {
        execution: None,
        sessions: Vec::new(),
        has_started_run: false,
        task_report: None,
        latest_output_id: None,
        latest_step_event_id: None,
        latest_workflow_id: None,
        planned: None,
        managed: None,
        checkout: None,
        id: id.to_string(),
        project_id: project.id.clone(),
        title,
        objective: draft.objective.clone(),
        acceptance: draft.acceptance.clone(),
        status: TaskStatus::Todo,
        revision: 1,
        created_at: now,
        updated_at: now,
    };
    transaction.execute("INSERT INTO tasks(id,project_id,title,objective,acceptance,revision,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![todo.id, todo.project_id, todo.title, todo.objective, todo.acceptance, todo.revision, todo.created_at, todo.updated_at])?;
    hex::task(
        transaction,
        &todo.id,
        &todo.project_id,
        territory.and_then(|(_, hex)| hex),
    )?;
    record_change(
        transaction,
        database_id,
        "WorkstreamCreated",
        Change { project, todo },
        now,
    )
}

pub(super) fn create_in_territory(
    transaction: &Transaction<'_>,
    database_id: &str,
    project_id: &str,
    title: &str,
    objective: &str,
    hex: Option<HexCell>,
) -> Result<ResponseBody, Fault> {
    let repo_path = transaction
        .query_row(
            "SELECT repo_path FROM projects WHERE id=?1",
            [project_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| Fault::new("not_found", "Project territory no longer exists."))?;
    let draft = TaskDraft {
        repo_path,
        title: title.to_owned(),
        objective: objective.to_owned(),
        acceptance: String::new(),
        base_branch: None,
    };
    create(transaction, database_id, &draft, Some((project_id, hex)))
}

pub(super) fn update(
    transaction: &Transaction<'_>,
    database_id: &str,
    id: &str,
    revision: i64,
    draft: &TaskDraft,
) -> Result<ResponseBody, Fault> {
    draft
        .validate()
        .map_err(|message| Fault::new("validation", message))?;
    let mut todo = todo(transaction, id)?;
    if todo.status != TaskStatus::Todo || todo.execution.is_some() {
        return Err(Fault::new(
            "invalid_state",
            "only unstarted Todos can be edited",
        ));
    }
    if todo.revision != revision {
        return Err(Fault::new(
            "stale_revision",
            "Todo changed; get the latest revision before editing",
        ));
    }
    let now = timestamp()?;
    let project = project(transaction, &draft.repo_path, None, None, now)?;
    let project_changed = todo.project_id != project.id;
    todo.project_id = project.id.clone();
    todo.title.clone_from(&draft.title);
    todo.objective.clone_from(&draft.objective);
    todo.acceptance.clone_from(&draft.acceptance);
    todo.revision += 1;
    todo.updated_at = now;
    transaction.execute("UPDATE tasks SET project_id=?1,title=?2,objective=?3,acceptance=?4,revision=?5,updated_at=?6 WHERE id=?7 AND status='todo'",
        params![todo.project_id, todo.title, todo.objective, todo.acceptance, todo.revision, todo.updated_at, todo.id])?;
    if project_changed {
        hex::task(transaction, &todo.id, &todo.project_id, None)?;
        layout::record_hex_change(transaction, &todo.id, now)?;
    }
    record_change(
        transaction,
        database_id,
        "WorkstreamUpdated",
        Change { project, todo },
        now,
    )
}

const TASK_FIELDS: &str = "id,project_id,title,objective,acceptance,revision,created_at,updated_at,
    planned,status,
    (SELECT record FROM executions WHERE workstream_id=tasks.id AND kind='autonomous' ORDER BY rowid DESC LIMIT 1),
    task_report,
    (SELECT max(id) FROM task_outputs WHERE task_id=tasks.id),
    (SELECT max(id) FROM task_workflows WHERE task_id=tasks.id),
    EXISTS(SELECT 1 FROM executions WHERE workstream_id=tasks.id AND json_type(record,'$.process')='object'),
    (SELECT json_group_array(json(summary)) FROM (
        -- A closed session is resumable only after a confirmed stop, as StartInteractive requires.
        -- The saved view checks only the provider session ID, so legacy unconfirmed runs
        -- are refined here.
        SELECT json_set(status.summary,'$.resumable',json(CASE
            WHEN json_extract(status.summary,'$.resumable')
                AND (status.active=1 OR json_extract(execution.record,'$.phase.stopped') IS 1)
            THEN 'true' ELSE 'false' END)) AS summary
        FROM task_session_status AS status
        JOIN executions AS execution ON execution.rowid=status.ordinal
        WHERE status.workstream_id=tasks.id AND (status.active=1 OR status.ordinal=(
            SELECT ordinal FROM task_session_status WHERE workstream_id=tasks.id
            ORDER BY active DESC,ordinal DESC LIMIT 1))
        ORDER BY status.active DESC,status.ordinal DESC)),
    (SELECT max(id) FROM task_step_events WHERE task_id=tasks.id),
    CASE WHEN json_valid(managed) THEN managed END,
    CASE WHEN json_valid(checkout) THEN checkout END";

pub(super) fn todo(connection: &Connection, id: &str) -> Result<Task, Fault> {
    connection
        .query_row(
            &format!("SELECT {TASK_FIELDS} FROM tasks WHERE id=?1 AND deleted_at IS NULL"),
            [id],
            read_todo,
        )
        .optional()?
        .ok_or_else(|| Fault::new("not_found", "Todo does not exist"))
}

fn read_todo(row: &Row<'_>) -> rusqlite::Result<Task> {
    Ok(Task {
        execution: read_json(row, 10)?,
        sessions: read_json(row, 15)?.unwrap_or_default(),
        has_started_run: row.get(14)?,
        task_report: read_json(row, 11)?,
        latest_output_id: row.get(12)?,
        latest_step_event_id: row.get(16)?,
        latest_workflow_id: row.get(13)?,
        planned: read_json(row, 8)?,
        managed: read_json(row, 17)?,
        checkout: read_json(row, 18)?,
        id: row.get(0)?,
        project_id: row.get(1)?,
        title: row.get(2)?,
        objective: row.get(3)?,
        acceptance: row.get(4)?,
        status: serde_json::from_value(serde_json::Value::String(row.get(9)?)).map_err(
            |error| {
                rusqlite::Error::FromSqlConversionFailure(
                    9,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            },
        )?,
        revision: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

pub(super) fn read_project(row: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        registration: read_json(row, 4)?,
        id: row.get(0)?,
        name: row.get(1)?,
        repo_path: row.get(2)?,
        created_at: row.get(3)?,
    })
}

pub(super) fn todos(connection: &Connection) -> Result<Vec<Task>, Fault> {
    let mut statement = connection.prepare(&format!(
        "SELECT {TASK_FIELDS} FROM tasks WHERE deleted_at IS NULL ORDER BY rowid"
    ))?;
    bounded_rows(statement.query_map([], |row| {
        let mut task = read_todo(row)?;
        task.strip_execution();
        Ok(task)
    })?)
}

pub(super) fn projects(connection: &Connection) -> Result<Vec<Project>, Fault> {
    let mut statement = connection
        .prepare("SELECT id,name,repo_path,created_at,registration FROM projects ORDER BY rowid")?;
    bounded_rows(statement.query_map([], read_project)?)
}
