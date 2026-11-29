//! Read retired workflow attempts and archive any unfinished fixed workflow on startup.

use rusqlite::{Connection, params};

use super::{Store, read_project, record_change, timestamp, todo};
use crate::core::models::{Attempt, AttemptResult, TodoStatus};
use crate::core::workflow::Phase;
use crate::ipc::{Change, Fault};

impl Store {
    pub(super) fn archive_unfinished_workflows(&mut self) -> Result<(), Fault> {
        let ids = {
            let mut statement = self.connection.prepare(
                "SELECT id FROM tasks WHERE deleted_at IS NULL AND json_extract(workflow,'$.phase.state') IN ('queued','running')",
            )?;
            statement
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for id in ids {
            let transaction = self.connection.transaction()?;
            let mut task = todo(&transaction, &id)?;
            let workflow = task
                .workflow
                .as_mut()
                .ok_or_else(|| Fault::new("history", "Saved workflow missing."))?;
            let continuation = match workflow.phase {
                Phase::Queued { step } | Phase::Running { step, .. } => Some(step),
                _ => None,
            };
            workflow.phase = Phase::Blocked {
                reason: "The fixed workflow was retired. Its history remains available.".into(),
                requested_information: None,
                continuation,
                response: None,
                recoverable: false,
            };
            let now = timestamp()?;
            task.status = TodoStatus::Blocked;
            task.updated_at = now;
            task.revision += 1;
            transaction.execute(
                "UPDATE attempts SET finished_at=?1,result=?2 WHERE workstream_id=?3 AND finished_at IS NULL",
                params![now, serde_json::to_string(&AttemptResult::Interrupted)?, id],
            )?;
            transaction.execute(
                "UPDATE tasks SET status='blocked',revision=?1,updated_at=?2,workflow=?3 WHERE id=?4",
                params![task.revision, now, serde_json::to_string(workflow)?, id],
            )?;
            let project = transaction.query_row(
                "SELECT id,name,repo_path,created_at,registration FROM projects WHERE id=?1",
                [&task.project_id],
                read_project,
            )?;
            record_change(
                &transaction,
                &self.database_id,
                "WorkflowArchived",
                Change {
                    project,
                    todo: task,
                },
                now,
            )?;
            transaction.commit()?;
        }
        Ok(())
    }
}

pub(super) fn attempts(connection: &Connection, id: &str) -> Result<Vec<Attempt>, Fault> {
    let mut statement=connection.prepare("SELECT id,step,pass,attempt_number,session_id,started_at,finished_at,result,artifact_path FROM attempts WHERE workstream_id=?1 ORDER BY rowid")?;
    let rows = statement.query_map([id], |row| {
        Ok(Attempt {
            id: row.get(0)?,
            step: serde_json::from_str(&row.get::<_, String>(1)?).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    1,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?,
            pass: row.get(2)?,
            attempt_number: row.get(3)?,
            session_id: row.get(4)?,
            started_at: row.get(5)?,
            finished_at: row.get(6)?,
            result: super::read_json(row, 7)?,
            artifact_path: row.get(8)?,
        })
    })?;
    super::bounded_rows(rows)
}
