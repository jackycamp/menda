#[path = "checkout.rs"]
mod checkout;
#[path = "deletion.rs"]
mod deletion;
#[path = "execution.rs"]
mod execution;
#[path = "hex_layout.rs"]
mod hex_layout;
#[path = "layout.rs"]
mod layout;
#[path = "managed.rs"]
mod managed;
#[path = "reservations.rs"]
mod reservations;
#[path = "task_outputs.rs"]
mod task_outputs;
#[path = "task_titles.rs"]
mod task_titles;
#[path = "task_workflows.rs"]
mod task_workflows;
#[path = "task_workspace.rs"]
mod task_workspace;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde::Serialize;
use uuid::Uuid;

use crate::core::models::ExecutionMode;
use crate::core::task_title;
use crate::ipc::protocol::{EVENT_BATCH, MAX_RESPONSE, TodoStatus};
use crate::ipc::{
    Change, Cursor, Event, Fault, Operation, Project, Request, ResponseBody, Todo, TodoDraft,
};

const SCHEMA_VERSION: u32 = 21;

pub(super) struct Store {
    config: crate::config::Config,
    connection: Connection,
    database_id: String,
    mode: crate::core::models::ExecutionMode,
    root: PathBuf,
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
        if version > SCHEMA_VERSION {
            bail!(
                "unsupported database schema {version}; this daemon supports schema {SCHEMA_VERSION}"
            );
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
            let archived_simulation =
                saved_mode == ExecutionMode::Simulation && mode == ExecutionMode::Preparation;
            if saved_mode != mode && !archived_simulation {
                bail!(
                    "application directory mode mismatch; use a separate directory for --fixture-execution"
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
        if version < 15 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/015_task_status_report.sql"))?;
            transaction.commit()?;
        }
        if version < 16 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/016_task_outputs.sql"))?;
            transaction.commit()?;
        }
        if version < 17 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/017_task_workflows.sql"))?;
            transaction.commit()?;
        }
        if version < 18 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/018_interactive_sessions.sql"))?;
            transaction.commit()?;
        }
        if version < 19 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/019_session_attention.sql"))?;
            transaction.commit()?;
        }
        if version < 20 {
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/020_task_step_events.sql"))?;
            transaction.commit()?;
        }
        if version < 21 {
            connection.pragma_update(None, "foreign_keys", "OFF")?;
            let transaction = connection.transaction()?;
            transaction.execute_batch(include_str!("migrations/021_monorepo_projects.sql"))?;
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
        // Published schemas 19 and 20 can have the original attention table.
        // Install its additive fields without re-running the attention backfill.
        {
            let transaction = connection.transaction()?;
            let has_clock: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('executions') WHERE name='attention_observed_at')",
                [],
                |row| row.get(0),
            )?;
            if !has_clock {
                transaction.execute_batch(
                    "ALTER TABLE executions ADD COLUMN attention_observed_at INTEGER NOT NULL DEFAULT 0",
                )?;
            }
            transaction.execute_batch(include_str!("migrations/task_session_status.sql"))?;
            transaction.commit()?;
        }
        connection.execute(
            "INSERT INTO metadata(key,value) VALUES('execution_mode',?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value<>excluded.value",
            [serde_json::to_string(&mode)?],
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
        store
            .reconcile_managed()
            .map_err(|f| anyhow::anyhow!("{}", f.message))?;
        store
            .reconcile_checkouts()
            .map_err(|fault| anyhow::anyhow!("{}", fault.message))?;
        store
            .interrupt_executions()
            .map_err(|f| anyhow::anyhow!("{}", f.message))?;
        store
            .reconcile_interactive()
            .map_err(|e| anyhow::anyhow!("{}", e.message))?;
        deletion::sweep_purged(&store.connection, &store.root);
        Ok(store)
    }

    pub(super) fn reconcile_interactive(&mut self) -> Result<bool, Fault> {
        execution::interactive::reconcile(self)
    }
    pub(super) fn handle(&mut self, request: &Request) -> Result<ResponseBody, Fault> {
        request.validate()?;
        if self.mode == crate::core::models::ExecutionMode::FixtureExecution
            && matches!(request.operation, Operation::StartFixture { .. })
        {
            return self.start_managed(request);
        }
        #[cfg(test)]
        if matches!(request.operation, Operation::PrepareLegacyFixture { .. }) {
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
        // Restores purged artifacts if this request does not commit.
        let mut purged_artifacts = None;
        let body = match &request.operation {
            Operation::ReportTask {
                execution_id,
                report,
            } => {
                let run = execution::load(&transaction, execution_id)?;
                execution::record_task_report(
                    &transaction,
                    &self.database_id,
                    &run,
                    report.clone(),
                )?
            }
            Operation::StartInteractive {
                id,
                provider,
                parent_execution_id,
                owner_pid,
            } => {
                if self.mode != ExecutionMode::Preparation {
                    return Err(Fault::new(
                        "execution_disabled",
                        "Interactive sessions require normal mode.",
                    ));
                }
                execution::interactive::start(
                    &transaction,
                    &self.database_id,
                    &self.config,
                    id,
                    *provider,
                    parent_execution_id.as_deref(),
                    *owner_pid,
                )?
            }
            Operation::SessionEvent {
                observed_at,
                execution_id,
                state,
                provider_session_id,
            } => execution::interactive::attention(
                &transaction,
                &self.database_id,
                execution_id,
                *state,
                provider_session_id.as_deref(),
                *observed_at,
            )?,
            Operation::InteractiveStarted { execution_id, pid } => execution::interactive::started(
                &transaction,
                &self.database_id,
                execution_id,
                *pid,
            )?,
            Operation::InteractiveExited {
                execution_id,
                exit_code,
            } => execution::interactive::exited(
                &transaction,
                &self.database_id,
                execution_id,
                *exit_code,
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
            Operation::Run {
                id,
                expected_revision,
                prompt,
            } => {
                if self.mode != ExecutionMode::Preparation {
                    return Err(Fault::new(
                        "execution_disabled",
                        "Run requires normal mode.",
                    ));
                }
                execution::run(
                    &transaction,
                    &self.database_id,
                    &self.root,
                    &self.config,
                    id,
                    *expected_revision,
                    prompt,
                )?
            }
            Operation::Stop { id, execution_id } => {
                execution::stop(&transaction, &self.database_id, id, execution_id)?
            }
            Operation::GetTaskOutputs { id, before } => {
                task_outputs::page(&transaction, id, *before)?
            }
            Operation::GetTaskOutput { id, output_id } => {
                task_outputs::get(&transaction, id, *output_id)?
            }
            Operation::GetTaskPlan { id } => task_workflows::graph(&transaction, id)?,
            Operation::GetTaskWorkflows { id, before } => {
                task_workflows::page(&transaction, id, *before)?
            }
            Operation::GetRunSession { id, execution_id } => {
                execution::session(&transaction, id, execution_id)?
            }
            #[cfg(test)]
            Operation::PrepareLegacyFixture { .. } => {
                unreachable!("legacy fixture is handled before the transaction")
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
                    checkout::cancel(&transaction, &self.database_id, id, *expected_revision)?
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
            Operation::GetExecutions { id, after } => {
                let _ = todo(&transaction, id)?;
                let (executions, next) = execution::history(&transaction, id, after.as_deref())?;
                ResponseBody::Executions {
                    id: id.clone(),
                    executions,
                    next,
                }
            }
            Operation::GetExecution { id, execution_id } => ResponseBody::Execution {
                execution: Box::new(execution::owned(&transaction, id, execution_id)?),
            },
            Operation::ReadLog { .. } => {
                return Err(Fault::new(
                    "internal_error",
                    "log reads require daemon file worker",
                ));
            }
            Operation::GetConfig => ResponseBody::Config {
                config: Box::new(self.config.clone()),
                kitty_hex_layout: true,
                kitty_project_placement: true,
                desktop_task_placement: true,
                desktop_task_titles: true,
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
                    Scope::Exact,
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
                let (repo_path, subdirectory): (String, String) = transaction
                    .query_row(
                        "SELECT repo_path,subdirectory FROM projects WHERE id=?1",
                        [project_id],
                        |row| Ok((row.get(0)?, row.get(1)?)),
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
                    Some(Territory {
                        project_id,
                        subdirectory: &subdirectory,
                        hex: *hex,
                    }),
                    &self.config,
                    self.mode,
                )?
            }
            Operation::DeleteTodo {
                id,
                expected_revision,
            } => deletion::delete(&transaction, &self.database_id, id, *expected_revision)?,
            Operation::PurgeTodo {
                id,
                expected_revision,
            } => {
                let (body, artifacts) = deletion::purge(
                    &transaction,
                    &self.database_id,
                    &self.root,
                    id,
                    *expected_revision,
                )?;
                purged_artifacts = artifacts;
                body
            }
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
            Operation::RenameTodo {
                id,
                expected_revision,
                title,
            } => task_titles::rename(
                &transaction,
                &self.database_id,
                id,
                *expected_revision,
                title,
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
        if let Some(artifacts) = purged_artifacts {
            artifacts.discard();
        }
        Ok(body)
    }
}

// Rejecting a leading '.' keeps task directories apart from `.purged-*` tombstones.
pub(crate) fn task_artifacts(root: &Path, id: &str) -> Result<PathBuf, Fault> {
    let mut parts = Path::new(id).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(_)), None) if !id.starts_with('.') => {
            Ok(root.join("artifacts").join(id))
        }
        _ => Err(Fault::new("invalid_task_id", "Task ID is not a file name.")),
    }
}

fn timestamp() -> Result<i64, Fault> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs().min(i64::MAX as u64) as i64)
        .map_err(|error| Fault::new("clock_error", error.to_string()))
}

/// How a request picks one project among the projects that share a repository.
#[derive(Clone, Copy)]
enum Scope<'a> {
    /// Registration selects the project for exactly the given directory.
    Exact,
    /// A task path belongs to the deepest project that contains it.
    Containing,
    /// A territory task stays in the project with this subdirectory.
    Territory(&'a str),
}

/// The project that a territory task starts in.
struct Territory<'a> {
    project_id: &'a str,
    subdirectory: &'a str,
    hex: Option<crate::core::layout::HexCell>,
}

fn project(
    transaction: &Transaction<'_>,
    repo_path: &str,
    scope: Scope<'_>,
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
    let crate::git::Discovery {
        root,
        prefix,
        registration,
    } = crate::git::inspect(repo_path, &config.default_base_branch)?;
    let subdirectory = match scope {
        Scope::Territory(subdirectory) => subdirectory.to_owned(),
        Scope::Exact | Scope::Containing => prefix.clone(),
    };
    let mut existing = match scope {
        Scope::Containing => deepest_project(transaction, &root, &subdirectory)?,
        Scope::Exact | Scope::Territory(_) => project_at(transaction, &root, &subdirectory)?,
    };
    if existing.is_none() && repo_path != root {
        // Databases from before Git root discovery can hold the path as the user gave it,
        // with no subdirectory. Adopt that row as the project for the directory of that path.
        // If a current row already has that directory, keep it and leave the old row.
        // This case occurs for territory tasks, whose subdirectory comes from the request
        // instead of from Git, so the first lookup can miss the current row.
        if let Some(mut legacy) = project_at(transaction, repo_path, "")? {
            existing = match project_at(transaction, &root, &prefix)? {
                Some(current) => Some(current),
                None => {
                    legacy.subdirectory = prefix;
                    Some(legacy)
                }
            };
        }
    }
    if let Some(mut project) = existing {
        if hex.is_some() || name.is_some_and(|name| name != project.name) {
            return Err(Fault::new(
                "project_exists",
                format!("That repository already belongs to {}.", project.name),
            ));
        }
        project.registration = Some(registration);
        project.repo_path = root;
        transaction.execute(
            "UPDATE projects SET registration=?1,repo_path=?3,subdirectory=?4 WHERE id=?2",
            params![
                serde_json::to_string(&project.registration)?,
                project.id,
                project.repo_path,
                project.subdirectory
            ],
        )?;
        return Ok(project);
    }
    let default_name = if subdirectory.is_empty() {
        root.as_str()
    } else {
        subdirectory.as_str()
    };
    let project = Project {
        registration: Some(registration),
        id: Uuid::new_v4().to_string(),
        name: name.map_or_else(
            || {
                Path::new(default_name)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            },
            str::to_owned,
        ),
        repo_path: root,
        created_at: now,
        subdirectory,
    };
    transaction.execute(
        "INSERT INTO projects(id,name,repo_path,created_at,registration,subdirectory)
         VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            project.id,
            project.name,
            project.repo_path,
            project.created_at,
            serde_json::to_string(&project.registration)?,
            project.subdirectory
        ],
    )?;
    layout::initialize_project(transaction, &project.id)?;
    hex_layout::project(transaction, &project.id, hex)?;
    Ok(project)
}

fn project_at(
    connection: &Connection,
    repo_path: &str,
    subdirectory: &str,
) -> Result<Option<Project>, Fault> {
    Ok(connection
        .query_row(
            &format!(
                "SELECT {PROJECT_FIELDS} FROM projects WHERE repo_path=?1 AND subdirectory=?2"
            ),
            params![repo_path, subdirectory],
            read_project,
        )
        .optional()?)
}

/// Returns the project in `root` with the longest subdirectory that contains `prefix`.
fn deepest_project(
    connection: &Connection,
    root: &str,
    prefix: &str,
) -> Result<Option<Project>, Fault> {
    let mut statement = connection.prepare(&format!(
        "SELECT {PROJECT_FIELDS} FROM projects WHERE repo_path=?1"
    ))?;
    let mut deepest: Option<Project> = None;
    for project in statement.query_map([root], read_project)? {
        let project = project?;
        let deeper = deepest
            .as_ref()
            .is_none_or(|best| project.subdirectory.len() > best.subdirectory.len());
        if deeper && contains(&project.subdirectory, prefix) {
            deepest = Some(project);
        }
    }
    Ok(deepest)
}

/// Reports whether the project `subdirectory` holds the repository directory `prefix`.
fn contains(subdirectory: &str, prefix: &str) -> bool {
    subdirectory.is_empty()
        || prefix
            .strip_prefix(subdirectory)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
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
    territory: Option<Territory<'_>>,
    config: &crate::config::Config,
    mode: crate::core::models::ExecutionMode,
) -> Result<ResponseBody, Fault> {
    if territory.is_none() {
        draft
            .validate()
            .map_err(|message| Fault::new("validation", message))?;
    }
    let now = timestamp()?;
    let scope = territory.as_ref().map_or(Scope::Containing, |territory| {
        Scope::Territory(territory.subdirectory)
    });
    let project = project(
        transaction,
        &draft.repo_path,
        scope,
        None,
        None,
        now,
        config,
    )?;
    if territory
        .as_ref()
        .is_some_and(|territory| territory.project_id != project.id)
    {
        return Err(Fault::new(
            "repository",
            "The selected project's repository now resolves to a different project.",
        ));
    }
    let id = Uuid::new_v4();
    let title = if draft.title.trim().is_empty() {
        task_title::generate(id)
    } else {
        draft.title.clone()
    };
    let todo = Todo {
        checkout: None,
        execution: None,
        latest_run: None,
        sessions: Vec::new(),
        has_started_run: false,
        task_report: None,
        latest_output_id: None,
        latest_step_event_id: None,
        latest_workflow_id: None,
        managed: None,
        planned: Some(prepare_planned(
            config,
            &project.repo_path,
            draft.base_branch.as_deref(),
            mode,
        )?),
        id: id.to_string(),
        project_id: project.id.clone(),
        title,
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
        territory.and_then(|territory| territory.hex),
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
    let project = project(
        transaction,
        &draft.repo_path,
        Scope::Containing,
        None,
        None,
        now,
        config,
    )?;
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
    mut change: Change,
    now: i64,
) -> Result<ResponseBody, Fault> {
    change.todo.project_run();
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

const TASK_FIELDS: &str = "id,project_id,title,objective,acceptance,revision,created_at,updated_at,
    planned,status,managed,
    (SELECT record FROM executions WHERE workstream_id=tasks.id AND kind='autonomous' ORDER BY rowid DESC LIMIT 1),
    checkout,task_report,
    (SELECT max(id) FROM task_outputs WHERE task_id=tasks.id),
    (SELECT max(id) FROM task_workflows WHERE task_id=tasks.id),
    EXISTS(SELECT 1 FROM executions WHERE workstream_id=tasks.id AND json_type(record,'$.process')='object'),
    (SELECT json_group_array(json(summary)) FROM (
        SELECT summary FROM task_session_status
        WHERE workstream_id=tasks.id AND (active=1 OR ordinal=(
            SELECT ordinal FROM task_session_status WHERE workstream_id=tasks.id
            ORDER BY active DESC,ordinal DESC LIMIT 1))
        ORDER BY active DESC,ordinal DESC)),
    (SELECT max(id) FROM task_step_events WHERE task_id=tasks.id)";

fn todo(connection: &Connection, id: &str) -> Result<Todo, Fault> {
    connection
        .query_row(
            &format!("SELECT {TASK_FIELDS} FROM tasks WHERE id=?1 AND deleted_at IS NULL"),
            [id],
            read_todo,
        )
        .optional()?
        .ok_or_else(|| Fault::new("not_found", "Todo does not exist"))
}

fn read_todo(row: &Row<'_>) -> rusqlite::Result<Todo> {
    Ok(Todo {
        managed: read_json(row, 10)?,
        execution: read_json(row, 11)?,
        latest_run: None,
        sessions: read_json(row, 17)?.unwrap_or_default(),
        has_started_run: row.get(16)?,
        task_report: read_json(row, 13)?,
        latest_output_id: row.get(14)?,
        latest_step_event_id: row.get(18)?,
        latest_workflow_id: row.get(15)?,
        checkout: read_json(row, 12)?,
        planned: read_json(row, 8)?,
        id: row.get(0)?,
        project_id: row.get(1)?,
        title: row.get(2)?,
        objective: row.get(3)?,
        acceptance: row.get(4)?,
        status: serde_json::from_value(serde_json::Value::String(row.get(9)?)).map_err(
            |error| {
                rusqlite::Error::FromSqlConversionFailure(
                    9,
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

const PROJECT_FIELDS: &str = "id,name,repo_path,created_at,registration,subdirectory";

fn read_project(row: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        registration: read_json(row, 4)?,
        id: row.get(0)?,
        name: row.get(1)?,
        repo_path: row.get(2)?,
        created_at: row.get(3)?,
        subdirectory: row.get(5)?,
    })
}

fn project_by_id(connection: &Connection, id: &str) -> rusqlite::Result<Project> {
    connection.query_row(
        &format!("SELECT {PROJECT_FIELDS} FROM projects WHERE id=?1"),
        [id],
        read_project,
    )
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
    let mut statement = connection.prepare(&format!(
        "SELECT {TASK_FIELDS} FROM tasks WHERE deleted_at IS NULL ORDER BY rowid"
    ))?;
    bounded_rows(statement.query_map([], |row| {
        let mut task = read_todo(row)?;
        task.project_run();
        Ok(task)
    })?)
}

fn projects(connection: &Connection) -> Result<Vec<Project>, Fault> {
    let mut statement = connection.prepare(&format!(
        "SELECT {PROJECT_FIELDS} FROM projects ORDER BY rowid"
    ))?;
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
        let mut event = Event {
            sequence: row.get(0)?,
            id: row.get(1)?,
            workstream_id: row.get(2)?,
            event_type: row.get(3)?,
            timestamp: row.get(4)?,
            payload: serde_json::from_str(&payload)?,
        };
        if let crate::ipc::protocol::EventPayload::Todo(change) = &mut event.payload {
            change.todo.project_run();
        }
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
#[path = "layout_tests.rs"]
mod layout_tests;
