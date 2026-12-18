//! Schema version, runs migrations in order.

use anyhow::{Result, anyhow, bail};
use rusqlite::{Connection, OptionalExtension};
use uuid::Uuid;

use crate::core::task::ExecutionMode;

use super::layout;

pub(crate) const SCHEMA_VERSION: u32 = 26;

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
        let violations: i64 =
            connection.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })?;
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
        layout::backfill_v12(&transaction).map_err(|error| anyhow!("{error}"))?;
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
    // Published schemas 19 and 20 can have the original attention table.
    // Install its additive fields without re-running the attention backfill.
    if version < 21 {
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
        transaction.execute_batch(include_str!("migrations/021_session_status.sql"))?;
        transaction.commit()?;
    }
    if version < 22 {
        let transaction = connection.transaction()?;
        transaction.execute_batch(include_str!("migrations/022_map_view.sql"))?;
        transaction.commit()?;
    }
    if version < 23 {
        let transaction = connection.transaction()?;
        transaction.execute_batch(include_str!("migrations/023_window_state.sql"))?;
        transaction.commit()?;
    }
    if version < 24 {
        let transaction = connection.transaction()?;
        transaction.execute_batch(include_str!("migrations/024_task_menu_state.sql"))?;
        transaction.commit()?;
    }
    if version < 25 {
        let transaction = connection.transaction()?;
        transaction.execute_batch(include_str!("migrations/025_task_links.sql"))?;
        transaction.commit()?;
    }
    if version < 26 {
        let transaction = connection.transaction()?;
        transaction.execute_batch(include_str!("migrations/026_task_manual_status.sql"))?;
        transaction.commit()?;
    }
    connection.execute(
        "INSERT INTO metadata(key,value) VALUES('execution_mode',?1)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value<>excluded.value",
        [serde_json::to_string(&ExecutionMode::Preparation)?],
    )?;
    Ok(())
}
