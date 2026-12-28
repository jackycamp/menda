//! Schema version, runs migrations in order.

use anyhow::{Result, anyhow, bail};
use rusqlite::{Connection, OptionalExtension, Transaction};
use uuid::Uuid;

use crate::core::task::ExecutionMode;

use super::layout;

type Hook = fn(&Transaction<'_>) -> Result<()>;

struct Migration {
    sql: &'static str,
    before: Option<Hook>,
    after: Option<Hook>,
    foreign_keys_off: bool,
}

impl Migration {
    const fn sql(sql: &'static str) -> Self {
        Self {
            sql,
            before: None,
            after: None,
            foreign_keys_off: false,
        }
    }

    const fn before(self, hook: Hook) -> Self {
        Self {
            before: Some(hook),
            ..self
        }
    }

    const fn after(self, hook: Hook) -> Self {
        Self {
            after: Some(hook),
            ..self
        }
    }

    const fn foreign_keys_off(self) -> Self {
        Self {
            foreign_keys_off: true,
            ..self
        }
    }
}

const MIGRATIONS: &[Migration] = &[
    Migration::sql(include_str!("migrations/001_initial_schema.sql")).after(insert_database_id),
    Migration::sql(include_str!(
        "migrations/002_registration_planning_and_events.sql"
    )),
    Migration::sql(include_str!("migrations/003_task_soft_deletion.sql")),
    Migration::sql(include_str!("migrations/004_workflow_and_attempts.sql")).foreign_keys_off(),
    Migration::sql(include_str!("migrations/005_managed_workspaces.sql")),
    Migration::sql(include_str!(
        "migrations/006_executions_and_cancellation.sql"
    ))
    .foreign_keys_off(),
    Migration::sql(include_str!("migrations/007_checkout_identity.sql")),
    Migration::sql(include_str!("migrations/008_review_snapshots.sql")),
    Migration::sql(include_str!("migrations/009_execution_history.sql")),
    Migration::sql(include_str!("migrations/010_map_positions.sql")),
    Migration::sql(include_str!("migrations/011_main_sessions.sql")),
    Migration::sql(include_str!("migrations/012_hex_coordinates.sql")).after(backfill_hexes),
    Migration::sql(include_str!(
        "migrations/013_allow_blank_task_objectives.sql"
    ))
    .foreign_keys_off(),
    Migration::sql(include_str!("migrations/014_rename_todos_to_tasks.sql")),
    Migration::sql(include_str!("migrations/015_task_status_report.sql")),
    Migration::sql(include_str!("migrations/016_task_outputs.sql")),
    Migration::sql(include_str!("migrations/017_task_workflows.sql")),
    Migration::sql(include_str!("migrations/018_interactive_sessions.sql")),
    Migration::sql(include_str!("migrations/019_session_attention.sql")),
    Migration::sql(include_str!("migrations/020_task_step_events.sql")),
    Migration::sql(include_str!("migrations/021_session_status.sql"))
        .before(add_missing_attention_clock),
    Migration::sql(include_str!("migrations/022_map_view.sql")),
    Migration::sql(include_str!("migrations/023_window_state.sql")),
    Migration::sql(include_str!("migrations/024_task_menu_state.sql")),
    Migration::sql(include_str!("migrations/025_task_links.sql")),
    Migration::sql(include_str!("migrations/026_task_manual_status.sql")),
    Migration::sql(include_str!("migrations/027_unread_reply.sql")),
];

pub(crate) const SCHEMA_VERSION: u32 = MIGRATIONS.len() as u32;

pub(super) fn apply(connection: &mut Connection) -> Result<()> {
    let version: u32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > SCHEMA_VERSION {
        bail!("unsupported database schema {version}; Menda supports schema {SCHEMA_VERSION}");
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
            .map(|json| serde_json::from_str::<ExecutionMode>(&json))
            .transpose()?
            .unwrap_or_default();
        // Archived simulation data opens normally. Retired fixture execution data does not.
        if saved_mode == ExecutionMode::FixtureExecution {
            bail!(
                "this data directory was created by the retired --fixture-execution mode; use a separate directory"
            );
        }
    }
    for (migration, target) in MIGRATIONS.iter().zip(1..).skip(version as usize) {
        // SQLite ignores the foreign_keys pragma inside a transaction.
        if migration.foreign_keys_off {
            connection.pragma_update(None, "foreign_keys", "OFF")?;
        }
        let result = run(connection, migration, target);
        if migration.foreign_keys_off {
            connection.pragma_update(None, "foreign_keys", "ON")?;
        }
        result?;
    }
    connection.execute(
        "INSERT INTO metadata(key,value) VALUES('execution_mode',?1)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value<>excluded.value",
        [serde_json::to_string(&ExecutionMode::Preparation)?],
    )?;
    Ok(())
}

fn run(connection: &mut Connection, migration: &Migration, target: u32) -> Result<()> {
    let transaction = connection.transaction()?;
    if let Some(before) = migration.before {
        before(&transaction)?;
    }
    transaction.execute_batch(migration.sql)?;
    if let Some(after) = migration.after {
        after(&transaction)?;
    }
    if migration.foreign_keys_off {
        check_foreign_keys(&transaction)?;
    }
    transaction.pragma_update(None, "user_version", target)?;
    transaction.commit()?;
    Ok(())
}

fn insert_database_id(transaction: &Transaction<'_>) -> Result<()> {
    transaction.execute(
        "INSERT INTO metadata(key,value) VALUES('database_id', ?1)",
        [Uuid::new_v4().to_string()],
    )?;
    Ok(())
}

fn backfill_hexes(transaction: &Transaction<'_>) -> Result<()> {
    layout::backfill_v12(transaction).map_err(|error| anyhow!("{error}"))
}

// Published schemas 19 and 20 can have the original attention table.
// Install its additive fields without re-running the attention backfill.
fn add_missing_attention_clock(transaction: &Transaction<'_>) -> Result<()> {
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
    Ok(())
}

fn check_foreign_keys(transaction: &Transaction<'_>) -> Result<()> {
    let valid: bool = transaction.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
        [],
        |row| row.get(0),
    )?;
    if !valid {
        bail!("database foreign key validation failed after migration");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::MIGRATIONS;

    #[test]
    fn each_sql_file_ends_by_setting_its_list_position_as_the_schema_version() {
        for (migration, version) in MIGRATIONS.iter().zip(1..) {
            assert!(
                migration
                    .sql
                    .replace(' ', "")
                    .trim_end()
                    .ends_with(&format!("PRAGMAuser_version={version};")),
                "migration {version}"
            );
        }
    }
}
