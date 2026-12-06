use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};

use rusqlite::params;
use tempfile::TempDir;

use crate::core::exec::{Execution, Phase, Spec};
use crate::daemon::dispatch;
use crate::db;
use crate::ipc::{Fault, Operation, Request, ResponseBody, Task, TaskDraft, VERSION};

pub(super) struct Store(db::Store);

impl Store {
    pub(super) fn open(path: &Path) -> anyhow::Result<Self> {
        let mut store = db::Store::open(path)?;
        store.recover(dispatch::record_change)?;
        Ok(Self(store))
    }

    pub(super) fn handle(&mut self, request: &Request) -> Result<ResponseBody, Fault> {
        dispatch::respond(&mut self.0, request)
    }

    pub(super) fn reconcile_interactive(&mut self) -> Result<bool, db::Error> {
        self.0.reconcile_interactive(dispatch::record_change)
    }
}

impl Deref for Store {
    type Target = db::Store;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

pub(super) fn draft(directory: &Path) -> TaskDraft {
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

pub(super) fn created_task(store: &mut Store, request_id: &str, draft: TaskDraft) -> Task {
    let ResponseBody::Mutation { change, .. } = store
        .handle(&request(request_id, Operation::CreateTodo { draft }))
        .expect("create fixture task")
    else {
        panic!("creating a task must return a mutation")
    };
    change.todo
}

pub(super) fn deletable_task() -> (TempDir, Store, Task) {
    let root = tempfile::tempdir().expect("isolated application and repository");
    let draft = TaskDraft {
        title: "Delete task".into(),
        objective: "Keep source".into(),
        acceptance: "Dirty bytes preserved".into(),
        ..draft(root.path())
    };
    fs::write(
        Path::new(&draft.repo_path).join("user.txt"),
        b"original dirty bytes",
    )
    .expect("dirty content");
    let mut store = Store::open(&root.path().join("db")).expect("database");
    let task = created_task(&mut store, "save", draft);
    (root, store, task)
}

pub(super) fn seed_retired_ownership(store: &Store, task: &Task) {
    store
        .connection
        .execute(
            "UPDATE tasks SET checkout='{}',managed='{}' WHERE id=?1",
            [&task.id],
        )
        .expect("save opaque retired ownership");
    store
        .connection
        .execute(
            "INSERT INTO workspace_reservations(workstream_id,repository,branch,path,token)
         VALUES(?1,'legacy',?1,?1,?1)",
            [&task.id],
        )
        .expect("save retired reservation");
}

pub(super) fn git_state(repo: &Path) -> (Vec<u8>, Vec<u8>) {
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .expect("read Git state");
        assert!(output.status.success(), "{args:?}: {:?}", output.stderr);
        output.stdout
    };
    (
        git(&["show-ref"]),
        git(&["worktree", "list", "--porcelain"]),
    )
}

pub(super) fn delete(task: &Task) -> Request {
    request(
        "delete",
        Operation::DeleteTodo {
            id: task.id.clone(),
            expected_revision: task.revision,
        },
    )
}

pub(super) fn count(store: &Store, table: &str) -> i64 {
    store
        .connection
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .expect("count")
}

pub(super) fn execution(task: &Task, id: &str, phase: Phase, root: PathBuf) -> Execution {
    let artifacts = root.join("artifacts");
    Execution {
        id: id.into(),
        task_id: task.id.clone(),
        launch_token: Some(format!("token-{id}")),
        fixture: Some(true),
        kind: Default::default(),
        parent_execution_id: None,
        provider_session: None,
        spec: Spec {
            executable: "/never-spawn".into(),
            arguments: Some(vec![]),
            directory: root,
            prompt: Some(String::new()),
            timeout_seconds: Some(1),
            output_limit: Some(1024),
            artifacts: Some(artifacts),
            permission: Some("test record only".into()),
        },
        phase,
        process: None,
        cancellation_requested: Some(false),
        intended_at: 1,
        finished_at: Some(2),
    }
}

pub(super) fn insert_execution(store: &Store, execution: &Execution, active: bool) {
    store
        .connection
        .execute(
            "INSERT INTO executions(id,workstream_id,record,active) VALUES(?1,?2,?3,?4)",
            params![
                execution.id,
                execution.task_id,
                serde_json::to_string(execution).expect("execution"),
                active
            ],
        )
        .expect("retained execution");
}

pub(super) fn finished() -> Phase {
    Phase::Finished {
        success: true,
        stopped: true,
        reason: "Confirmed stopped".into(),
        exit_code: Some(0),
    }
}
