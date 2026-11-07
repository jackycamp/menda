use super::*;
use crate::core::checkout::{Choice, State};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
fn git(repo: &Path, args: &[&str]) -> Vec<u8> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .expect("fixture Git");
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}
fn text(repo: &Path, args: &[&str]) -> String {
    String::from_utf8(git(repo, args))
        .expect("Git UTF8")
        .trim()
        .into()
}
fn request(id: &str, operation: Operation) -> Request {
    Request {
        version: crate::ipc::VERSION,
        request_id: id.into(),
        operation,
    }
}
fn draft(repo: &Path) -> TodoDraft {
    TodoDraft {
        repo_path: repo.to_string_lossy().into_owned(),
        base_branch: Some("main".into()),
        title: "Checkout task".into(),
        objective: "Preserve original work".into(),
        acceptance: String::new(),
    }
}
fn mutation(response: ResponseBody) -> Todo {
    let ResponseBody::Mutation { change, .. } = response else {
        panic!("mutation")
    };
    change.todo
}
fn save(store: &mut Store, repo: &Path, id: &str) -> Todo {
    mutation(
        store
            .preparation_request(&request(id, Operation::CreateTodo { draft: draft(repo) }))
            .expect("save"),
    )
}
fn fixture() -> (tempfile::TempDir, Store, PathBuf, Todo) {
    let root = tempfile::tempdir().expect("isolated app and repo");
    let repo = root.path().join("repo");
    fs::create_dir(&repo).expect("repo");
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    fs::write(repo.join("tracked"), "main\n").expect("tracked");
    git(&repo, &["add", "tracked"]);
    commit(&repo, "base");
    git(&repo, &["checkout", "--quiet", "-b", "feature"]);
    fs::write(repo.join("tracked"), "feature\n").expect("feature");
    git(&repo, &["add", "tracked"]);
    commit(&repo, "feature");
    fs::write(root.path().join("menda.conf"),"default_workspace_mode worktree\ndefault_base_branch main\nworktree_directory forbidden-worktrees\nagent codex command /missing/codex\n").expect("legacy config");
    let mut store = Store::open(&root.path().join("menda.db")).expect("DB");
    let task = save(&mut store, &repo, "create");
    (root, store, repo, task)
}
fn commit(repo: &Path, message: &str) {
    git(
        repo,
        &[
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
            "-m",
            message,
        ],
    );
}
fn start(store: &mut Store, task: &Todo, choice: Choice) -> Result<ResponseBody, Fault> {
    store.preparation_request(&request(
        "start",
        Operation::Start {
            consent: false,
            id: task.id.clone(),
            expected_revision: task.revision,
            scenario: crate::core::workflow::Scenario::Happy,
            choice,
        },
    ))
}
fn dirty(repo: &Path) {
    fs::write(repo.join("tracked"), b"staged\0binary\n").expect("staged binary");
    git(repo, &["add", "tracked"]);
    fs::write(repo.join("tracked"), b"unstaged\0binary\n").expect("unstaged binary");
    fs::write(repo.join("untracked"), b"original untracked\0\xff").expect("untracked bytes");
}
fn counts(store: &Store) -> i64 {
    store
        .connection
        .query_row("SELECT count(*) FROM workspace_reservations", [], |r| {
            r.get(0)
        })
        .expect("reservations")
}
#[test]
fn current_default_ignores_legacy_worktree_base_and_retains_dirty_initial_evidence() {
    let (root, mut store, repo, task) = fixture();
    dirty(&repo);
    let refs = git(&repo, &["for-each-ref"]);
    let head = text(&repo, &["rev-parse", "HEAD"]);
    let status = git(&repo, &["status", "--porcelain=v1", "-z"]);
    let staged = git(&repo, &["diff", "--cached", "--binary"]);
    let unstaged = git(&repo, &["diff", "--binary"]);
    let response = start(&mut store, &task, Choice::Current).expect("Current Start");
    let prepared = mutation(response.clone());
    let checkout = prepared.checkout.as_ref().expect("checkout");
    assert_eq!(checkout.branch, "feature");
    assert_eq!(checkout.starting_commit, head);
    assert!(matches!(checkout.state, State::Ready));
    assert!(checkout.preparation_completed_at.is_some());
    assert_eq!(
        checkout.workspace.path,
        repo.canonicalize().expect("canonical")
    );
    assert!(
        prepared.managed.is_none() && prepared.execution.is_none() && prepared.workflow.is_none()
    );
    assert_eq!(prepared.status, TodoStatus::Blocked);
    assert_eq!(
        fs::read(checkout.baseline.directory.join("status.z")).expect("initial status"),
        status
    );
    assert_eq!(
        fs::read(checkout.baseline.directory.join("staged.patch")).expect("staged evidence"),
        staged
    );
    assert_eq!(
        fs::read(checkout.baseline.directory.join("unstaged.patch")).expect("unstaged evidence"),
        unstaged
    );
    let hashes: serde_json::Value = serde_json::from_slice(
        &fs::read(checkout.baseline.directory.join("untracked-hashes.json"))
            .expect("hash evidence"),
    )
    .expect("hash JSON");
    assert_eq!(hashes[0]["path"], "untracked");
    assert!(hashes[0]["git_blob_hash"].as_str().expect("hash").len() >= 40);
    assert_eq!(git(&repo, &["for-each-ref"]), refs);
    assert_eq!(git(&repo, &["status", "--porcelain=v1", "-z"]), status);
    assert_eq!(git(&repo, &["diff", "--cached", "--binary"]), staged);
    assert_eq!(git(&repo, &["diff", "--binary"]), unstaged);
    assert!(!root.path().join("forbidden-worktrees").exists());
    assert_eq!(counts(&store), 1);
    assert_eq!(
        start(&mut store, &task, Choice::Current).expect("replay"),
        response
    );
    drop(store);
    let reopened = Store::open(&root.path().join("menda.db")).expect("restart");
    assert_eq!(
        todo(&reopened.connection, &task.id)
            .expect("retained")
            .checkout,
        prepared.checkout
    );
    assert_eq!(git(&repo, &["for-each-ref"]), refs);
}
#[test]
fn new_branch_uses_current_head_and_same_checkout_preserving_staged_unstaged_and_untracked() {
    let (_root, mut store, repo, task) = fixture();
    dirty(&repo);
    let initial = crate::checkout::capture(&repo).expect("baseline");
    let head = text(&repo, &["rev-parse", "HEAD"]);
    let main = text(&repo, &["rev-parse", "main"]);
    assert_ne!(head, main);
    let response = start(
        &mut store,
        &task,
        Choice::NewBranch {
            name: "new/topic".into(),
        },
    )
    .expect("New Start");
    let saved = mutation(response.clone());
    let checkout = saved.checkout.as_ref().expect("checkout");
    assert!(
        matches!(checkout.state, State::Ready),
        "{:?}",
        checkout.state
    );
    assert_eq!(checkout.starting_commit, head);
    assert_eq!(text(&repo, &["branch", "--show-current"]), "new/topic");
    assert_eq!(text(&repo, &["rev-parse", "HEAD"]), head);
    assert_eq!(crate::checkout::capture(&repo).expect("preserved"), initial);
    assert_eq!(
        checkout.workspace.path,
        repo.canonicalize().expect("same checkout")
    );
    assert_eq!(
        text(&repo, &["worktree", "list", "--porcelain"])
            .matches("worktree ")
            .count(),
        1
    );
    assert!(checkout.preparation_completed_at.is_some());
    assert_eq!(
        start(
            &mut store,
            &task,
            Choice::NewBranch {
                name: "new/topic".into()
            }
        )
        .expect("same request"),
        response
    );
    assert_eq!(
        store
            .preparation_request(&request(
                "again",
                Operation::Start {
                    consent: false,
                    id: task.id,
                    expected_revision: saved.revision,
                    scenario: crate::core::workflow::Scenario::Happy,
                    choice: Choice::NewBranch {
                        name: "other".into()
                    }
                }
            ))
            .expect_err("already started")
            .code,
        "invalid_state"
    );
}
#[test]
fn unsupported_or_invalid_choices_and_stale_revisions_fail_before_any_reservation_or_git_mutation()
{
    for choice in [
        Choice::Worktree,
        Choice::NewBranch {
            name: String::new(),
        },
        Choice::NewBranch {
            name: "bad name".into(),
        },
        Choice::NewBranch {
            name: "feature".into(),
        },
        Choice::NewBranch {
            name: "feature/sub".into(),
        },
        Choice::NewBranch {
            name: "prefix".into(),
        },
    ] {
        let (_root, mut store, repo, task) = fixture();
        git(&repo, &["branch", "prefix/sub"]);
        let refs = git(&repo, &["for-each-ref"]);
        let status = git(&repo, &["status", "--porcelain=v1", "-z"]);
        assert!(start(&mut store, &task, choice).is_err());
        assert_eq!(counts(&store), 0);
        assert_eq!(git(&repo, &["for-each-ref"]), refs);
        assert_eq!(git(&repo, &["status", "--porcelain=v1", "-z"]), status);
    }
    let (_root, mut store, repo, mut task) = fixture();
    task.revision = 0;
    assert_eq!(
        start(&mut store, &task, Choice::Current)
            .expect_err("stale")
            .code,
        "stale_revision"
    );
    assert_eq!(counts(&store), 0);
    git(&repo, &["checkout", "--quiet", "--detach"]);
    task.revision = 1;
    assert!(start(&mut store, &task, Choice::Current).is_err());
    assert_eq!(counts(&store), 0);
}
#[test]
fn canonical_checkout_aliases_conflict_but_a_separate_linked_checkout_can_be_reserved() {
    let (root, mut store, repo, task) = fixture();
    let saved = mutation(start(&mut store, &task, Choice::Current).expect("first"));
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&repo, &alias).expect("alias");
    let other = save(&mut store, &alias.join("."), "other");
    assert_eq!(
        start(&mut store, &other, Choice::Current)
            .expect_err("same checkout conflict")
            .code,
        "request_id_conflict"
    );
    let alias_start = request(
        "alias-start",
        Operation::Start {
            consent: false,
            id: other.id,
            expected_revision: other.revision,
            scenario: crate::core::workflow::Scenario::Happy,
            choice: Choice::Current,
        },
    );
    assert_eq!(
        store
            .preparation_request(&alias_start)
            .expect_err("alias ownership")
            .code,
        "workspace_conflict"
    );
    let linked = root.path().join("linked");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "linked-branch",
            linked.to_str().expect("path"),
            "HEAD",
        ],
    );
    let linked_task = save(&mut store, &linked, "linked");
    let linked_task = mutation(
        store
            .preparation_request(&request(
                "linked-start",
                Operation::Start {
                    consent: false,
                    id: linked_task.id,
                    expected_revision: linked_task.revision,
                    scenario: crate::core::workflow::Scenario::Happy,
                    choice: Choice::Current,
                },
            ))
            .expect("separate checkout"),
    );
    assert_ne!(
        linked_task.checkout.expect("linked").git_directory,
        saved.checkout.expect("main").git_directory
    );
    assert_eq!(counts(&store), 2);
}
#[test]
fn cancel_requires_persisted_completion_and_releases_without_touching_any_source_changes() {
    let (root, mut store, repo, task) = fixture();
    dirty(&repo);
    let saved = mutation(
        start(
            &mut store,
            &task,
            Choice::NewBranch {
                name: "new/retained".into(),
            },
        )
        .expect("prepare"),
    );
    let initial = crate::checkout::capture(&repo).expect("dirty capture");
    git(&repo, &["symbolic-ref", "HEAD", "refs/heads/feature"]);
    store
        .reconcile_checkouts()
        .expect("external branch observation");
    let blocked = todo(&store.connection, &task.id).expect("blocked");
    assert!(
        blocked
            .checkout
            .as_ref()
            .expect("record")
            .preparation_completed_at
            .is_some()
    );
    let refs = git(&repo, &["for-each-ref"]);
    let cancel = request(
        "cancel",
        Operation::Cancel {
            id: task.id.clone(),
            expected_revision: blocked.revision,
        },
    );
    let response = store
        .preparation_request(&cancel)
        .expect("safe Cancel without Git operations");
    assert_eq!(mutation(response.clone()).status, TodoStatus::Cancelled);
    assert_eq!(counts(&store), 0);
    assert_eq!(store.preparation_request(&cancel).expect("retry"), response);
    assert_eq!(git(&repo, &["for-each-ref"]), refs);
    assert_eq!(
        crate::checkout::capture(&repo).expect("all contents retained"),
        initial
    );
    drop(store);
    let reopened = Store::open(&root.path().join("menda.db")).expect("restart");
    assert_eq!(
        todo(&reopened.connection, &task.id)
            .expect("terminal preserved")
            .status,
        TodoStatus::Cancelled
    );
    assert!(
        saved
            .checkout
            .expect("new branch proof")
            .preparation_completed_at
            .is_some()
    );
}
#[test]
fn interrupted_new_intent_is_never_adopted_or_retried_even_when_branch_was_created() {
    for branch_created in [false, true] {
        let (root, mut store, repo, task) = fixture();
        if branch_created {
            store.connection.execute_batch("CREATE TRIGGER fail_finish BEFORE INSERT ON events WHEN NEW.event_type='CheckoutPreparationFinished' BEGIN SELECT RAISE(ABORT,'final transaction interrupted'); END;").expect("fault injection");
            assert_eq!(
                start(
                    &mut store,
                    &task,
                    Choice::NewBranch {
                        name: "new/uncertain".into()
                    }
                )
                .expect_err("interrupted finalization")
                .code,
                "storage_error"
            );
            store
                .connection
                .execute_batch("DROP TRIGGER fail_finish")
                .expect("remove fault");
        } else {
            let captured = crate::checkout::capture(&repo).expect("capture");
            let observed = crate::checkout::inspect(repo.to_str().expect("repo")).expect("inspect");
            let token = uuid::Uuid::new_v4().to_string();
            let baseline = crate::checkout::retain(root.path(), &task.id, &token, &captured)
                .expect("initial evidence");
            let checkout = crate::core::checkout::Checkout {
                owner: task.id.clone(),
                token: token.clone(),
                repository: observed.repository.clone(),
                workspace: observed.workspace.clone(),
                git_directory: observed.git_directory,
                original_branch: observed.branch,
                branch: "new/uncertain".into(),
                starting_commit: observed.commit,
                choice: Choice::NewBranch {
                    name: "new/uncertain".into(),
                },
                effective: task.planned.clone().expect("planned"),
                baseline,
                state: State::Intent,
                preparation_completed_at: None,
            };
            store
                .connection
                .execute(
                    "UPDATE todos SET status='blocked',checkout=?1,revision=2 WHERE id=?2",
                    params![serde_json::to_string(&checkout).expect("record"), task.id],
                )
                .expect("intent");
            store.connection.execute("INSERT INTO workspace_reservations(workstream_id,repository,branch,path,token) VALUES(?1,?2,?3,?4,?5)",params![task.id,serde_json::to_string(&observed.repository).expect("repo"),checkout.branch,checkout.workspace.path.to_string_lossy(),token]).expect("reserve");
            let operation = Operation::Start {
                consent: false,
                id: task.id.clone(),
                expected_revision: 1,
                scenario: crate::core::workflow::Scenario::Happy,
                choice: Choice::NewBranch {
                    name: "new/uncertain".into(),
                },
            };
            store.connection.execute("INSERT INTO provisioning_requests(request_id,operation,workstream_id) VALUES('start',?1,?2)",params![serde_json::to_string(&operation).expect("operation"),task.id]).expect("receipt");
        }
        let refs = git(&repo, &["for-each-ref"]);
        let branch = text(&repo, &["branch", "--show-current"]);
        drop(store);
        let mut reopened = Store::open(&root.path().join("menda.db")).expect("restart");
        let blocked = todo(&reopened.connection, &task.id).expect("blocked");
        assert!(matches!(
            blocked.checkout.as_ref().expect("checkout").state,
            State::Blocked { .. }
        ));
        assert!(
            blocked
                .checkout
                .as_ref()
                .expect("proof")
                .preparation_completed_at
                .is_none()
        );
        assert_eq!(counts(&reopened), 1);
        let response = start(
            &mut reopened,
            &task,
            Choice::NewBranch {
                name: "new/uncertain".into(),
            },
        )
        .expect("fenced replay");
        assert!(
            mutation(response)
                .checkout
                .expect("fenced")
                .preparation_completed_at
                .is_none()
        );
        assert_eq!(
            reopened
                .preparation_request(&request(
                    "cancel",
                    Operation::Cancel {
                        id: task.id.clone(),
                        expected_revision: blocked.revision
                    }
                ))
                .expect_err("cannot release ambiguity")
                .code,
            "checkout_uncertain"
        );
        assert_eq!(git(&repo, &["for-each-ref"]), refs);
        assert_eq!(text(&repo, &["branch", "--show-current"]), branch);
        assert_eq!(counts(&reopened), 1);
    }
}
#[test]
fn over_limit_untracked_evidence_fails_before_switch_and_symlink_hashing_does_not_follow_target() {
    let (root, mut store, repo, task) = fixture();
    fs::write(repo.join("large"), vec![b'x'; 1024 * 1024 + 1]).expect("large");
    let refs = git(&repo, &["for-each-ref"]);
    assert_eq!(
        start(
            &mut store,
            &task,
            Choice::NewBranch {
                name: "never-created".into()
            }
        )
        .expect_err("over limit")
        .code,
        "initial_changes"
    );
    assert_eq!(git(&repo, &["for-each-ref"]), refs);
    assert_eq!(counts(&store), 0);
    fs::remove_file(repo.join("large")).expect("test-owned oversized file");
    let outside = root.path().join("outside-large");
    fs::write(&outside, vec![b'x'; 1024 * 1024 + 1]).expect("outside");
    std::os::unix::fs::symlink(&outside, repo.join("outside-link")).expect("untracked link");
    let prepared =
        mutation(start(&mut store, &task, Choice::Current).expect("hash link text without target"));
    let manifest: serde_json::Value = serde_json::from_slice(
        &fs::read(
            prepared
                .checkout
                .expect("checkout")
                .baseline
                .directory
                .join("untracked-hashes.json"),
        )
        .expect("hashes"),
    )
    .expect("JSON");
    assert_eq!(manifest[0]["kind"], "symlink");
}
#[test]
fn unborn_checkout_can_be_saved_but_cannot_start() {
    let root = tempfile::tempdir().expect("isolated");
    let repo = root.path().join("repo");
    fs::create_dir(&repo).expect("repo");
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    let mut store = Store::open(&root.path().join("menda.db")).expect("DB");
    let task = save(&mut store, &repo, "create");
    assert!(start(&mut store, &task, Choice::Current).is_err());
    assert_eq!(counts(&store), 0);
}

#[test]
fn cancel_is_atomic_and_old_retries_cannot_release_the_next_owner() {
    let (_root, mut store, repo, task) = fixture();
    let prepared =
        mutation(start(&mut store, &task, Choice::Current).expect("Current preparation"));
    let cancel = request(
        "cancel",
        Operation::Cancel {
            id: task.id.clone(),
            expected_revision: prepared.revision,
        },
    );
    store.connection.execute_batch("CREATE TRIGGER fail_cancel BEFORE INSERT ON events WHEN NEW.event_type='CheckoutCancelled' BEGIN SELECT RAISE(ABORT,'cancel event failed'); END;").expect("inject cancel failure");
    assert_eq!(
        store
            .preparation_request(&cancel)
            .expect_err("cancel rollback")
            .code,
        "storage_error"
    );
    assert_eq!(counts(&store), 1);
    assert_eq!(
        todo(&store.connection, &task.id)
            .expect("owner retained")
            .status,
        TodoStatus::Blocked
    );
    store
        .connection
        .execute_batch("DROP TRIGGER fail_cancel")
        .expect("remove fault");
    let acknowledgement = store
        .preparation_request(&cancel)
        .expect("successful cancel");
    let cancelled = mutation(acknowledgement.clone());
    assert_eq!(cancelled.status, TodoStatus::Cancelled);
    assert_eq!(counts(&store), 0);
    let next = save(&mut store, &repo, "next-owner");
    store
        .preparation_request(&request(
            "next-start",
            Operation::Start {
                consent: false,
                id: next.id.clone(),
                expected_revision: next.revision,
                scenario: crate::core::workflow::Scenario::Happy,
                choice: Choice::Current,
            },
        ))
        .expect("next owner can prepare");
    assert_eq!(counts(&store), 1);
    assert_eq!(
        store
            .preparation_request(&cancel)
            .expect("old acknowledgement"),
        acknowledgement
    );
    assert_eq!(counts(&store), 1);
    assert_eq!(
        store
            .preparation_request(&request(
                "cancel-again",
                Operation::Cancel {
                    id: task.id,
                    expected_revision: cancelled.revision
                }
            ))
            .expect_err("already final")
            .code,
        "invalid_state"
    );
    assert_eq!(counts(&store), 1);
}
#[test]
fn preparation_cancel_rejects_any_execution_history() {
    let (_root, mut store, _repo, task) = fixture();
    let prepared = mutation(start(&mut store, &task, Choice::Current).expect("prepared"));
    store.connection.execute("INSERT INTO attempts(id,workstream_id,step,pass,attempt_number,session_id,started_at) VALUES('history',?1,'\"plan\"',1,1,'test-history',1)",[&task.id]).expect("retained history fixture");
    assert_eq!(
        store
            .preparation_request(&request(
                "cancel",
                Operation::Cancel {
                    id: task.id,
                    expected_revision: prepared.revision
                }
            ))
            .expect_err("history forbids narrow preparation release")
            .code,
        "checkout_uncertain"
    );
    assert_eq!(counts(&store), 1);
}

#[test]
fn legacy_prepared_records_never_gain_native_execution_after_restart_or_start_retry() {
    let (root, mut store, repo, task) = fixture();
    let prepared = mutation(start(&mut store, &task, Choice::Current).expect("legacy preparation"));
    assert!(prepared.production.is_none() && prepared.workflow.is_none());
    drop(store);
    let mut reopened = Store::open(&root.path().join("menda.db"))
        .expect("restart with missing provider remains readable");
    assert!(
        reopened
            .execution_job(None, crate::core::execution::Update::Inspect)
            .expect("no native dispatch")
            .is_none()
    );
    let response = reopened.handle(&request(
        "authorized-retry-on-legacy",
        Operation::Start {
            consent: true,
            id: task.id.clone(),
            expected_revision: prepared.revision,
            scenario: crate::core::workflow::Scenario::Happy,
            choice: Choice::Current,
        },
    ));
    assert_eq!(
        response
            .expect_err("preparation is not execution authorization")
            .code,
        "invalid_state"
    );
    let recovered = todo(&reopened.connection, &task.id).expect("retained preparation");
    assert!(recovered.production.is_none() && recovered.workflow.is_none());
    let count: i64 = reopened
        .connection
        .query_row("SELECT count(*) FROM executions", [], |r| r.get(0))
        .expect("no invocations");
    assert_eq!(count, 0);
    assert_eq!(text(&repo, &["branch", "--show-current"]), "feature");
}

#[test]
fn fresh_review_prompt_contains_selected_command_evidence_but_no_implementation_conversation() {
    use crate::core::execution::{Execution, Phase, Spec};
    use crate::core::outcomes::{Implementation, Plan, Verification};
    let (root, mut store, repo, task) = fixture();
    fs::write(repo.join("user.txt"), b"original user bytes").expect("initial untracked");
    let mut prepared =
        mutation(start(&mut store, &task, Choice::Current).expect("test preparation"));
    let checkout = prepared.checkout.as_ref().expect("checkout");
    let captured =
        crate::snapshots::capture(&repo, &checkout.starting_commit).expect("source versions");
    let initial =
        crate::snapshots::retain(root.path(), &task.id, None, &captured).expect("initial");
    fs::write(repo.join("user.txt"), b"task changed untracked content").expect("task edit");
    let current =
        crate::snapshots::capture(&repo, &checkout.starting_commit).expect("current versions");
    let input = crate::snapshots::retain(root.path(), &task.id, Some(initial.id.clone()), &current)
        .expect("review input");
    let mut workflow = crate::core::workflow::Workflow::new_production(checkout.effective.clone());
    workflow.plan = Some(Plan {
        plan: vec!["Plan".into()],
        acceptance_criteria: vec!["Tests pass".into()],
        exclusions: vec!["No unrelated work".into()],
        verification_requirements: vec!["Run tests".into()],
        assignment: "Scoped assignment".into(),
    });
    workflow.implementation = Some(Implementation {
        summary: "Visible implementation summary".into(),
        files_changed: vec![],
        verification: Verification {
            checks: vec![],
            gaps: vec!["Visible verification gap".into()],
        },
    });
    prepared.workflow = Some(workflow);
    let artifacts = root.path().join("selected-implementation-evidence");
    fs::create_dir(&artifacts).expect("test log directory");
    fs::write(artifacts.join("stdout.log"),format!("{}\n{}\n",serde_json::json!({"type":"item.completed","item":{"type":"agent_message","text":"PRIVATE IMPLEMENTATION CONVERSATION"}}),serde_json::json!({"type":"item.completed","item":{"type":"command_execution","command":"python3 -m unittest","exit_code":0,"aggregated_output":"Actual selected command output"}}))).expect("native event fixture");
    prepared.execution = Some(Execution {
        id: "implementation-evidence-id".into(),
        workstream_id: task.id.clone(),
        launch_token: "test-token".into(),
        fixture: false,
        scenario: None,
        contract: Default::default(),
        native_result: None,
        spec: Spec {
            executable: "/never-spawned".into(),
            arguments: vec![],
            directory: repo,
            prompt: "PRIVATE IMPLEMENTATION PROMPT".into(),
            timeout_seconds: 1,
            output_limit: 1024,
            artifacts,
            permission: "test-only record".into(),
        },
        phase: Phase::Finished {
            success: true,
            stopped: true,
            reason: "recorded".into(),
            exit_code: Some(0),
        },
        process: None,
        cancellation_requested: false,
        intended_at: 1,
        finished_at: Some(2),
    });
    let prompt = super::production::prompt::build(
        &prepared,
        crate::core::workflow::Step::Review,
        &current,
        &initial,
        Some(&input),
    )
    .expect("fresh selected handoff");
    for expected in [
        "Scoped assignment",
        "Visible implementation summary",
        "Visible verification gap",
        "Actual selected command output",
        "implementation-evidence-id",
    ] {
        assert!(prompt.contains(expected), "missing handoff {expected}");
    }
    let handoff: serde_json::Value =
        serde_json::from_str(prompt.split_once("\n\n").expect("structured handoff").1)
            .expect("handoff JSON");
    let requirements = &handoff["requirements"];
    let archive = |key: &str| -> crate::core::snapshot::Snapshot {
        let manifest = requirements[key]["manifest"]
            .as_str()
            .expect("manifest path");
        serde_json::from_slice(&fs::read(manifest).expect("read-only retained manifest"))
            .expect("canonical snapshot")
    };
    let original = archive("initial_snapshot");
    let reviewed = archive("review_input_snapshot");
    let change = requirements["task_delta"]["untracked"]
        .as_array()
        .expect("untracked delta")
        .iter()
        .find(|v| v["path"] == "user.txt")
        .expect("overwritten untracked file");
    let before = change["before"]["blob"].as_str().expect("original blob");
    let after = change["after"]["blob"].as_str().expect("task blob");
    assert_ne!(before, after);
    assert_eq!(
        crate::snapshots::read(&original, before).expect("retrieve original"),
        b"original user bytes"
    );
    assert_eq!(
        crate::snapshots::read(&reviewed, after).expect("retrieve task bytes"),
        b"task changed untracked content"
    );
    assert!(!prompt.contains("PRIVATE IMPLEMENTATION CONVERSATION"));
    assert!(!prompt.contains("PRIVATE IMPLEMENTATION PROMPT"));
}
