use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde::Serialize;
use uuid::Uuid;

use crate::ipc::protocol::{EVENT_BATCH, MAX_RESPONSE, TodoStatus};
use crate::ipc::{
    Change, Cursor, Event, Fault, Operation, Project, Request, ResponseBody, Todo, TodoDraft,
};

pub(super) struct Store {
    connection: Connection,
    database_id: String,
}

impl Store {
    pub(super) fn open(path: &Path) -> Result<Self> {
        drop(crate::paths::private_file(path)?);
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        let version: u32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > 1 {
            bail!("unsupported database schema {version}; this daemon supports schema 1");
        }
        if version == 0 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migration.sql"))?;
            transaction.execute(
                "INSERT INTO metadata(key,value) VALUES('database_id', ?1)",
                [Uuid::new_v4().to_string()],
            )?;
            transaction.commit()?;
        }
        connection.pragma_update(None, "journal_mode", "WAL")?;
        let database_id = connection.query_row(
            "SELECT value FROM metadata WHERE key='database_id'",
            [],
            |row| row.get(0),
        )?;
        Ok(Self {
            connection,
            database_id,
        })
    }

    pub(super) fn handle(&mut self, request: &Request) -> Result<ResponseBody, Fault> {
        request.validate()?;
        // Reads, snapshots, state changes, durable events, and idempotency records all
        // pass through this single owner. A snapshot's cursor describes its exact rows.
        let transaction =
            self.connection
                .transaction_with_behavior(if request.operation.is_mutation() {
                    TransactionBehavior::Immediate
                } else {
                    TransactionBehavior::Deferred
                })?;
        let operation_json = serde_json::to_string(&request.operation)?;
        let cached = transaction
            .query_row(
                "SELECT operation,response FROM requests WHERE request_id=?1",
                [&request.request_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        if let Some((operation, response)) = cached {
            if operation != operation_json {
                return Err(Fault::new(
                    "request_id_conflict",
                    "request_id was already used for a different mutation",
                ));
            }
            return Ok(serde_json::from_str(&response)?);
        }
        let body = match &request.operation {
            Operation::CreateTodo { draft } => create(&transaction, &self.database_id, draft)?,
            Operation::UpdateTodo {
                id,
                expected_revision,
                draft,
            } => update(
                &transaction,
                &self.database_id,
                id,
                *expected_revision,
                draft,
            )?,
            Operation::ListTodos => ResponseBody::Todos {
                todos: todos(&transaction)?,
            },
            Operation::ListProjects => ResponseBody::Projects {
                projects: projects(&transaction)?,
            },
            Operation::GetTodo { id } => ResponseBody::Todo {
                todo: Box::new(todo(&transaction, id)?),
            },
            Operation::Snapshot | Operation::Subscribe { after: None } => {
                snapshot(&transaction, &self.database_id)?
            }
            Operation::Subscribe { after: Some(after) } => {
                let high = cursor(&transaction, &self.database_id)?;
                if after.database_id != high.database_id
                    || after.sequence < 0
                    || after.sequence > high.sequence
                {
                    snapshot(&transaction, &self.database_id)?
                } else {
                    events(&transaction, after, high.sequence)?
                }
            }
            Operation::Ping | Operation::Shutdown => {
                return Err(Fault::new(
                    "internal_error",
                    "service operation reached the database",
                ));
            }
        };
        if request.operation.is_mutation() {
            transaction.execute(
                "INSERT INTO requests(request_id,operation,response) VALUES(?1,?2,?3)",
                params![
                    request.request_id,
                    operation_json,
                    serde_json::to_string(&body)?
                ],
            )?;
        }
        transaction.commit()?;
        Ok(body)
    }
}

fn timestamp() -> Result<i64, Fault> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs().min(i64::MAX as u64) as i64)
        .map_err(|error| Fault::new("clock_error", error.to_string()))
}

fn project(transaction: &Transaction<'_>, repo_path: &str, now: i64) -> Result<Project, Fault> {
    let existing = transaction
        .query_row(
            "SELECT id,name,repo_path,created_at FROM projects WHERE repo_path=?1",
            [repo_path],
            read_project,
        )
        .optional()?;
    if let Some(project) = existing {
        return Ok(project);
    }
    let project = Project {
        id: Uuid::new_v4().to_string(),
        name: Path::new(repo_path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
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
    Ok(project)
}

fn create(
    transaction: &Transaction<'_>,
    database_id: &str,
    draft: &TodoDraft,
) -> Result<ResponseBody, Fault> {
    draft.validate()?;
    let now = timestamp()?;
    let project = project(transaction, &draft.repo_path, now)?;
    let todo = Todo {
        id: Uuid::new_v4().to_string(),
        project_id: project.id.clone(),
        title: draft.title.clone(),
        objective: draft.objective.clone(),
        acceptance: draft.acceptance.clone(),
        status: TodoStatus::Todo,
        revision: 1,
        created_at: now,
        updated_at: now,
    };
    transaction.execute("INSERT INTO todos(id,project_id,title,objective,acceptance,revision,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![todo.id, todo.project_id, todo.title, todo.objective, todo.acceptance, todo.revision, todo.created_at, todo.updated_at])?;
    record_change(
        transaction,
        database_id,
        "WorkstreamCreated",
        Change { project, todo },
        now,
    )
}

fn update(
    transaction: &Transaction<'_>,
    database_id: &str,
    id: &str,
    revision: i64,
    draft: &TodoDraft,
) -> Result<ResponseBody, Fault> {
    draft.validate()?;
    let mut todo = todo(transaction, id)?;
    if todo.revision != revision {
        return Err(Fault::new(
            "stale_revision",
            "Todo changed; get the latest revision before editing",
        ));
    }
    let now = timestamp()?;
    let project = project(transaction, &draft.repo_path, now)?;
    todo.project_id = project.id.clone();
    todo.title.clone_from(&draft.title);
    todo.objective.clone_from(&draft.objective);
    todo.acceptance.clone_from(&draft.acceptance);
    todo.revision += 1;
    todo.updated_at = now;
    transaction.execute("UPDATE todos SET project_id=?1,title=?2,objective=?3,acceptance=?4,revision=?5,updated_at=?6 WHERE id=?7 AND status='todo'",
        params![todo.project_id, todo.title, todo.objective, todo.acceptance, todo.revision, todo.updated_at, todo.id])?;
    record_change(
        transaction,
        database_id,
        "WorkstreamUpdated",
        Change { project, todo },
        now,
    )
}

fn record_change(
    transaction: &Transaction<'_>,
    database_id: &str,
    kind: &str,
    change: Change,
    now: i64,
) -> Result<ResponseBody, Fault> {
    transaction.execute(
        "INSERT INTO events(id,workstream_id,event_type,timestamp,payload) VALUES(?1,?2,?3,?4,?5)",
        params![
            Uuid::new_v4().to_string(),
            change.todo.id,
            kind,
            now,
            serde_json::to_string(&change)?
        ],
    )?;
    Ok(ResponseBody::Mutation {
        change: Box::new(change),
        cursor: cursor(transaction, database_id)?,
    })
}

fn cursor(connection: &Connection, database_id: &str) -> Result<Cursor, Fault> {
    let sequence =
        connection.query_row("SELECT coalesce(max(sequence),0) FROM events", [], |row| {
            row.get(0)
        })?;
    Ok(Cursor {
        database_id: database_id.into(),
        sequence,
    })
}

fn todo(connection: &Connection, id: &str) -> Result<Todo, Fault> {
    connection.query_row("SELECT id,project_id,title,objective,acceptance,revision,created_at,updated_at FROM todos WHERE id=?1", [id], read_todo)
        .optional()?.ok_or_else(|| Fault::new("not_found", "Todo does not exist"))
}

fn read_todo(row: &Row<'_>) -> rusqlite::Result<Todo> {
    Ok(Todo {
        id: row.get(0)?,
        project_id: row.get(1)?,
        title: row.get(2)?,
        objective: row.get(3)?,
        acceptance: row.get(4)?,
        status: TodoStatus::Todo,
        revision: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

fn read_project(row: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: row.get(0)?,
        name: row.get(1)?,
        repo_path: row.get(2)?,
        created_at: row.get(3)?,
    })
}

fn bounded_rows<T: Serialize>(
    rows: impl Iterator<Item = rusqlite::Result<T>>,
) -> Result<Vec<T>, Fault> {
    let mut result = Vec::new();
    let mut bytes = 0;
    for row in rows {
        let value = row?;
        bytes += serde_json::to_vec(&value)?.len() + 1;
        if bytes > MAX_RESPONSE / 2 {
            return Err(Fault::new(
                "result_too_large",
                "state exceeds snapshot/list size limit; pagination is not yet supported",
            ));
        }
        result.push(value);
    }
    Ok(result)
}

fn todos(connection: &Connection) -> Result<Vec<Todo>, Fault> {
    let mut statement = connection.prepare("SELECT id,project_id,title,objective,acceptance,revision,created_at,updated_at FROM todos ORDER BY rowid")?;
    bounded_rows(statement.query_map([], read_todo)?)
}

fn projects(connection: &Connection) -> Result<Vec<Project>, Fault> {
    let mut statement =
        connection.prepare("SELECT id,name,repo_path,created_at FROM projects ORDER BY rowid")?;
    bounded_rows(statement.query_map([], read_project)?)
}

fn snapshot(connection: &Connection, database_id: &str) -> Result<ResponseBody, Fault> {
    Ok(ResponseBody::Snapshot {
        projects: projects(connection)?,
        todos: todos(connection)?,
        cursor: cursor(connection, database_id)?,
    })
}

fn events(connection: &Connection, after: &Cursor, high: i64) -> Result<ResponseBody, Fault> {
    let mut statement = connection.prepare("SELECT sequence,id,workstream_id,event_type,timestamp,payload FROM events WHERE sequence>?1 ORDER BY sequence LIMIT ?2")?;
    let mut rows = statement.query(params![after.sequence, EVENT_BATCH as i64])?;
    let mut events = Vec::new();
    let mut bytes = 0;
    let mut next = after.clone();
    while let Some(row) = rows.next()? {
        let payload: String = row.get(5)?;
        let event = Event {
            sequence: row.get(0)?,
            id: row.get(1)?,
            workstream_id: row.get(2)?,
            event_type: row.get(3)?,
            timestamp: row.get(4)?,
            payload: serde_json::from_str(&payload)?,
        };
        bytes += serde_json::to_vec(&event)?.len() + 1;
        if bytes > MAX_RESPONSE / 2 {
            break;
        }
        next.sequence = event.sequence;
        events.push(event);
    }
    let more = next.sequence < high;
    Ok(ResponseBody::Events {
        events,
        cursor: next,
        more,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::VERSION;

    fn draft() -> TodoDraft {
        TodoDraft {
            repo_path: "/fixture/repo".into(),
            title: "Greeting".into(),
            objective: "Add a greeting".into(),
            acceptance: "Test passes".into(),
        }
    }

    fn request(id: &str, operation: Operation) -> Request {
        Request {
            version: VERSION,
            request_id: id.into(),
            operation,
        }
    }

    fn counts(store: &Store) -> (i64, i64, i64, i64) {
        store.connection.query_row("SELECT (SELECT count(*) FROM projects), (SELECT count(*) FROM todos), (SELECT count(*) FROM events), (SELECT count(*) FROM requests)", [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).expect("count fixture rows")
    }

    #[test]
    fn reopen_replays_original_mutation_without_duplicate_events() {
        let directory = tempfile::tempdir().expect("temporary data");
        let path = directory.path().join("db");
        let create = request("create-1", Operation::CreateTodo { draft: draft() });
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
                draft: TodoDraft {
                    title: "Changed".into(),
                    ..draft()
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
                .handle(&request("create", Operation::CreateTodo { draft: draft() }))
                .expect_err("transaction fails");
            assert_eq!(error.code, "storage_error");
            assert_eq!(
                counts(&store),
                (0, 0, 0, 0),
                "failure in {table} must roll back project, Todo, event and request"
            );
            store
                .connection
                .execute_batch("DROP TRIGGER fail_write")
                .expect("remove failure");
        }
        store
            .handle(&request("create", Operation::CreateTodo { draft: draft() }))
            .expect("same ID can be retried after rollback");
        assert_eq!(counts(&store), (1, 1, 1, 1));
    }

    #[test]
    fn stale_update_changes_neither_todo_nor_project_and_success_can_be_retried() {
        let directory = tempfile::tempdir().expect("temporary data");
        let mut store = Store::open(&directory.path().join("db")).expect("open database");
        let ResponseBody::Mutation { change, .. } = store
            .handle(&request("create", Operation::CreateTodo { draft: draft() }))
            .expect("create")
        else {
            panic!("expected mutation")
        };
        let edited = TodoDraft {
            repo_path: "/fixture/other".into(),
            title: "Edited".into(),
            ..draft()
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
                draft: TodoDraft {
                    repo_path: "/must/not/be/created".into(),
                    ..edited
                },
            },
        );
        assert_eq!(
            store.handle(&stale).expect_err("stale update").code,
            "stale_revision"
        );
        assert_eq!(counts(&store), (2, 1, 2, 2));
        let ResponseBody::Snapshot { todos, cursor, .. } = store
            .handle(&request("snapshot", Operation::Snapshot))
            .expect("snapshot")
        else {
            panic!("expected snapshot")
        };
        assert_eq!(cursor.sequence, 2);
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
                    Operation::CreateTodo { draft: draft() },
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
            .map(|event| event.payload.todo)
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

    #[test]
    fn future_schema_is_rejected_without_migration() {
        let directory = tempfile::tempdir().expect("temporary data");
        let path = directory.path().join("db");
        let store = Store::open(&path).expect("database");
        store
            .connection
            .pragma_update(None, "user_version", 2)
            .expect("future schema");
        drop(store);
        assert!(
            Store::open(&path)
                .err()
                .expect("must reject future schema")
                .to_string()
                .contains("unsupported database schema")
        );
        let connection = Connection::open(path).expect("inspect schema");
        assert_eq!(
            connection
                .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
                .expect("schema version"),
            2
        );
    }
}
