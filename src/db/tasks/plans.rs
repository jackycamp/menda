//! Append-only plan revisions. The task feed carries only the latest revision ID.

use rusqlite::{Connection, Row, Transaction, params};

use crate::core::execution::Execution;
use crate::core::task_plan::{Plan, SavedPlan};
use crate::ipc::{Fault, ResponseBody};

use super::todo;
use crate::db::rows::read_json;

const PAGE_SIZE: u16 = 8;

pub(in crate::db) fn append(
    transaction: &Transaction<'_>,
    run: &Execution,
    plan: &Plan,
    now: i64,
) -> Result<i64, Fault> {
    transaction.execute(
        "INSERT INTO task_workflows(task_id,run_id,reported_at,plan) VALUES(?1,?2,?3,?4)",
        params![run.task_id, run.id, now, serde_json::to_string(plan)?],
    )?;
    Ok(transaction.last_insert_rowid())
}

pub(in crate::db) fn page(
    connection: &Connection,
    task_id: &str,
    before: Option<i64>,
) -> Result<ResponseBody, Fault> {
    let _ = todo(connection, task_id)?;
    let mut statement = connection.prepare(&format!(
        "{SELECT_WORKFLOW} AND (?2 IS NULL OR id<?2) ORDER BY id DESC LIMIT ?3"
    ))?;
    let mut workflows = statement
        .query_map(params![task_id, before, PAGE_SIZE + 1], read)?
        .collect::<Result<Vec<_>, _>>()?;
    let next = if workflows.len() > usize::from(PAGE_SIZE) {
        workflows.pop();
        workflows.last().map(|workflow| workflow.id)
    } else {
        None
    };
    Ok(ResponseBody::TaskWorkflows { workflows, next })
}

fn read(row: &Row<'_>) -> rusqlite::Result<SavedPlan> {
    Ok(SavedPlan {
        revision: row.get(4)?,
        id: row.get(0)?,
        run_id: row.get(1)?,
        reported_at: row.get(2)?,
        plan: read_json(row, 3)?.ok_or_else(|| {
            rusqlite::Error::InvalidColumnType(3, "plan".into(), rusqlite::types::Type::Null)
        })?,
    })
}

const SELECT_WORKFLOW: &str = "SELECT id,run_id,reported_at,plan,
    (SELECT count(*) FROM task_workflows prior WHERE prior.task_id=?1 AND prior.id<=task_workflows.id)
    FROM task_workflows WHERE task_id=?1";

pub(in crate::db) fn graph(connection: &Connection, id: &str) -> Result<ResponseBody, Fault> {
    use crate::core::task_plan::Graph;
    use rusqlite::OptionalExtension;
    let _ = todo(connection, id)?;
    let Some(workflow) = connection
        .query_row(
            &format!("{SELECT_WORKFLOW} ORDER BY id DESC LIMIT 1"),
            [id],
            read,
        )
        .optional()?
    else {
        return Ok(ResponseBody::TaskPlan { graph: None });
    };
    let mut query=connection.prepare(
        "SELECT state FROM task_step_events WHERE task_id=?1 AND step_id=?2 ORDER BY id DESC LIMIT 1",
    )?;
    let mut states = std::collections::BTreeMap::new();
    for step in &workflow.plan.steps {
        if let Some(state) = query
            .query_row(params![id, step.id], |row| row.get::<_, String>(0))
            .optional()?
        {
            states.insert(
                step.id.clone(),
                serde_json::from_value(serde_json::Value::String(state))?,
            );
        }
    }
    Ok(ResponseBody::TaskPlan {
        graph: Some(Graph { workflow, states }),
    })
}
