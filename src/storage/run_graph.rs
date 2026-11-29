//! Task-scoped reads for the plan and verified child activity.

use rusqlite::{Connection, Transaction, params};

use crate::core::execution::Execution;
use crate::core::run_activity::{MAX_OBSERVATIONS, Observation};
use crate::ipc::{Fault, ResponseBody};

/// Append each provider record once and keep the retained series bounded.
pub(super) fn append(
    transaction: &Transaction<'_>,
    run: &Execution,
    observations: &[Observation],
) -> Result<u32, Fault> {
    let Some(lead) = &run.lead else {
        return Ok(0);
    };
    let available = MAX_OBSERVATIONS.saturating_sub(lead.activity_revision);
    let mut added = 0;
    for observation in observations {
        if added == available {
            break;
        }
        let inserted = transaction.execute(
            "INSERT INTO run_child_activity(run_id,record_id,observation) VALUES(?1,?2,?3)
             ON CONFLICT(run_id,record_id) DO NOTHING",
            params![
                run.id,
                observation.record_id,
                serde_json::to_string(observation)?,
            ],
        )?;
        if inserted != 0 {
            added += 1;
        }
    }
    Ok(added)
}

pub(super) fn read(
    connection: &Connection,
    task_id: &str,
    run_id: &str,
) -> Result<ResponseBody, Fault> {
    let run = super::execution::owned(connection, task_id, run_id)?;
    if run.lead.is_none() {
        return Err(Fault::new("not_found", "No lead run for this graph."));
    }
    let mut statement = connection.prepare(
        "SELECT observation FROM run_child_activity WHERE run_id=?1 ORDER BY id LIMIT ?2",
    )?;
    let observations = statement
        .query_map(params![run_id, MAX_OBSERVATIONS], |row| {
            row.get::<_, String>(0)
        })?
        .map(|row| Ok(serde_json::from_str(&row?)?))
        .collect::<Result<Vec<Observation>, Fault>>()?;
    Ok(ResponseBody::RunGraph {
        workflow: super::task_workflows::latest(connection, task_id)?,
        observations,
    })
}
