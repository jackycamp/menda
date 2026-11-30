//! Verify the task workspace used by background runs and manual terminals.

use std::path::Path;

use rusqlite::Connection;

use crate::core::workspace::Identity;
use crate::ipc::{Fault, Todo};

pub(super) fn resolve(connection: &Connection, task: &Todo) -> Result<Identity, Fault> {
    let selected = if let Some(managed) = &task.managed
        && let Some(owned) = &managed.owned
    {
        Some(&owned.workspace)
    } else {
        task.checkout
            .as_ref()
            .filter(|checkout| checkout.preparation_completed_at.is_some())
            .map(|checkout| &checkout.workspace)
    };
    if let Some(selected) = selected {
        verify(selected)?;
        return Ok(selected.clone());
    }
    let path: String = connection.query_row(
        "SELECT repo_path FROM projects WHERE id=?1",
        [&task.project_id],
        |row| row.get(0),
    )?;
    let identity = crate::worktrees::identity(Path::new(&path))?;
    verify(&identity)?;
    Ok(identity)
}

pub(super) fn verify(workspace: &Identity) -> Result<(), Fault> {
    if !workspace.path.is_dir() || crate::worktrees::identity(&workspace.path)? != *workspace {
        return Err(Fault::new(
            "workspace",
            "The original workspace no longer matches the saved directory.",
        ));
    }
    Ok(())
}
