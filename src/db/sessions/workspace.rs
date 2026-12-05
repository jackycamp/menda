use std::path::Path;

use rusqlite::Connection;

use crate::core::exec::WorkspaceIdentity;
use crate::ipc::Fault;

pub(super) fn resolve(
    connection: &Connection,
    project_id: &str,
) -> Result<WorkspaceIdentity, Fault> {
    let path: String = connection.query_row(
        "SELECT repo_path FROM projects WHERE id=?1",
        [project_id],
        |row| row.get(0),
    )?;
    let identity = WorkspaceIdentity::read(Path::new(&path))
        .map_err(|error| Fault::new("workspace", error.to_string()))?;
    verify(&identity)?;
    Ok(identity)
}

pub(super) fn verify(workspace: &WorkspaceIdentity) -> Result<(), Fault> {
    if !workspace.matches_directory() {
        return Err(Fault::new(
            "workspace",
            "The original workspace no longer matches the saved directory.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_directory_identity_rejects_a_replacement() {
        let directory = tempfile::tempdir().expect("workspace fixture");
        let path = directory.path().join("workspace");
        std::fs::create_dir(&path).expect("original workspace");
        let saved = WorkspaceIdentity::read(&path).expect("original identity");
        verify(&saved).expect("unchanged workspace");
        std::fs::rename(&path, directory.path().join("original")).expect("move the original");
        std::fs::create_dir(path).expect("replacement workspace");
        assert_eq!(
            verify(&saved).expect_err("reject the replacement").code,
            "workspace"
        );
    }
}
