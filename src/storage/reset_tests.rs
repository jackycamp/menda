use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

use super::*;
#[cfg(feature = "desktop")]
use crate::core::execution::Connection;
use crate::core::execution::{Execution, Phase, ProcessIdentity, Rewind, Update};
use crate::core::task_report::{Report, Status};
use crate::recovery::{Step, check_and_clean};

fn request(id: &str, operation: Operation) -> Request {
    Request {
        version: crate::ipc::VERSION,
        request_id: id.into(),
        operation,
    }
}

fn git(repo: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .expect("fixture Git");
    assert!(output.status.success(), "fixture Git failed: {args:?}");
    String::from_utf8(output.stdout)
        .expect("UTF-8 Git output")
        .trim()
        .to_owned()
}

struct Fixture {
    _root: tempfile::TempDir,
    repo: PathBuf,
    store: Store,
    project_repo: String,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("isolated application and repository");
        let repo = root.path().join("repo");
        fs::create_dir(&repo).expect("repo");
        git(&repo, &["init", "--quiet", "--initial-branch=main"]);
        git(&repo, &["commit", "--quiet", "--allow-empty", "-m", "base"]);
        let repo = repo.canonicalize().expect("canonical repository");
        let mut store = Store::open(&root.path().join("db")).expect("database");
        store.config.codex.command = "/bin/sh".into();
        Self {
            project_repo: repo.to_string_lossy().into_owned(),
            _root: root,
            repo,
            store,
        }
    }

    fn task(&mut self, title: &str) -> Todo {
        let ResponseBody::Mutation { change, .. } = self
            .store
            .handle(&request(
                &format!("create-{title}"),
                Operation::CreateTodo {
                    draft: TodoDraft {
                        repo_path: self.project_repo.clone(),
                        base_branch: None,
                        title: title.into(),
                        objective: "Check Reset".into(),
                        acceptance: String::new(),
                    },
                },
            ))
            .expect("save task")
        else {
            panic!("saved task")
        };
        change.todo
    }

    fn run(&mut self, task: &Todo, key: &str) -> Result<Execution, Fault> {
        let current = todo(&self.store.connection, &task.id)?;
        self.store.handle(&request(
            key,
            Operation::Run {
                id: task.id.clone(),
                expected_revision: current.revision,
                prompt: "Change the repository".into(),
            },
        ))?;
        Ok(todo(&self.store.connection, &task.id)?
            .execution
            .expect("queued run"))
    }

    fn update(&mut self, run: &Execution, update: Update) -> Execution {
        self.store
            .execution_job(Some(&run.id), update)
            .expect("saved update")
            .expect("saved run")
    }

    /// Records a started run whose process group is `group`.
    fn started(&mut self, task: &Todo, key: &str, group: u32) -> Execution {
        let run = self.run(task, key).expect("accepted run");
        let start = crate::recovery::start_point(&self.repo).expect("start point");
        self.update(&run, Update::StartPoint(start));
        self.update(
            &run,
            Update::Started(ProcessIdentity {
                pid: group,
                group,
                start_observation: "test".into(),
            }),
        )
    }

    fn lost(&mut self, run: &Execution) -> Execution {
        self.update(
            run,
            Update::Finished {
                success: false,
                stopped: false,
                reason: "Connection to the agent was lost.".into(),
                exit_code: None,
            },
        )
    }

    fn summary(&self, task: &Todo) -> crate::core::execution::Summary {
        let mut saved = todo(&self.store.connection, &task.id).expect("saved task");
        saved.project_run();
        saved.latest_run.expect("run summary")
    }

    fn reset(&mut self, task: &Todo, run: &Execution, key: &str) -> Result<ResponseBody, Fault> {
        let reset = request(
            key,
            Operation::ResetRun {
                id: task.id.clone(),
                execution_id: run.id.clone(),
            },
        );
        match self.store.reset_plan(&reset)? {
            Step::Replay(body) => Ok(body),
            Step::Check(plan) => {
                let cleanup = check_and_clean(&plan)?;
                self.store.reset_commit(&reset, &plan, cleanup)
            }
        }
    }
}

/// A process group that existed and stopped. The test reaps it, so no member remains.
fn stopped_group() -> u32 {
    let mut child = std::process::Command::new("/bin/sleep")
        .arg("60")
        .process_group(0)
        .spawn()
        .expect("test-owned process");
    let group = child.id();
    child.kill().expect("stop test-owned process");
    child.wait().expect("reap test-owned process");
    group
}

struct LiveGroup(std::process::Child);
impl LiveGroup {
    fn new() -> Self {
        Self(
            std::process::Command::new("/bin/sleep")
                .arg("60")
                .process_group(0)
                .spawn()
                .expect("test-owned process"),
        )
    }
}
impl Drop for LiveGroup {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn observation_failures_persist_and_reach_the_task_summary() {
    let mut fixture = Fixture::new();
    let task = fixture.task("Observed");
    let run = fixture.started(&task, "run", stopped_group());
    #[cfg(feature = "desktop")]
    assert_eq!(fixture.summary(&task).connection(), Connection::Healthy);
    assert!(fixture.summary(&task).start_recorded);
    fixture.update(&run, Update::Observation { failures: 3 });
    let summary = fixture.summary(&task);
    assert_eq!(summary.observation_failures, 3);
    #[cfg(feature = "desktop")]
    assert_eq!(summary.connection(), Connection::Retrying(3));
    fixture.update(&run, Update::Observation { failures: 5 });
    #[cfg(feature = "desktop")]
    assert_eq!(fixture.summary(&task).connection(), Connection::Lost);
    fixture.update(&run, Update::Observation { failures: 0 });
    #[cfg(feature = "desktop")]
    assert_eq!(fixture.summary(&task).connection(), Connection::Healthy);
    let saved = todo(&fixture.store.connection, &task.id)
        .expect("saved task")
        .execution
        .expect("run");
    assert!(saved.lead.expect("lead").start.is_some());
}

#[test]
fn records_without_the_new_fields_still_load() {
    let mut fixture = Fixture::new();
    let task = fixture.task("Old record");
    let run = fixture.started(&task, "run", stopped_group());
    let mut json = serde_json::to_value(&run).expect("record JSON");
    let record = json.as_object_mut().expect("record object");
    record.remove("observation_failures");
    record.remove("reset");
    record["lead"]
        .as_object_mut()
        .expect("lead object")
        .remove("start");
    let old: Execution = serde_json::from_value(json).expect("old record");
    assert_eq!(old.observation_failures, 0);
    assert_eq!(old.reset, None);
    let summary: crate::core::execution::Summary = serde_json::from_value(serde_json::json!({
        "id": "run", "phase": {"phase": "running"}, "cancellation_requested": false,
        "provider": "codex", "directory": "/tmp", "session_id": null
    }))
    .expect("old summary");
    #[cfg(feature = "desktop")]
    assert_eq!(summary.connection(), Connection::Healthy);
    #[cfg(feature = "desktop")]
    assert!(!summary.resettable());
    assert!(!summary.start_recorded);
}

#[test]
fn reset_stashes_rewinds_and_unfences_a_lost_run() {
    let mut fixture = Fixture::new();
    let task = fixture.task("Lost work");
    let sibling = fixture.task("Sibling");
    let start = git(&fixture.repo, &["rev-parse", "HEAD"]);
    let run = fixture.started(&task, "run", stopped_group());
    fixture.update(
        &run,
        Update::TaskReport(Report::Status(Status::Update("Half done.".into()))),
    );
    git(
        &fixture.repo,
        &["commit", "--quiet", "--allow-empty", "-m", "agent"],
    );
    let agent_head = git(&fixture.repo, &["rev-parse", "HEAD"]);
    fs::write(fixture.repo.join("agent.txt"), "partial\n").expect("agent change");
    fixture.lost(&run);
    #[cfg(feature = "desktop")]
    assert!(fixture.summary(&task).resettable());
    assert!(
        todo(&fixture.store.connection, &task.id)
            .expect("task")
            .task_report
            .is_some()
    );

    let fenced = fixture
        .run(&sibling, "fenced")
        .expect_err("fenced workspace");
    assert_eq!(fenced.code, "workspace_fenced");
    assert!(
        fenced
            .message
            .contains("Reset the run in task \"Lost work\" to start again."),
        "{}",
        fenced.message
    );

    let body = fixture.reset(&task, &run, "reset").expect("reset");
    let ResponseBody::Mutation { change, .. } = &body else {
        panic!("reset saves a change: {body:?}")
    };
    let summary = change.todo.latest_run.clone().expect("summary");
    assert!(summary.phase.stopped());
    #[cfg(feature = "desktop")]
    assert!(!summary.resettable());
    let reset = summary.reset.expect("recovery record");
    let stash = reset.stash.clone().expect("saved changes");
    assert_eq!(stash.message, format!("menda reset {}", run.id));
    assert_eq!(
        reset.rewind,
        Rewind::Rewound {
            previous_head: agent_head,
            previous_branch_tip: None,
        }
    );
    assert!(reset.describe().contains(&format!(
        "Changes saved in stash \"menda reset {}\"",
        run.id
    )));
    assert_eq!(git(&fixture.repo, &["rev-parse", "HEAD"]), start);
    assert!(!fixture.repo.join("agent.txt").exists());
    assert_eq!(change.todo.task_report, None);
    let Phase::Finished { reason, .. } = &summary.phase else {
        panic!("finished phase")
    };
    assert!(reason.contains("Run reset."), "{reason}");

    assert_eq!(
        fixture.reset(&task, &run, "reset").expect("replay"),
        body,
        "a repeated request returns the saved response"
    );
    assert_eq!(
        fixture
            .reset(&task, &run, "reset-again")
            .expect_err("already reset")
            .code,
        "invalid_state"
    );

    fixture
        .run(&sibling, "sibling")
        .expect("sibling runs again");
    let saved = todo(&fixture.store.connection, &task.id).expect("task");
    fixture
        .store
        .handle(&request(
            "delete",
            Operation::DeleteTodo {
                id: task.id.clone(),
                expected_revision: saved.revision,
            },
        ))
        .expect("a reset run no longer blocks deletion");
}

#[test]
fn reset_applies_to_an_interrupted_run_and_allows_a_new_run() {
    let mut fixture = Fixture::new();
    let task = fixture.task("Interrupted");
    let run = fixture.started(&task, "run", stopped_group());
    fixture.update(
        &run,
        Update::Interrupted {
            stopped: false,
            reason: "The daemon restarted.".into(),
        },
    );
    #[cfg(feature = "desktop")]
    assert!(fixture.summary(&task).resettable());
    let ResponseBody::Mutation { change, .. } = fixture.reset(&task, &run, "reset").expect("reset")
    else {
        panic!("reset saves a change")
    };
    let summary = change.todo.latest_run.expect("summary");
    assert_eq!(
        summary.reset.expect("recovery record").rewind,
        Rewind::AtStart
    );
    assert!(matches!(
        summary.phase,
        Phase::Interrupted { stopped: true, .. }
    ));
    fixture.run(&task, "again").expect("a new run starts");
}

#[test]
fn reset_refuses_runs_it_cannot_prove_or_does_not_own() {
    let mut fixture = Fixture::new();
    let task = fixture.task("Refusals");

    let queued = fixture.run(&task, "queued").expect("queued run");
    let error = fixture
        .reset(&task, &queued, "active")
        .expect_err("active run");
    assert_eq!(error.code, "invalid_state");
    let unproven = fixture.lost(&queued);
    assert_eq!(
        fixture
            .reset(&task, &unproven, "no-process")
            .expect_err("no recorded process")
            .code,
        "reset_unavailable"
    );
    fixture
        .store
        .connection
        .execute(
            "UPDATE executions SET record=json_set(record,'$.phase.stopped',json('true')) WHERE id=?1",
            [&queued.id],
        )
        .expect("release the unrecorded run");

    let live = LiveGroup::new();
    let run = fixture.started(&task, "run", live.0.id());
    fixture.lost(&run);
    fs::write(fixture.repo.join("user.txt"), "keep\n").expect("user change");
    let error = fixture.reset(&task, &run, "live").expect_err("live group");
    assert_eq!(error.code, "reset_refused");
    assert!(error.message.contains(&live.0.id().to_string()));
    assert!(
        fixture.repo.join("user.txt").exists(),
        "a refusal changes no file"
    );
    assert!(
        rustix::process::test_kill_process(
            rustix::process::Pid::from_raw(live.0.id() as i32).expect("pid")
        )
        .is_ok(),
        "Reset never signals"
    );

    let marker = fixture
        .repo
        .join(crate::runner::test_hooks::FAIL_OBSERVATION);
    fs::write(&marker, "").expect("test hook marker");
    assert_eq!(
        fixture
            .reset(&task, &run, "unverified")
            .expect_err("failed check")
            .code,
        "reset_unverified"
    );
    fs::remove_file(&marker).expect("remove marker");
    drop(live);

    let plan = match fixture
        .store
        .reset_plan(&request(
            "stale",
            Operation::ResetRun {
                id: task.id.clone(),
                execution_id: run.id.clone(),
            },
        ))
        .expect("plan")
    {
        Step::Check(plan) => plan,
        Step::Replay(_) => panic!("new request"),
    };
    fixture
        .store
        .connection
        .execute(
            "UPDATE executions SET record=json_set(record,'$.finished_at',1) WHERE id=?1",
            [&run.id],
        )
        .expect("change the run");
    let cleanup = check_and_clean(&plan).expect("cleanup");
    let error = fixture
        .store
        .reset_commit(
            &request(
                "stale",
                Operation::ResetRun {
                    id: task.id.clone(),
                    execution_id: run.id.clone(),
                },
            ),
            &plan,
            cleanup,
        )
        .expect_err("stale plan");
    assert_eq!(error.code, "stale_run");

    let other = fixture.task("Other");
    assert_eq!(
        fixture
            .reset(&other, &run, "foreign")
            .expect_err("foreign run")
            .code,
        "not_found"
    );
    fixture
        .store
        .connection
        .execute(
            "UPDATE executions SET record=json_set(record,'$.kind','interactive') WHERE id=?1",
            [&run.id],
        )
        .expect("mark interactive");
    assert_eq!(
        fixture
            .reset(&task, &run, "interactive")
            .expect_err("interactive run")
            .code,
        "invalid_state"
    );
    let error = fixture
        .store
        .handle(&request(
            "direct",
            Operation::ResetRun {
                id: task.id.clone(),
                execution_id: run.id.clone(),
            },
        ))
        .expect_err("the database alone cannot reset");
    assert_eq!(error.code, "internal_error");
}

#[test]
fn reset_of_a_normally_stopped_run_is_refused() {
    let mut fixture = Fixture::new();
    let task = fixture.task("Stopped");
    let run = fixture.started(&task, "run", stopped_group());
    fixture.update(
        &run,
        Update::Finished {
            success: true,
            stopped: true,
            reason: "Codex turn finished.".into(),
            exit_code: Some(0),
        },
    );
    #[cfg(feature = "desktop")]
    assert!(!fixture.summary(&task).resettable());
    assert_eq!(
        fixture
            .reset(&task, &run, "stopped")
            .expect_err("stopped run")
            .code,
        "invalid_state"
    );
}
