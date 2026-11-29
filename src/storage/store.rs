#[path = "checkout.rs"]
mod checkout;
#[path = "deletion.rs"]
mod deletion;
#[path = "exec/mod.rs"]
mod exec;
#[path = "execution.rs"]
mod execution;
#[path = "hex_layout.rs"]
mod hex_layout;
#[path = "layout.rs"]
mod layout;
#[path = "main_session.rs"]
mod main_session;
#[path = "managed.rs"]
mod managed;
#[path = "reservations.rs"]
mod reservations;
#[path = "simulation.rs"]
mod simulation;
#[path = "snapshots.rs"]
mod snapshots;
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
    config: crate::config::Config,
    connection: Connection,
    database_id: String,
    mode: crate::core::models::ExecutionMode,
    root: std::path::PathBuf,
}

impl Store {
    #[cfg(test)]
    pub(super) fn open(path: &Path) -> Result<Self> {
        Self::open_with_mode(path, crate::core::models::ExecutionMode::Preparation)
    }

    pub(super) fn open_with_mode(
        path: &Path,
        mode: crate::core::models::ExecutionMode,
    ) -> Result<Self> {
        drop(crate::paths::private_file(path)?);
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        let version: u32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > 14 {
            bail!("unsupported database schema {version}; this daemon supports schema 14");
        }
        if version != 0 {
            let saved_mode: Option<String> = connection
                .query_row(
                    "SELECT value FROM metadata WHERE key='execution_mode'",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            let saved_mode = saved_mode
                .map(|json| serde_json::from_str::<crate::core::models::ExecutionMode>(&json))
                .transpose()?
                .unwrap_or_default();
            if saved_mode != mode {
                bail!(
                    "application directory mode mismatch; use a separate directory for --simulate or --fixture-execution"
                );
            }
        }
        if version == 0 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/001_initial_schema.sql"))?;
            transaction.execute(
                "INSERT INTO metadata(key,value) VALUES('database_id', ?1)",
                [Uuid::new_v4().to_string()],
            )?;
            transaction.commit()?;
        }
        if version < 2 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!(
                "migrations/002_registration_planning_and_events.sql"
            ))?;
            transaction.commit()?;
        }
        if version < 3 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/003_task_soft_deletion.sql"))?;
            transaction.commit()?;
        }
        if version < 4 {
            connection.pragma_update(None, "foreign_keys", "OFF")?;
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/004_workflow_and_attempts.sql"))?;
            transaction.commit()?;
            connection.pragma_update(None, "foreign_keys", "ON")?;
            let violations: i64 = connection.query_row(
                "SELECT count(*) FROM pragma_foreign_key_check",
                [],
                |row| row.get(0),
            )?;
            if violations != 0 {
                bail!("database foreign key validation failed after migration");
            }
        }
        if version < 5 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/005_managed_workspaces.sql"))?;
            transaction.commit()?;
        }
        if version < 6 {
            connection.pragma_update(None, "foreign_keys", "OFF")?;
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!(
                "migrations/006_executions_and_cancellation.sql"
            ))?;
            transaction.commit()?;
            connection.pragma_update(None, "foreign_keys", "ON")?;
            let violations: i64 =
                connection.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
                    r.get(0)
                })?;
            if violations != 0 {
                bail!("database foreign key validation failed after migration");
            }
        }
        if version < 7 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/007_checkout_identity.sql"))?;
            transaction.commit()?;
        }
        if version < 8 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/008_review_snapshots.sql"))?;
            transaction.commit()?;
        }
        if version < 9 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/009_execution_history.sql"))?;
            transaction.commit()?;
        }
        if version < 10 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/010_map_positions.sql"))?;
            transaction.commit()?;
        }
        if version < 11 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/011_main_sessions.sql"))?;
            transaction.commit()?;
        }
        if version < 12 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/012_hex_coordinates.sql"))?;
            hex_layout::backfill_v12(&transaction)
                .map_err(|fault| anyhow::anyhow!("{}: {}", fault.code, fault.message))?;
            transaction.commit()?;
        }
        if version < 13 {
            connection.pragma_update(None, "foreign_keys", "OFF")?;
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!(
                "migrations/013_allow_blank_task_objectives.sql"
            ))?;
            let valid: bool = transaction.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
                [],
                |row| row.get(0),
            )?;
            if !valid {
                bail!("database foreign key validation failed after migration");
            }
            transaction.commit()?;
            connection.pragma_update(None, "foreign_keys", "ON")?;
        }
        if version < 14 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/014_rename_todos_to_tasks.sql"))?;
            transaction.commit()?;
        }
        let saved_mode: Option<String> = connection
            .query_row(
                "SELECT value FROM metadata WHERE key='execution_mode'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let mode_json = serde_json::to_string(&mode)?;
        let existing = saved_mode.unwrap_or_else(|| {
            serde_json::to_string(&crate::core::models::ExecutionMode::Preparation)
                .expect("mode enum serializes")
        });
        if version != 0 && existing != mode_json {
            bail!(
                "application directory mode mismatch; use a separate directory for --simulate or --fixture-execution"
            );
        }
        connection.execute(
            "INSERT OR IGNORE INTO metadata(key,value) VALUES('execution_mode',?1)",
            [mode_json],
        )?;
        let config =
            crate::config::Config::load_or_create(path.parent().unwrap_or(Path::new(".")))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        let database_id = connection.query_row(
            "SELECT value FROM metadata WHERE key='database_id'",
            [],
            |row| row.get(0),
        )?;
        reservations::backfill_managed(&mut connection)
            .map_err(|fault| anyhow::anyhow!("{}: {}", fault.code, fault.message))?;
        let mut store = Self {
            config,
            connection,
            database_id,
            mode,
            root: path.parent().unwrap_or(Path::new(".")).into(),
        };
        if mode == crate::core::models::ExecutionMode::Simulation {
            store.interrupt_simulations()?;
        } else {
            store
                .reconcile_managed()
                .map_err(|f| anyhow::anyhow!("{}", f.message))?;
        }
        store
            .reconcile_checkouts()
            .map_err(|fault| anyhow::anyhow!("{}", fault.message))?;
        store
            .interrupt_executions()
            .map_err(|f| anyhow::anyhow!("{}", f.message))?;
        store
            .interrupt_exec()
            .map_err(|f| anyhow::anyhow!("{}", f.message))?;
        Ok(store)
    }

    pub(super) fn handle(&mut self, request: &Request) -> Result<ResponseBody, Fault> {
        request.validate()?;
        if self.mode == crate::core::models::ExecutionMode::Preparation
            && matches!(request.operation, Operation::Start { .. })
        {
            return self.start_checkout(request);
        }
        if self.mode == crate::core::models::ExecutionMode::FixtureExecution
            && matches!(request.operation, Operation::StartFixture { .. })
        {
            return self.start_managed(request);
        }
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
        let pending: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM provisioning_requests WHERE request_id=?1)",
            [&request.request_id],
            |row| row.get(0),
        )?;
        if pending {
            return Err(Fault::new(
                "request_id_conflict",
                "request_id belongs to a recorded provisioning intent",
            ));
        }
        if matches!(
            request.operation,
            Operation::Approve { .. } | Operation::Respond { .. } | Operation::Resume { .. }
        ) && self.mode != crate::core::models::ExecutionMode::Simulation
        {
            return Err(Fault::new(
                "execution_disabled",
                "real agents are not implemented; explicitly select --simulate with a separate --data-dir",
            ));
        }
        let body = match &request.operation {
            Operation::GetMainSession { id } => main_session::get(&transaction, self.mode, id)?,
            Operation::BindMainSession {
                id,
                expected_revision,
                workspace,
                session_id,
            } => main_session::bind(
                &transaction,
                self.mode,
                id,
                *expected_revision,
                workspace,
                session_id,
            )?,
            Operation::GetLayout => ResponseBody::Placements {
                placements: layout::list(&transaction)?,
            },
            Operation::MoveLayout {
                target,
                expected_revision,
                x,
                y,
            } => layout::move_entity(
                &transaction,
                &self.database_id,
                target,
                *expected_revision,
                *x,
                *y,
            )?,
            Operation::ReadPreview { .. } => {
                return Err(Fault::new(
                    "internal_error",
                    "preview requires daemon file worker",
                ));
            }
            Operation::ReadSnapshot {
                id,
                snapshot_id,
                offset,
                limit,
            } => {
                let snapshot = snapshots::load(&transaction, id, snapshot_id)?;
                ResponseBody::ReviewPage {
                    id: id.clone(),
                    page: crate::snapshots::review_page(&snapshot, *offset, *limit)
                        .map_err(|reason| Fault::new("snapshot", reason))?,
                }
            }
            Operation::ApproveSnapshot {
                id,
                expected_revision,
                snapshot_id,
            } => exec::approve(
                &transaction,
                &self.database_id,
                id,
                *expected_revision,
                snapshot_id,
            )?,
            Operation::GetStartOptions { id } => {
                if self.mode != crate::core::models::ExecutionMode::Preparation {
                    return Err(Fault::new(
                        "execution_disabled",
                        "checkout options are available in normal mode",
                    ));
                }
                let task = todo(&transaction, id)?;
                let repo: String = transaction.query_row(
                    "SELECT repo_path FROM projects WHERE id=?1",
                    [&task.project_id],
                    |row| row.get(0),
                )?;
                let mut preview = crate::checkout::preview(&repo)?;
                let mut effective = self.config.planned(&repo, Some("current"))?;
                effective.workspace_mode = crate::core::settings::WorkspaceMode::Existing;
                effective.max_concurrent_agents = 1;
                effective.max_process_retries = 0;
                preview.execution = Some(Box::new(effective));
                ResponseBody::StartOptions {
                    id: id.clone(),
                    preview,
                }
            }
            Operation::StartFixture { .. } => {
                return Err(Fault::new(
                    "execution_disabled",
                    "fixture subprocess Start requires --fixture-execution",
                ));
            }
            Operation::Cancel {
                id,
                expected_revision,
            } => {
                if self.mode == crate::core::models::ExecutionMode::Preparation {
                    if todo(&transaction, id)?.exec.is_some() {
                        exec::cancel(&transaction, &self.database_id, id, *expected_revision)?
                    } else {
                        checkout::cancel(&transaction, &self.database_id, id, *expected_revision)?
                    }
                } else {
                    execution::cancel(
                        &transaction,
                        &self.database_id,
                        id,
                        *expected_revision,
                        self.mode,
                    )?
                }
            }
            Operation::GetExecutions { id } => {
                let _ = todo(&transaction, id)?;
                ResponseBody::Executions {
                    id: id.clone(),
                    executions: execution::history(&transaction, id)?,
                }
            }
            Operation::ReadLog { .. } => {
                return Err(Fault::new(
                    "internal_error",
                    "log reads require daemon file worker",
                ));
            }
            Operation::Start {
                id,
                expected_revision,
                scenario,
                choice,
                ..
            } => {
                if self.mode != crate::core::models::ExecutionMode::Simulation
                    || !choice.is_current()
                {
                    return Err(Fault::new(
                        "execution_disabled",
                        "select the matching explicit mode and Start operation",
                    ));
                }
                simulation::start(
                    &transaction,
                    &self.database_id,
                    &self.config,
                    id,
                    *expected_revision,
                    *scenario,
                )?
            }
            Operation::RequestChanges {
                id,
                expected_revision,
                feedback,
            } if self.mode == crate::core::models::ExecutionMode::Preparation => exec::feedback(
                &transaction,
                &self.database_id,
                id,
                *expected_revision,
                feedback.clone(),
            )?,
            Operation::RequestChanges {
                id,
                expected_revision,
                feedback,
            } => simulation::control(
                &transaction,
                &self.database_id,
                id,
                *expected_revision,
                |wf| wf.request_changes(feedback.clone()),
                "ReviewRequestedChanges",
            )?,
            Operation::Approve {
                id,
                expected_revision,
                review_token,
            } => simulation::control(
                &transaction,
                &self.database_id,
                id,
                *expected_revision,
                |wf| wf.approve(review_token),
                "HumanApproved",
            )?,
            Operation::Respond {
                id,
                expected_revision,
                response,
            } => simulation::control(
                &transaction,
                &self.database_id,
                id,
                *expected_revision,
                |wf| wf.respond(response.clone()),
                "ClarificationRecorded",
            )?,
            Operation::Resume {
                id,
                expected_revision,
            } => simulation::control(
                &transaction,
                &self.database_id,
                id,
                *expected_revision,
                |wf| wf.resume(),
                "WorkstreamResumed",
            )?,
            Operation::GetHistory { id } => {
                let _ = todo(&transaction, id)?;
                ResponseBody::History {
                    id: id.clone(),
                    attempts: simulation::history(&transaction, id)?,
                }
            }
            Operation::GetConfig => ResponseBody::Config {
                config: Box::new(self.config.clone()),
                kitty_hex_layout: true,
                kitty_project_placement: true,
                desktop_task_placement: true,
            },
            Operation::RegisterProject {
                repo_path,
                name,
                hex,
            } => {
                if !Path::new(repo_path).is_absolute() {
                    return Err(Fault::new("validation", "repo_path must be absolute"));
                }
                let now = timestamp()?;
                let project = project(
                    &transaction,
                    repo_path,
                    name.as_deref(),
                    *hex,
                    now,
                    &self.config,
                )?;
                transaction.execute("INSERT INTO events(id,workstream_id,event_type,timestamp,payload) VALUES(?1,NULL,'ProjectRegistered',?2,?3)",
                    params![Uuid::new_v4().to_string(),now,serde_json::to_string(&crate::ipc::protocol::EventPayload::Project { project:project.clone() })?])?;
                ResponseBody::Project {
                    project: Box::new(project),
                    cursor: cursor(&transaction, &self.database_id)?,
                }
            }
            Operation::CreateTodo { draft } => create(
                &transaction,
                &self.database_id,
                draft,
                None,
                &self.config,
                self.mode,
            )?,
            Operation::CreateTerritoryTask {
                project_id,
                title,
                objective,
                hex,
            } => {
                let repo_path = transaction
                    .query_row(
                        "SELECT repo_path FROM projects WHERE id=?1",
                        [project_id],
                        |row| row.get(0),
                    )
                    .optional()?
                    .ok_or_else(|| {
                        Fault::new("not_found", "Project territory no longer exists.")
                    })?;
                let draft = TodoDraft {
                    repo_path,
                    title: title.clone(),
                    objective: objective.clone(),
                    acceptance: String::new(),
                    base_branch: None,
                };
                create(
                    &transaction,
                    &self.database_id,
                    &draft,
                    Some((project_id, *hex)),
                    &self.config,
                    self.mode,
                )?
            }
            Operation::DeleteTodo {
                id,
                expected_revision,
            } => deletion::delete(&transaction, &self.database_id, id, *expected_revision)?,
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
                &self.config,
                self.mode,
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

fn project(
    transaction: &Transaction<'_>,
    repo_path: &str,
    name: Option<&str>,
    hex: Option<crate::core::layout::HexCell>,
    now: i64,
    config: &crate::config::Config,
) -> Result<Project, Fault> {
    let name = name.map(str::trim);
    if name.is_some_and(|n| n.is_empty() || n.len() > 120 || n.chars().any(char::is_control)) {
        return Err(Fault::new(
            "validation",
            "Use a project name between 1 and 120 bytes, without control characters.",
        ));
    }
    let original_path = repo_path.to_owned();
    let (repo_path, registration) = crate::git::inspect(repo_path, &config.default_base_branch)?;
    let repo_path = repo_path.as_str();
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
                format!("That repository already belongs to {}.", project.name),
            ));
        }
        project.registration = Some(registration);
        project.repo_path = repo_path.into();
        transaction.execute(
            "UPDATE projects SET registration=?1,repo_path=?3 WHERE id=?2",
            params![
                serde_json::to_string(&project.registration)?,
                project.id,
                project.repo_path
            ],
        )?;
        return Ok(project);
    }
    let project = Project {
        registration: Some(registration),
        id: Uuid::new_v4().to_string(),
        name: name.map_or_else(
            || {
                Path::new(repo_path)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            },
            str::to_owned,
        ),
        repo_path: repo_path.into(),
        created_at: now,
    };
    transaction.execute(
        "INSERT INTO projects(id,name,repo_path,created_at,registration) VALUES(?1,?2,?3,?4,?5)",
        params![
            project.id,
            project.name,
            project.repo_path,
            project.created_at,
            serde_json::to_string(&project.registration)?
        ],
    )?;
    layout::initialize_project(transaction, &project.id)?;
    hex_layout::project(transaction, &project.id, hex)?;
    Ok(project)
}

fn prepare_planned(
    config: &crate::config::Config,
    repo: &str,
    choice: Option<&str>,
    mode: crate::core::models::ExecutionMode,
) -> Result<crate::core::settings::Planned, Fault> {
    let mut planned = config.planned(
        repo,
        if mode == crate::core::models::ExecutionMode::Preparation {
            Some("current")
        } else {
            choice
        },
    )?;
    if mode == crate::core::models::ExecutionMode::Preparation {
        planned.workspace_mode = crate::core::settings::WorkspaceMode::Existing;
    } else if mode == crate::core::models::ExecutionMode::FixtureExecution {
        planned.workspace_mode = crate::core::settings::WorkspaceMode::Worktree;
    }
    Ok(planned)
}

fn create(
    transaction: &Transaction<'_>,
    database_id: &str,
    draft: &TodoDraft,
    territory: Option<(&str, Option<crate::core::layout::HexCell>)>,
    config: &crate::config::Config,
    mode: crate::core::models::ExecutionMode,
) -> Result<ResponseBody, Fault> {
    if territory.is_some() {
        if draft.title.trim().is_empty() {
            return Err(Fault::new("validation", "A task title is required."));
        }
    } else {
        draft
            .validate()
            .map_err(|message| Fault::new("validation", message))?;
    }
    let now = timestamp()?;
    let project = project(transaction, &draft.repo_path, None, None, now, config)?;
    if territory.is_some_and(|(id, _)| id != project.id) {
        return Err(Fault::new(
            "repository",
            "The selected project's repository now resolves to a different project.",
        ));
    }
    let todo = Todo {
        exec: None,
        checkout: None,
        execution: None,
        managed: None,
        workflow: None,
        planned: Some(prepare_planned(
            config,
            &project.repo_path,
            draft.base_branch.as_deref(),
            mode,
        )?),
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
    transaction.execute("INSERT INTO tasks(id,project_id,title,objective,acceptance,revision,created_at,updated_at,planned) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![todo.id, todo.project_id, todo.title, todo.objective, todo.acceptance, todo.revision, todo.created_at, todo.updated_at,serde_json::to_string(&todo.planned)?])?;
    layout::initialize_task(transaction, &todo.id, &todo.project_id)?;
    hex_layout::task(
        transaction,
        &todo.id,
        &todo.project_id,
        territory.and_then(|(_, hex)| hex),
    )?;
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
    config: &crate::config::Config,
    mode: crate::core::models::ExecutionMode,
) -> Result<ResponseBody, Fault> {
    draft
        .validate()
        .map_err(|message| Fault::new("validation", message))?;
    let mut todo = todo(transaction, id)?;
    if todo.status != TodoStatus::Todo
        || todo.workflow.is_some()
        || todo.checkout.is_some()
        || todo.managed.is_some()
        || todo.execution.is_some()
    {
        return Err(Fault::new(
            "invalid_state",
            "only unstarted Todos can be edited",
        ));
    }
    if todo.revision != revision {
        return Err(Fault::new(
            "stale_revision",
            "Todo changed; get the latest revision before editing",
        ));
    }
    let now = timestamp()?;
    let project = project(transaction, &draft.repo_path, None, None, now, config)?;
    todo.planned = Some(prepare_planned(
        config,
        &project.repo_path,
        draft.base_branch.as_deref(),
        mode,
    )?);
    let project_changed = todo.project_id != project.id;
    todo.project_id = project.id.clone();
    todo.title.clone_from(&draft.title);
    todo.objective.clone_from(&draft.objective);
    todo.acceptance.clone_from(&draft.acceptance);
    todo.revision += 1;
    todo.updated_at = now;
    transaction.execute("UPDATE tasks SET project_id=?1,title=?2,objective=?3,acceptance=?4,revision=?5,updated_at=?6,planned=?8 WHERE id=?7 AND status='todo'",
        params![todo.project_id, todo.title, todo.objective, todo.acceptance, todo.revision, todo.updated_at, todo.id,serde_json::to_string(&todo.planned)?])?;
    if project_changed {
        hex_layout::task(transaction, &todo.id, &todo.project_id, None)?;
        layout::record_hex_change(transaction, &todo.id, now)?;
    }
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
    connection.query_row("SELECT id,project_id,title,objective,acceptance,revision,created_at,updated_at,planned,workflow,status,managed,(SELECT record FROM executions WHERE workstream_id=tasks.id ORDER BY rowid DESC LIMIT 1),checkout,production FROM tasks WHERE id=?1 AND deleted_at IS NULL", [id], read_todo)
        .optional()?.ok_or_else(|| Fault::new("not_found", "Todo does not exist"))
}

fn read_todo(row: &Row<'_>) -> rusqlite::Result<Todo> {
    Ok(Todo {
        exec: read_json(row, 14)?,
        managed: read_json(row, 11)?,
        execution: read_json(row, 12)?,
        checkout: read_json(row, 13)?,
        workflow: read_json(row, 9)?,
        planned: read_json(row, 8)?,
        id: row.get(0)?,
        project_id: row.get(1)?,
        title: row.get(2)?,
        objective: row.get(3)?,
        acceptance: row.get(4)?,
        status: serde_json::from_value(serde_json::Value::String(row.get(10)?)).map_err(
            |error| {
                rusqlite::Error::FromSqlConversionFailure(
                    10,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            },
        )?,
        revision: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

fn read_project(row: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        registration: read_json(row, 4)?,
        id: row.get(0)?,
        name: row.get(1)?,
        repo_path: row.get(2)?,
        created_at: row.get(3)?,
    })
}

fn read_json<T: serde::de::DeserializeOwned>(
    row: &Row<'_>,
    index: usize,
) -> rusqlite::Result<Option<T>> {
    let value: Option<String> = row.get(index)?;
    value
        .map(|value| {
            serde_json::from_str(&value).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    index,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
        })
        .transpose()
        .map(Option::flatten)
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
    let mut statement = connection.prepare("SELECT id,project_id,title,objective,acceptance,revision,created_at,updated_at,planned,workflow,status,managed,(SELECT record FROM executions WHERE workstream_id=tasks.id ORDER BY rowid DESC LIMIT 1),checkout,production FROM tasks WHERE deleted_at IS NULL ORDER BY rowid")?;
    bounded_rows(statement.query_map([], read_todo)?)
}

fn projects(connection: &Connection) -> Result<Vec<Project>, Fault> {
    let mut statement = connection
        .prepare("SELECT id,name,repo_path,created_at,registration FROM projects ORDER BY rowid")?;
    bounded_rows(statement.query_map([], read_project)?)
}

fn snapshot(connection: &Connection, database_id: &str) -> Result<ResponseBody, Fault> {
    Ok(ResponseBody::Snapshot {
        placements: layout::list(connection)?,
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
#[path = "store_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "managed_tests.rs"]
mod managed_tests;

#[cfg(test)]
#[path = "execution_tests.rs"]
mod execution_tests;

#[cfg(test)]
#[path = "checkout_tests.rs"]
mod checkout_tests;

#[cfg(test)]
#[path = "layout_tests.rs"]
mod layout_tests;
