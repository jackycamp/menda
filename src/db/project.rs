//! Project rows.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use uuid::Uuid;

use crate::core::geom::HexCell;
use crate::ipc::{EventPayload, Fault, Project, ResponseBody};

use super::Error;
use super::events::cursor;
use super::layout;
use super::rows::{bounded_rows, read_json, timestamp};

const MAX_PROJECT_NAME: usize = 120;

pub(crate) fn register_project(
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

pub(super) fn project(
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
    layout::project(transaction, &project.id, hex)?;
    Ok(project)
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

pub(crate) fn projects(connection: &Connection) -> Result<Vec<Project>, Error> {
    let mut statement = connection
        .prepare("SELECT id,name,repo_path,created_at,registration FROM projects ORDER BY rowid")?;
    bounded_rows(statement.query_map([], read_project)?)
}
