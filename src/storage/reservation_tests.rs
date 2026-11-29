use super::*;

fn keys(store: &Store, id: &str) -> (Option<String>, Option<String>) {
    store.connection.query_row("SELECT workspace_identity,git_directory_identity FROM workspace_reservations WHERE workstream_id=?1", [id], |row| Ok((row.get(0)?,row.get(1)?))).expect("native ownership keys")
}
fn assert_keys(store: &Store, task: &Todo) {
    let owned = task
        .managed
        .as_ref()
        .expect("managed")
        .owned
        .as_ref()
        .expect("native proof");
    assert_eq!(
        keys(store, &task.id),
        (
            Some(super::super::reservations::native_key(&owned.workspace)),
            Some(super::super::reservations::native_key(&owned.git_directory))
        )
    );
}
fn normal_start(store: &mut Store, repo: &Path) -> Result<ResponseBody, Fault> {
    let task = started(
        store
            .preparation_request(&request(
                "normal-create",
                Operation::CreateTodo {
                    draft: TodoDraft {
                        repo_path: repo.to_string_lossy().into_owned(),
                        base_branch: None,
                        title: "Another owner".into(),
                        objective: "Preserve ownership".into(),
                        acceptance: String::new(),
                    },
                },
            ))
            .expect("normal save"),
    );
    store.preparation_request(&request(
        "normal-start",
        Operation::Start {
            consent: false,
            id: task.id,
            expected_revision: task.revision,
            scenario: crate::core::workflow::Scenario::Happy,
            choice: Default::default(),
        },
    ))
}
fn move_and_rebranch(root: &Path, repo: &Path, task: &Todo, retain_lock: bool) -> PathBuf {
    let managed = task.managed.as_ref().expect("managed");
    let moved = root.join("moved");
    let old = managed.path.to_str().expect("old path");
    let target = moved.to_str().expect("target");
    if retain_lock {
        git(
            repo,
            &["worktree", "move", "--force", "--force", old, target],
        );
    } else {
        git(repo, &["worktree", "unlock", old]);
        git(repo, &["worktree", "move", old, target]);
    }
    git(&moved, &["branch", "-m", "external-name"]);
    moved
}

#[test]
fn managed_completion_reserves_native_keys_and_separate_linked_checkout_remains_usable() {
    let (_root, mut store, repo, task) = fixture();
    let prepared = started(start(&mut store, &task).expect("managed Start"));
    assert_keys(&store, &prepared);
    normal_start(&mut store, &repo).expect("different checkout and git directory can be owned");
    assert_eq!(reservations(&store), 2);
}

#[test]
fn schema_six_migration_backfills_retained_managed_native_proof() {
    let (root, mut store, _repo, task) = fixture();
    let prepared = started(start(&mut store, &task).expect("managed Start"));
    drop(store);
    let database = root.path().join("menda.db");
    let connection = rusqlite::Connection::open(&database).expect("legacy DB");
    connection.execute_batch("ALTER TABLE tasks RENAME TO todos; DROP TABLE main_sessions; DROP TABLE map_positions; ALTER TABLE todos DROP COLUMN production; DROP INDEX one_execution_slot; CREATE UNIQUE INDEX one_fixture_slot ON executions(active) WHERE active=1; DROP TABLE approval_decisions; DROP TABLE review_snapshots; DROP INDEX reserved_checkout_identity; DROP INDEX reserved_git_directory_identity; ALTER TABLE workspace_reservations DROP COLUMN workspace_identity; ALTER TABLE workspace_reservations DROP COLUMN git_directory_identity; ALTER TABLE todos DROP COLUMN checkout; PRAGMA user_version=6;").expect("schema six fixture");
    drop(connection);
    let store = Store::open(&database).expect("migrate and backfill");
    assert_keys(&store, &prepared);
}

#[test]
fn moved_rebranched_managed_workspace_keeps_native_reservation_when_reconciliation_blocks() {
    let (root, mut store, repo, task) = fixture();
    let prepared = started(start(&mut store, &task).expect("managed Start"));
    let moved = move_and_rebranch(root.path(), &repo, &prepared, false);
    store
        .connection
        .execute(
            "UPDATE workspace_reservations SET workspace_identity=NULL,git_directory_identity=NULL",
            [],
        )
        .expect("old schema seven record");
    drop(store);
    let mut store =
        Store::open(&root.path().join("menda.db")).expect("backfill before reconciliation");
    assert_keys(&store, &prepared);
    assert_eq!(
        normal_start(&mut store, &moved)
            .expect_err("retained inode proof prevents another owner")
            .code,
        "workspace_conflict"
    );
    assert_eq!(reservations(&store), 1);
    assert_eq!(text(&moved, &["branch", "--show-current"]), "external-name");
}

#[test]
fn interrupted_managed_without_committed_native_proof_retains_its_moved_lock_claim() {
    let (root, mut store, repo, task) = fixture();
    let prepared = started(start(&mut store, &task).expect("managed Start"));
    let moved = move_and_rebranch(root.path(), &repo, &prepared, true);
    let mut pending = prepared.managed.expect("managed");
    pending.owned = None;
    pending.state = State::Intent;
    store
        .connection
        .execute(
            "UPDATE tasks SET managed=?1 WHERE id=?2",
            params![serde_json::to_string(&pending).expect("pending"), task.id],
        )
        .expect("interrupted final ownership write");
    store
        .connection
        .execute(
            "UPDATE workspace_reservations SET workspace_identity=NULL,git_directory_identity=NULL",
            [],
        )
        .expect("uncommitted keys");
    drop(store);
    let mut store = Store::open(&root.path().join("menda.db")).expect("conservative restart");
    assert_eq!(
        keys(&store, &task.id),
        (None, None),
        "no invented ownership proof"
    );
    assert_eq!(
        normal_start(&mut store, &moved)
            .expect_err("retained lock prevents another owner")
            .code,
        "workspace_conflict"
    );
    assert_eq!(reservations(&store), 1);
    assert_eq!(text(&moved, &["branch", "--show-current"]), "external-name");
}

#[test]
fn conflicting_legacy_native_claims_fail_startup_without_releasing_either_owner() {
    let (root, mut store, repo, task) = fixture();
    let prepared = started(start(&mut store, &task).expect("managed Start"));
    let conflicting = started(
        store
            .preparation_request(&request(
                "conflicting-create",
                Operation::CreateTodo {
                    draft: TodoDraft {
                        repo_path: repo.to_string_lossy().into_owned(),
                        base_branch: None,
                        title: "Other".into(),
                        objective: "Retain".into(),
                        acceptance: String::new(),
                    },
                },
            ))
            .expect("other saved task"),
    );
    // Model a pre-fix database with an additional reservation for the same native resource.
    store
        .connection
        .execute(
            "UPDATE workspace_reservations SET workspace_identity=NULL,git_directory_identity=NULL",
            [],
        )
        .expect("legacy keys");
    let owned = prepared
        .managed
        .as_ref()
        .expect("managed")
        .owned
        .as_ref()
        .expect("proof");
    store.connection.execute("INSERT INTO workspace_reservations(workstream_id,repository,branch,path,token,workspace_identity,git_directory_identity) SELECT ?3,repository,'conflicting-branch','/isolated/conflict','conflicting-token',?1,?2 FROM workspace_reservations", params![super::super::reservations::native_key(&owned.workspace),super::super::reservations::native_key(&owned.git_directory),conflicting.id]).expect("conflicting retained claim");
    drop(store);
    let database = root.path().join("menda.db");
    let error = Store::open(&database)
        .err()
        .expect("startup must refuse conflicting native owners");
    assert!(
        error
            .to_string()
            .contains("neither reservation was replaced or released"),
        "{error}"
    );
    let connection = rusqlite::Connection::open(database).expect("inspect retained database");
    let count: i64 = connection
        .query_row("SELECT count(*) FROM workspace_reservations", [], |row| {
            row.get(0)
        })
        .expect("retained count");
    assert_eq!(count, 2);
    let key: Option<String> = connection
        .query_row(
            "SELECT workspace_identity FROM workspace_reservations WHERE workstream_id=?1",
            [task.id],
            |row| row.get(0),
        )
        .expect("rolled back backfill");
    assert!(key.is_none());
}
