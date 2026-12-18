use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::params;

use super::store::{Store, counts, created_task, draft, request};
use crate::core::task::{ManualStatus, TaskStatus};
use crate::ipc::{Cursor, EVENT_BATCH, Operation, ResponseBody, TaskDraft};

#[test]
fn archived_ownership_is_opaque_in_snapshots_reads_replays_and_receipts() {
    use crate::ipc::EventPayload;

    let directory = tempfile::tempdir().expect("isolated database");
    let path = directory.path().join("db");
    let mut store = Store::open(&path).expect("store");
    let create = request(
        "save",
        Operation::CreateTodo {
            draft: draft(directory.path()),
        },
    );
    let ResponseBody::Mutation { change, cursor } = store.handle(&create).expect("new task") else {
        panic!("expected save receipt");
    };
    let id = &change.todo.id;
    assert_eq!(
        store
            .connection
            .query_row(
                "SELECT managed,checkout FROM tasks WHERE id=?1",
                [id],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                }
            )
            .expect("inspect new task"),
        (None, None)
    );
    let managed = serde_json::json!({"archive": [1, "old"]});
    let checkout = serde_json::json!({"unknown checkout kind": {"path": "/old/path"}});
    store
        .connection
        .execute(
            "UPDATE tasks SET managed=?1,checkout=?2 WHERE id=?3",
            params![managed.to_string(), checkout.to_string(), id],
        )
        .expect("archived database fields");
    store.connection.execute(
        "UPDATE events SET payload=json_set(payload,'$.todo.managed',json(?1),'$.todo.checkout',json(?2)) WHERE workstream_id=?3",
        params![managed.to_string(), checkout.to_string(), id],
    ).expect("historical event");
    store.connection.execute(
        "UPDATE requests SET response=json_set(response,'$.change.todo.managed',json(?1),'$.change.todo.checkout',json(?2)) WHERE request_id='save'",
        params![managed.to_string(), checkout.to_string()],
    ).expect("historical receipt");

    drop(store);
    let mut store = Store::open(&path).expect("reopen old task");
    let ResponseBody::Snapshot { todos, .. } = store
        .handle(&request("map", Operation::Snapshot))
        .expect("snapshot")
    else {
        panic!("expected snapshot");
    };
    let ResponseBody::Task { todo } = store
        .handle(&request("task", Operation::GetTodo { id: id.clone() }))
        .expect("task")
    else {
        panic!("expected task");
    };
    let ResponseBody::Mutation { change, .. } = store.handle(&create).expect("retry save") else {
        panic!("expected mutation");
    };
    let ResponseBody::Events { events, .. } = store
        .handle(&request(
            "watch",
            Operation::Subscribe {
                after: Some(Cursor {
                    sequence: 0,
                    ..cursor
                }),
            },
        ))
        .expect("replay events")
    else {
        panic!("expected events");
    };
    let EventPayload::Task(event) = &events[0].payload else {
        panic!("expected task event");
    };
    for record in [&todos[0], &todo, &change.todo, &event.todo] {
        let value = serde_json::to_value(record).expect("reply");
        assert_eq!(value["managed"], managed);
        assert_eq!(value["checkout"], checkout);
    }
}

#[test]
fn fresh_sessions_ignore_retired_ownership_and_use_the_registered_worktree() {
    use crate::core::{agent::Provider, task::output::FileOutput};

    let directory = tempfile::tempdir().expect("temporary data");
    let mut task_draft = draft(directory.path());
    let repository = PathBuf::from(&task_draft.repo_path);
    let linked = directory.path().join("linked");
    let git = |args: &[&str]| {
        let result = std::process::Command::new("git")
            .arg("-C")
            .arg(&repository)
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(args)
            .output()
            .expect("fixture Git operation");
        assert!(result.status.success(), "{args:?}: {:?}", result.stderr);
        result.stdout
    };
    git(&[
        "worktree",
        "add",
        "--quiet",
        "--detach",
        linked.to_str().expect("path"),
    ]);
    let original = linked.join("reported.txt");
    std::fs::write(&original, "local changes").expect("fixture file");
    let refs = git(&["show-ref"]);
    let worktrees = git(&["worktree", "list", "--porcelain"]);
    task_draft.repo_path = linked.to_string_lossy().into_owned();
    let path = directory.path().join("db");

    let mut store = Store::open(&path).expect("open database");
    let create = request("save", Operation::CreateTodo { draft: task_draft });
    let created = store
        .handle(&create)
        .expect("register linked worktree and save task");
    let ResponseBody::Mutation { change, .. } = &created else {
        panic!("expected saved task");
    };
    let id = &change.todo.id;
    let archived = serde_json::json!({"owner": "retired", "path": repository}).to_string();
    store
        .connection
        .execute(
            "UPDATE tasks SET managed=?1,checkout=?1 WHERE id=?2",
            params![archived, id],
        )
        .expect("record retired workspace metadata");
    store.connection.execute(
        "INSERT INTO provisioning_requests(request_id,operation,workstream_id) VALUES('start','{}',?1)",
        [id],
    ).expect("record retired request ID");
    drop(store);

    let mut store =
        Store::open(&path).expect("open database without reconciling retired workspace");
    assert_eq!(
        store.handle(&create).expect("replay the task save"),
        created
    );
    let ResponseBody::InteractiveLaunch {
        directory: workspace,
        ..
    } = store
        .handle(&request(
            "start",
            Operation::StartInteractive {
                parent_execution_id: None,
                owner_pid: std::process::id(),
                id: id.clone(),
                provider: Provider::Codex,
            },
        ))
        .expect("start in registered workspace")
    else {
        panic!("expected interactive launch");
    };
    assert_eq!(
        workspace,
        linked.canonicalize().expect("canonical worktree")
    );
    assert_eq!(
        store
            .connection
            .query_row("SELECT checkout FROM tasks WHERE id=?1", [id], |row| row
                .get::<_, String>(
                0
            ),)
            .expect("retained ownership metadata"),
        archived
    );
    let output = FileOutput::discover(&original, None).expect("file output in a linked worktree");
    output.verify().expect("resolve the recorded file output");
    assert_eq!(output.path(), workspace.join("reported.txt"));
    assert_eq!(
        std::fs::read_to_string(original).expect("retained source"),
        "local changes"
    );
    assert_eq!(git(&["show-ref"]), refs);
    assert_eq!(git(&["worktree", "list", "--porcelain"]), worktrees);
}

#[test]
fn a_session_task_request_without_instructions_keeps_its_receipt_json() {
    let operation = Operation::CreateTaskFromSession {
        execution_id: "run".into(),
        title: "Fix bug".into(),
        objective: String::new(),
    };
    assert_eq!(
        serde_json::to_string(&operation).expect("request JSON"),
        r#"{"kind":"create_task_from_session","execution_id":"run","title":"Fix bug"}"#
    );
}

#[test]
fn a_task_status_request_keeps_its_wire_json() {
    for (status, json) in [
        (
            Some(ManualStatus::Completed),
            r#"{"kind":"set_task_status","id":"task","expected_revision":3,"status":"completed"}"#,
        ),
        (
            None,
            r#"{"kind":"set_task_status","id":"task","expected_revision":3,"status":null}"#,
        ),
    ] {
        let operation = Operation::SetTaskStatus {
            id: "task".into(),
            expected_revision: 3,
            status,
        };
        assert_eq!(
            serde_json::to_string(&operation).expect("request JSON"),
            json
        );
        assert_eq!(
            serde_json::from_str::<Operation>(json).expect("parse request JSON"),
            operation
        );
    }
}

#[test]
fn a_manual_status_is_saved_replayed_refused_when_stale_and_cleared() {
    let directory = tempfile::tempdir().expect("temporary data");
    let path = directory.path().join("db");
    let mut store = Store::open(&path).expect("open database");
    let task = created_task(&mut store, "create", draft(directory.path()));
    let set = |id: &str, revision, status| {
        request(
            id,
            Operation::SetTaskStatus {
                id: task.id.clone(),
                expected_revision: revision,
                status,
            },
        )
    };
    let completed = set("complete", task.revision, Some(ManualStatus::Completed));
    let reply = store.handle(&completed).expect("set the status");
    let ResponseBody::Mutation { change, .. } = &reply else {
        panic!("expected a mutation");
    };
    assert_eq!(change.todo.manual_status, Some(ManualStatus::Completed));
    assert_eq!(change.todo.revision, task.revision + 1);
    assert_eq!(change.todo.status, TaskStatus::Todo);
    assert_eq!(counts(&store), (1, 1, 2, 2));
    assert_eq!(store.handle(&completed).expect("replay"), reply);
    assert_eq!(counts(&store), (1, 1, 2, 2), "a replay saves no event");

    drop(store);
    let mut store = Store::open(&path).expect("reopen database");
    let ResponseBody::Snapshot { todos, .. } = store
        .handle(&request("snapshot", Operation::Snapshot))
        .expect("snapshot")
    else {
        panic!("expected a snapshot");
    };
    assert_eq!(todos[0].manual_status, Some(ManualStatus::Completed));
    let read = |store: &mut Store| {
        let ResponseBody::Task { todo } = store
            .handle(&request(
                "get",
                Operation::GetTodo {
                    id: task.id.clone(),
                },
            ))
            .expect("read the task")
        else {
            panic!("expected a task");
        };
        *todo
    };
    let saved = read(&mut store);
    assert_eq!(saved.manual_status, Some(ManualStatus::Completed));

    let stale = store
        .handle(&set("stale", task.revision, Some(ManualStatus::Blocked)))
        .expect_err("stale revision");
    assert_eq!(
        (stale.code.as_str(), stale.message.as_str()),
        (
            "stale_revision",
            "The task changed. Choose its status again."
        )
    );
    assert_eq!(read(&mut store), saved, "a stale request changes nothing");
    assert_eq!(counts(&store), (1, 1, 2, 2));

    let ResponseBody::Mutation { change, .. } = store
        .handle(&set("automatic", saved.revision, None))
        .expect("clear the status")
    else {
        panic!("expected a mutation");
    };
    assert_eq!(change.todo.manual_status, None);
    assert_eq!(change.todo.revision, saved.revision + 1);
    assert_eq!(read(&mut store), change.todo);
    let column: Option<String> = store
        .connection
        .query_row(
            "SELECT manual_status FROM tasks WHERE id=?1",
            [&task.id],
            |row| row.get(0),
        )
        .expect("saved column");
    assert_eq!(column, None);
}

#[test]
fn every_manual_status_is_saved_and_read_back() {
    let directory = tempfile::tempdir().expect("temporary data");
    let mut store = Store::open(&directory.path().join("db")).expect("open database");
    let mut task = created_task(&mut store, "create", draft(directory.path()));
    for status in [
        ManualStatus::Idle,
        ManualStatus::Running,
        ManualStatus::Waiting,
        ManualStatus::Blocked,
        ManualStatus::Failed,
        ManualStatus::Completed,
        ManualStatus::Stopped,
    ] {
        let ResponseBody::Mutation { change, .. } = store
            .handle(&request(
                &format!("set-{status:?}"),
                Operation::SetTaskStatus {
                    id: task.id.clone(),
                    expected_revision: task.revision,
                    status: Some(status),
                },
            ))
            .expect("set the status")
        else {
            panic!("expected a mutation");
        };
        let ResponseBody::Task { todo } = store
            .handle(&request(
                &format!("get-{status:?}"),
                Operation::GetTodo {
                    id: task.id.clone(),
                },
            ))
            .expect("read the task")
        else {
            panic!("expected a task");
        };
        assert_eq!(todo.manual_status, Some(status));
        assert_eq!(*todo, change.todo);
        task = *todo;
    }
}

#[test]
fn reopen_replays_original_mutation_without_duplicate_events() {
    let directory = tempfile::tempdir().expect("temporary data");
    let path = directory.path().join("db");
    let create = request(
        "create-1",
        Operation::CreateTodo {
            draft: draft(directory.path()),
        },
    );
    let mut store = Store::open(&path).expect("open database");
    let first = store.handle(&create).expect("create Todo");
    assert_eq!(counts(&store), (1, 1, 1, 1));
    drop(store);
    let mut store = Store::open(&path).expect("reopen database");
    assert_eq!(store.handle(&create).expect("replay create"), first);
    assert_eq!(counts(&store), (1, 1, 1, 1));
    let conflict = request(
        "create-1",
        Operation::CreateTodo {
            draft: TaskDraft {
                title: "Changed".into(),
                ..draft(directory.path())
            },
        },
    );
    assert_eq!(
        store.handle(&conflict).expect_err("ID reused").code,
        "request_id_conflict"
    );
    assert_eq!(counts(&store), (1, 1, 1, 1));
    let wal: String = store
        .connection
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .expect("journal mode");
    assert_eq!(wal, "wal");
    assert_eq!(
        store
            .connection
            .pragma_query_value(None, "foreign_keys", |row| row.get::<_, u32>(0))
            .expect("foreign keys"),
        1
    );
}

#[test]
fn event_or_request_failure_rolls_back_all_state() {
    let directory = tempfile::tempdir().expect("temporary data");
    let mut store = Store::open(&directory.path().join("db")).expect("open database");
    for table in ["events", "requests"] {
        store.connection.execute_batch(&format!("CREATE TRIGGER fail_write BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;")).expect("inject write failure");
        let error = store
            .handle(&request(
                "create",
                Operation::CreateTodo {
                    draft: draft(directory.path()),
                },
            ))
            .expect_err("transaction fails");
        assert_eq!(error.code, "storage_error");
        assert_eq!(
            counts(&store),
            (0, 0, 0, 0),
            "failure in {table} must roll back project, Task, event and request"
        );
        store
            .connection
            .execute_batch("DROP TRIGGER fail_write")
            .expect("remove failure");
    }
    store
        .handle(&request(
            "create",
            Operation::CreateTodo {
                draft: draft(directory.path()),
            },
        ))
        .expect("same ID can be retried after rollback");
    assert_eq!(counts(&store), (1, 1, 1, 1));
}

#[test]
fn stale_update_changes_neither_todo_nor_project_and_success_can_be_retried() {
    let directory = tempfile::tempdir().expect("temporary data");
    let mut store = Store::open(&directory.path().join("db")).expect("open database");
    let ResponseBody::Mutation { change, .. } = store
        .handle(&request(
            "create",
            Operation::CreateTodo {
                draft: draft(directory.path()),
            },
        ))
        .expect("create")
    else {
        panic!("expected mutation")
    };
    let edited = TaskDraft {
        repo_path: draft(&directory.path().join("other")).repo_path,
        title: "Edited".into(),
        ..draft(directory.path())
    };
    let update = request(
        "edit",
        Operation::UpdateTodo {
            id: change.todo.id.clone(),
            expected_revision: 1,
            draft: edited.clone(),
        },
    );
    let updated = store.handle(&update).expect("update");
    assert_eq!(store.handle(&update).expect("retry"), updated);
    let stale = request(
        "stale",
        Operation::UpdateTodo {
            id: change.todo.id,
            expected_revision: 1,
            draft: TaskDraft {
                repo_path: "/must/not/be/created".into(),
                ..edited
            },
        },
    );
    assert_eq!(
        store.handle(&stale).expect_err("stale update").code,
        "stale_revision"
    );
    assert_eq!(counts(&store), (2, 1, 3, 2));
    let ResponseBody::Snapshot {
        todos,
        cursor,
        placements,
        ..
    } = store
        .handle(&request("snapshot", Operation::Snapshot))
        .expect("snapshot")
    else {
        panic!("expected snapshot")
    };
    assert_eq!(cursor.sequence, 3);
    let position = |target: crate::core::geom::Target| {
        placements
            .iter()
            .find(|p| p.target == target)
            .expect("saved position")
            .hex
    };
    assert_eq!(
        position(crate::core::geom::Target::Task {
            id: todos[0].id.clone()
        }),
        position(crate::core::geom::Target::Project {
            id: todos[0].project_id.clone()
        })
    );
    assert_eq!(todos[0].title, "Edited");
    assert_eq!(todos[0].revision, 2);
}

#[test]
fn snapshot_and_cursor_replay_produce_the_same_state_and_reset_unknown_cursors() {
    let directory = tempfile::tempdir().expect("temporary data");
    let mut store = Store::open(&directory.path().join("db")).expect("open database");
    let ResponseBody::Snapshot {
        cursor: initial, ..
    } = store
        .handle(&request("snapshot", Operation::Snapshot))
        .expect("snapshot")
    else {
        panic!("expected snapshot")
    };
    for i in 0..70 {
        store
            .handle(&request(
                &format!("create-{i}"),
                Operation::CreateTodo {
                    draft: draft(directory.path()),
                },
            ))
            .expect("create");
    }
    let ResponseBody::Events {
        events,
        cursor,
        more,
    } = store
        .handle(&request(
            "subscribe",
            Operation::Subscribe {
                after: Some(initial),
            },
        ))
        .expect("replay")
    else {
        panic!("expected events")
    };
    assert!(more);
    assert_eq!(events.len(), EVENT_BATCH);
    assert_eq!(cursor.sequence, EVENT_BATCH as i64);
    let ResponseBody::Events {
        events: tail,
        cursor,
        more,
    } = store
        .handle(&request(
            "subscribe",
            Operation::Subscribe {
                after: Some(cursor),
            },
        ))
        .expect("next page")
    else {
        panic!("expected events")
    };
    assert!(!more);
    assert_eq!(cursor.sequence, 70);
    let ResponseBody::Snapshot {
        todos,
        cursor: high,
        ..
    } = store
        .handle(&request("snapshot", Operation::Snapshot))
        .expect("snapshot")
    else {
        panic!("expected snapshot")
    };
    let replayed: Vec<_> = events
        .into_iter()
        .chain(tail)
        .map(|event| match event.payload {
            crate::ipc::EventPayload::Task(change) => change.todo,
            _ => panic!("expected Todo event"),
        })
        .collect();
    assert_eq!(replayed, todos);
    assert_eq!(cursor, high);
    for after in [
        Cursor {
            database_id: "foreign".into(),
            sequence: 0,
        },
        Cursor {
            sequence: 71,
            ..high
        },
    ] {
        assert!(matches!(
            store.handle(&request(
                "reset",
                Operation::Subscribe { after: Some(after) }
            )),
            Ok(ResponseBody::Snapshot { .. })
        ));
    }
}

fn seconds() -> i64 {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after 1970");
    i64::try_from(elapsed.as_secs()).expect("seconds fit in i64")
}

struct SavedEvent {
    kind: String,
    task: Option<String>,
    timestamp: i64,
    payload: String,
}

#[derive(Default)]
struct EventLog {
    seen: i64,
    events: Vec<SavedEvent>,
}

impl EventLog {
    fn collect(&mut self, store: &Store) {
        let mut statement = store
            .connection
            .prepare(
                "SELECT sequence,event_type,workstream_id,timestamp,payload FROM events
                 WHERE sequence>?1 ORDER BY sequence",
            )
            .expect("read events");
        let rows: Vec<(i64, SavedEvent)> = statement
            .query_map([self.seen], |row| {
                let event = SavedEvent {
                    kind: row.get(1)?,
                    task: row.get(2)?,
                    timestamp: row.get(3)?,
                    payload: row.get(4)?,
                };
                Ok((row.get(0)?, event))
            })
            .expect("query events")
            .collect::<Result<_, _>>()
            .expect("event rows");
        for (sequence, event) in rows {
            self.seen = sequence;
            self.events.push(event);
        }
    }

    fn call(&mut self, store: &mut Store, id: &str, operation: Operation) -> ResponseBody {
        let body = store.handle(&request(id, operation)).expect(id);
        self.collect(store);
        body
    }
}

// Any integer inside the clock window counts as a time.
fn normalized(text: &str, names: &[(String, &str)], times: &RangeInclusive<i64>) -> String {
    let mut text = text.to_owned();
    for (value, name) in names {
        text = text.replace(value.as_str(), name);
    }
    let mut result = String::new();
    let mut digits = String::new();
    for character in text.chars().chain(std::iter::once('\0')) {
        if character.is_ascii_digit() {
            digits.push(character);
            continue;
        }
        if digits.parse().is_ok_and(|number| times.contains(&number)) {
            result.push_str("<time>");
        } else {
            result.push_str(&digits);
        }
        digits.clear();
        if character != '\0' {
            result.push(character);
        }
    }
    result
}

fn legacy_run(store: &Store, task_id: &str, id: &str, lead: bool) {
    let repo: String = store
        .connection
        .query_row(
            "SELECT p.repo_path FROM projects p JOIN tasks t ON t.project_id=p.id WHERE t.id=?1",
            [task_id],
            |row| row.get(0),
        )
        .expect("project folder");
    let workspace =
        crate::core::exec::WorkspaceIdentity::read(std::path::Path::new(&repo)).expect("workspace");
    let mut record = serde_json::json!({
        "id": id, "workstream_id": task_id, "launch_token": "legacy-token", "fixture": !lead,
        "spec": {"executable": "/retired/provider", "directory": repo},
        "phase": {"phase": "running"}, "intended_at": 1, "finished_at": null,
    });
    if lead {
        record["lead"] =
            serde_json::json!({"provider": "codex", "workspace": workspace, "session_id": null});
    }
    store
        .connection
        .execute(
            "INSERT INTO executions(id,workstream_id,record,active) VALUES(?1,?2,?3,1)",
            params![id, task_id, record.to_string()],
        )
        .expect("legacy run");
}

#[test]
fn every_event_kind_keeps_its_saved_payload_json() {
    use crate::core::agent::Provider;
    use crate::core::exec::Attention;
    use crate::core::task::output::Output;
    use crate::core::task::plan::{Plan, Step, StepState};
    use crate::core::task::report::{Report, Status, StepReport, WorkflowReport};

    let started = seconds();
    let directory = tempfile::tempdir().expect("temporary data");
    let path = directory.path().join("db");
    let first_repo = draft(directory.path()).repo_path;
    let second_repo = draft(&directory.path().join("other")).repo_path;
    let mut store = Store::open(&path).expect("open database");
    let mut log = EventLog::default();

    let ResponseBody::Project { project, .. } = log.call(
        &mut store,
        "register",
        Operation::RegisterProject {
            repo_path: first_repo,
            name: Some("Fixture project".into()),
            hex: None,
        },
    ) else {
        panic!("expected a project");
    };
    let ResponseBody::Mutation { change, .. } = log.call(
        &mut store,
        "territory",
        Operation::CreateTerritoryTask {
            project_id: project.id.clone(),
            title: "Territory task".into(),
            objective: String::new(),
            hex: None,
        },
    ) else {
        panic!("expected a territory task");
    };
    let first = change.todo;
    let ResponseBody::Mutation { change, .. } = log.call(
        &mut store,
        "create",
        Operation::CreateTodo {
            draft: draft(directory.path()),
        },
    ) else {
        panic!("expected a task");
    };
    let second = change.todo;
    let ResponseBody::Mutation { change, .. } = log.call(
        &mut store,
        "move",
        Operation::UpdateTodo {
            id: second.id.clone(),
            expected_revision: second.revision,
            draft: TaskDraft {
                repo_path: second_repo,
                ..draft(directory.path())
            },
        },
    ) else {
        panic!("expected an update");
    };
    let (other_project, second) = (change.project, change.todo);
    let ResponseBody::Mutation { change, .. } = log.call(
        &mut store,
        "rename",
        Operation::RenameTodo {
            id: first.id.clone(),
            expected_revision: first.revision,
            title: "Renamed task".into(),
        },
    ) else {
        panic!("expected a rename");
    };
    let first = change.todo;
    let ResponseBody::InteractiveLaunch {
        execution_id: first_run,
        ..
    } = log.call(
        &mut store,
        "open",
        Operation::StartInteractive {
            parent_execution_id: None,
            owner_pid: std::process::id(),
            id: first.id.clone(),
            provider: Provider::Codex,
        },
    )
    else {
        panic!("expected a launch");
    };
    log.call(
        &mut store,
        "started",
        Operation::InteractiveStarted {
            execution_id: first_run.clone(),
            pid: std::process::id(),
        },
    );
    for (id, state) in [("identify", None), ("attention", Some(Attention::Working))] {
        log.call(
            &mut store,
            id,
            Operation::SessionEvent {
                provider_session_id: Some("01900000-0000-7000-8000-000000000002".into()),
                observed_at: None,
                execution_id: first_run.clone(),
                state,
            },
        );
    }
    for (id, report) in [
        ("status", Report::Status(Status::Update("Halfway".into()))),
        (
            "output",
            Report::Output(Output::Branch {
                name: "fixture-branch".into(),
            }),
        ),
        (
            "workflow",
            Report::Workflow(WorkflowReport::SetWorkflow(Plan {
                steps: vec![Step {
                    id: "build".into(),
                    name: "Build".into(),
                    depends_on: Vec::new(),
                }],
            })),
        ),
        (
            "step",
            Report::Step(StepReport::Step {
                id: "build".into(),
                state: StepState::Done,
            }),
        ),
    ] {
        log.call(
            &mut store,
            id,
            Operation::ReportTask {
                execution_id: first_run.clone(),
                report,
            },
        );
    }
    log.call(
        &mut store,
        "exited",
        Operation::InteractiveExited {
            execution_id: first_run.clone(),
            exit_code: Some(0),
        },
    );
    let ResponseBody::InteractiveLaunch {
        execution_id: second_run,
        ..
    } = log.call(
        &mut store,
        "orphan",
        Operation::StartInteractive {
            parent_execution_id: None,
            // No process has this ID, so reconciliation finds the owner gone.
            owner_pid: u32::MAX,
            id: second.id.clone(),
            provider: Provider::Claude,
        },
    )
    else {
        panic!("expected a launch");
    };
    assert!(store.reconcile_interactive().expect("reconcile"));
    log.collect(&store);
    let second = crate::db::task::todo(&store.connection, &second.id).expect("second task");
    let first = crate::db::task::todo(&store.connection, &first.id).expect("first task");
    log.call(
        &mut store,
        "delete",
        Operation::DeleteTodo {
            id: second.id.clone(),
            expected_revision: second.revision,
        },
    );
    log.call(
        &mut store,
        "purge",
        Operation::PurgeTodo {
            id: first.id.clone(),
            expected_revision: first.revision,
        },
    );
    let ResponseBody::Mutation { change, .. } = log.call(
        &mut store,
        "third",
        Operation::CreateTodo {
            draft: draft(directory.path()),
        },
    ) else {
        panic!("expected a task");
    };
    let third = change.todo;
    for (id, lead) in [("legacy-lead", true), ("legacy-fixture", false)] {
        legacy_run(&store, &third.id, id, lead);
        drop(store);
        store = Store::open(&path).expect("restart fences the legacy run");
        log.collect(&store);
    }
    let third = crate::db::task::todo(&store.connection, &third.id).expect("third task");
    log.call(
        &mut store,
        "set-status",
        Operation::SetTaskStatus {
            id: third.id.clone(),
            expected_revision: third.revision,
            status: Some(ManualStatus::Completed),
        },
    );

    let root = directory.path();
    let names = [
        (
            root.canonicalize()
                .expect("canonical root")
                .display()
                .to_string(),
            "<root>",
        ),
        (root.display().to_string(), "<raw-root>"),
        (project.id.clone(), "<project-1>"),
        (other_project.id, "<project-2>"),
        (first.id, "<task-1>"),
        (second.id, "<task-2>"),
        (third.id, "<task-3>"),
        (first_run, "<run-1>"),
        (second_run, "<run-2>"),
    ];
    let times = started..=seconds();
    let recorded: Vec<String> = log
        .events
        .iter()
        .map(|event| {
            let task = event.task.as_deref().unwrap_or("-");
            normalized(
                &format!(
                    "{} {task} {} {}",
                    event.kind, event.timestamp, event.payload
                ),
                &names,
                &times,
            )
        })
        .collect();
    let expected = [
        r#"ProjectRegistered - <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>}}"#,
        r#"WorkstreamCreated <task-1> <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>},"todo":{"id":"<task-1>","project_id":"<project-1>","title":"Territory task","objective":"","acceptance":"","status":"todo","revision":1,"created_at":<time>,"updated_at":<time>}}"#,
        r#"WorkstreamCreated <task-2> <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>},"todo":{"id":"<task-2>","project_id":"<project-1>","title":"Greeting","objective":"Add a greeting","acceptance":"Test passes","status":"todo","revision":1,"created_at":<time>,"updated_at":<time>}}"#,
        r#"MapPositionChanged - <time> {"placement":{"target":{"kind":"task","id":"<task-2>"},"x":0,"y":0,"revision":2,"hex":[8,-8]}}"#,
        r#"WorkstreamUpdated <task-2> <time> {"project":{"id":"<project-2>","name":"repo","repo_path":"<root>/other/repo","created_at":<time>},"todo":{"id":"<task-2>","project_id":"<project-2>","title":"Greeting","objective":"Add a greeting","acceptance":"Test passes","status":"todo","revision":2,"created_at":<time>,"updated_at":<time>}}"#,
        r#"WorkstreamUpdated <task-1> <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>},"todo":{"id":"<task-1>","project_id":"<project-1>","title":"Renamed task","objective":"","acceptance":"","status":"todo","revision":2,"created_at":<time>,"updated_at":<time>}}"#,
        r#"InteractiveOpening <task-1> <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>},"todo":{"sessions":[{"resumable":false,"id":"<run-1>","kind":"interactive","provider":"codex","attention":"idle","active":true}],"id":"<task-1>","project_id":"<project-1>","title":"Renamed task","objective":"","acceptance":"","status":"todo","revision":3,"created_at":<time>,"updated_at":<time>}}"#,
        r#"InteractiveStarted <task-1> <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>},"todo":{"sessions":[{"resumable":false,"id":"<run-1>","kind":"interactive","provider":"codex","attention":"idle","active":true}],"has_started_run":true,"id":"<task-1>","project_id":"<project-1>","title":"Renamed task","objective":"","acceptance":"","status":"todo","revision":4,"created_at":<time>,"updated_at":<time>}}"#,
        r#"SessionIdentified <task-1> <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>},"todo":{"sessions":[{"resumable":true,"id":"<run-1>","kind":"interactive","provider":"codex","attention":"idle","active":true}],"has_started_run":true,"id":"<task-1>","project_id":"<project-1>","title":"Renamed task","objective":"","acceptance":"","status":"todo","revision":5,"created_at":<time>,"updated_at":<time>}}"#,
        r#"SessionAttentionChanged <task-1> <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>},"todo":{"sessions":[{"resumable":true,"id":"<run-1>","kind":"interactive","provider":"codex","attention":"working","active":true}],"has_started_run":true,"id":"<task-1>","project_id":"<project-1>","title":"Renamed task","objective":"","acceptance":"","status":"todo","revision":6,"created_at":<time>,"updated_at":<time>}}"#,
        r#"TaskStatusReported <task-1> <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>},"todo":{"sessions":[{"resumable":true,"id":"<run-1>","kind":"interactive","provider":"codex","attention":"working","active":true}],"has_started_run":true,"task_report":{"run_id":"<run-1>","reported_at":<time>,"status":{"kind":"update","message":"Halfway"}},"id":"<task-1>","project_id":"<project-1>","title":"Renamed task","objective":"","acceptance":"","status":"todo","revision":7,"created_at":<time>,"updated_at":<time>}}"#,
        r#"TaskOutputReported <task-1> <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>},"todo":{"sessions":[{"resumable":true,"id":"<run-1>","kind":"interactive","provider":"codex","attention":"working","active":true}],"has_started_run":true,"task_report":{"run_id":"<run-1>","reported_at":<time>,"status":{"kind":"update","message":"Halfway"}},"latest_output_id":1,"id":"<task-1>","project_id":"<project-1>","title":"Renamed task","objective":"","acceptance":"","status":"todo","revision":8,"created_at":<time>,"updated_at":<time>}}"#,
        r#"TaskWorkflowReported <task-1> <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>},"todo":{"sessions":[{"resumable":true,"id":"<run-1>","kind":"interactive","provider":"codex","attention":"working","active":true}],"has_started_run":true,"task_report":{"run_id":"<run-1>","reported_at":<time>,"status":{"kind":"update","message":"Halfway"}},"latest_output_id":1,"latest_workflow_id":1,"id":"<task-1>","project_id":"<project-1>","title":"Renamed task","objective":"","acceptance":"","status":"todo","revision":9,"created_at":<time>,"updated_at":<time>}}"#,
        r#"TaskStepReported <task-1> <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>},"todo":{"sessions":[{"resumable":true,"id":"<run-1>","kind":"interactive","provider":"codex","attention":"working","active":true}],"has_started_run":true,"task_report":{"run_id":"<run-1>","reported_at":<time>,"status":{"kind":"update","message":"Halfway"}},"latest_output_id":1,"latest_step_event_id":1,"latest_workflow_id":1,"id":"<task-1>","project_id":"<project-1>","title":"Renamed task","objective":"","acceptance":"","status":"todo","revision":10,"created_at":<time>,"updated_at":<time>}}"#,
        r#"InteractiveExited <task-1> <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>},"todo":{"sessions":[{"resumable":true,"id":"<run-1>","kind":"interactive","provider":"codex","attention":"finished","active":false}],"has_started_run":true,"task_report":{"run_id":"<run-1>","reported_at":<time>,"status":{"kind":"update","message":"Halfway"}},"latest_output_id":1,"latest_step_event_id":1,"latest_workflow_id":1,"id":"<task-1>","project_id":"<project-1>","title":"Renamed task","objective":"","acceptance":"","status":"todo","revision":11,"created_at":<time>,"updated_at":<time>}}"#,
        r#"InteractiveOpening <task-2> <time> {"project":{"id":"<project-2>","name":"repo","repo_path":"<root>/other/repo","created_at":<time>},"todo":{"sessions":[{"resumable":true,"id":"<run-2>","kind":"interactive","provider":"claude","attention":"idle","active":true}],"id":"<task-2>","project_id":"<project-2>","title":"Greeting","objective":"Add a greeting","acceptance":"Test passes","status":"todo","revision":3,"created_at":<time>,"updated_at":<time>}}"#,
        r#"InteractiveInterrupted <task-2> <time> {"project":{"id":"<project-2>","name":"repo","repo_path":"<root>/other/repo","created_at":<time>},"todo":{"sessions":[{"resumable":true,"id":"<run-2>","kind":"interactive","provider":"claude","attention":"failed","active":false}],"id":"<task-2>","project_id":"<project-2>","title":"Greeting","objective":"Add a greeting","acceptance":"Test passes","status":"todo","revision":4,"created_at":<time>,"updated_at":<time>}}"#,
        r#"WorkstreamDeleted <task-2> <time> {"deleted_todo_id":"<task-2>"}"#,
        r#"WorkstreamPurged - <time> {"deleted_todo_id":"<task-1>"}"#,
        r#"WorkstreamCreated <task-3> <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>},"todo":{"id":"<task-3>","project_id":"<project-1>","title":"Greeting","objective":"Add a greeting","acceptance":"Test passes","status":"todo","revision":1,"created_at":<time>,"updated_at":<time>}}"#,
        r#"RunInterrupted <task-3> <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>},"todo":{"sessions":[{"resumable":false,"id":"legacy-lead","kind":"autonomous","provider":"codex","attention":"failed","active":false}],"id":"<task-3>","project_id":"<project-1>","title":"Greeting","objective":"Add a greeting","acceptance":"Test passes","status":"todo","revision":2,"created_at":<time>,"updated_at":<time>}}"#,
        r#"ExecutionInterrupted <task-3> <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>},"todo":{"sessions":[{"resumable":false,"id":"legacy-lead","kind":"autonomous","provider":"codex","attention":"failed","active":false}],"id":"<task-3>","project_id":"<project-1>","title":"Greeting","objective":"Add a greeting","acceptance":"Test passes","status":"blocked","revision":3,"created_at":<time>,"updated_at":<time>}}"#,
        r#"TaskStatusSet <task-3> <time> {"project":{"id":"<project-1>","name":"Fixture project","repo_path":"<root>/repo","created_at":<time>},"todo":{"sessions":[{"resumable":false,"id":"legacy-lead","kind":"autonomous","provider":"codex","attention":"failed","active":false}],"manual_status":"completed","id":"<task-3>","project_id":"<project-1>","title":"Greeting","objective":"Add a greeting","acceptance":"Test passes","status":"blocked","revision":4,"created_at":<time>,"updated_at":<time>}}"#,
    ];
    assert_eq!(recorded.len(), expected.len(), "{recorded:#?}");
    for (index, (got, want)) in recorded.iter().zip(expected).enumerate() {
        assert_eq!(got, want, "event {index}");
    }
}
