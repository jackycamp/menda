use crate::db::store::Store;
use crate::ipc::{Operation, Request, TaskDraft, VERSION};

pub(super) fn draft(directory: &std::path::Path) -> TaskDraft {
    let repo = directory.join("repo");
    if !repo.exists() {
        std::fs::create_dir_all(&repo).expect("fixture repo");
        for args in [
            vec!["init", "--quiet", "--initial-branch=main"],
            vec![
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "Initial",
            ],
        ] {
            assert!(
                std::process::Command::new("git")
                    .arg("-C")
                    .arg(&repo)
                    .args(args)
                    .status()
                    .expect("fixture Git")
                    .success()
            );
        }
    }

    TaskDraft {
        repo_path: repo.to_string_lossy().into_owned(),
        base_branch: None,
        title: "Greeting".into(),
        objective: "Add a greeting".into(),
        acceptance: "Test passes".into(),
    }
}

pub(super) fn request(id: &str, operation: Operation) -> Request {
    Request {
        version: VERSION,
        request_id: id.into(),
        operation,
    }
}

pub(super) fn counts(store: &Store) -> (i64, i64, i64, i64) {
    store.connection.query_row("SELECT (SELECT count(*) FROM projects), (SELECT count(*) FROM tasks), (SELECT count(*) FROM events), (SELECT count(*) FROM requests)", [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).expect("count fixture rows")
}
