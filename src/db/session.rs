//! Agent run rows: start, resume, attention, stop, workspace.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::core::agent::Provider;
use crate::core::exec::{
    Execution, Kind, Phase, ProcessIdentity, ProviderSession, Spec, WorkspaceIdentity,
};
use crate::core::task::TaskStatus;
use crate::ipc::{Change, Fault, ResponseBody};

use super::events::record_change;
use super::project::read_project;
use super::rows::timestamp;
use super::task::todo;

pub(crate) fn load(connection: &Connection, id: &str) -> Result<Execution, Fault> {
    let json: String = connection
        .query_row("SELECT record FROM executions WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .optional()?
        .ok_or_else(|| Fault::new("not_found", "execution does not exist"))?;
    Ok(serde_json::from_str(&json)?)
}
pub(crate) fn owned(
    connection: &Connection,
    id: &str,
    execution_id: &str,
) -> Result<Execution, Fault> {
    let record: Option<String> = connection
        .query_row(
            "SELECT e.record FROM executions e JOIN tasks t ON t.id=e.workstream_id
             WHERE e.id=?1 AND t.id=?2 AND t.deleted_at IS NULL",
            params![execution_id, id],
            |row| row.get(0),
        )
        .optional()?;
    let execution: Execution = serde_json::from_str(
        &record
            .ok_or_else(|| Fault::new("not_found", "Execution does not belong to this task."))?,
    )?;
    if execution.task_id != id || execution.id != execution_id {
        return Err(Fault::new(
            "execution",
            "Saved execution identity does not match its owner.",
        ));
    }

    Ok(execution)
}

pub(crate) fn history(
    connection: &Connection,
    id: &str,
    after: Option<&str>,
) -> Result<(Vec<Execution>, Option<String>), Fault> {
    let start = if let Some(after) = after {
        connection
            .query_row(
                "SELECT rowid FROM executions WHERE id=?1 AND workstream_id=?2",
                params![after, id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .ok_or_else(|| {
                Fault::new("not_found", "History cursor does not belong to this task.")
            })?
    } else {
        0
    };
    let mut query = connection.prepare(
        "SELECT record FROM executions WHERE workstream_id=?1 AND rowid>?2 ORDER BY rowid",
    )?;
    let mut records: Vec<Execution> = Vec::new();
    let mut size = 0;
    for row in query.query_map(params![id, start], |r| r.get::<_, String>(0))? {
        let record: Execution = serde_json::from_str(&row?)?;
        let bytes = serde_json::to_vec(&record)?.len() + 1;
        if size + bytes > super::rows::MAX_LISTED_BYTES {
            let previous = records.last().ok_or_else(|| {
                Fault::new(
                    "history_limit",
                    "A saved execution exceeds the history page size.",
                )
            })?;
            let next = previous.id.clone();
            return Ok((records, Some(next)));
        }
        records.push(record);
        size += bytes;
    }
    Ok((records, None))
}
fn persist(
    transaction: &Transaction<'_>,
    database: &str,
    execution: &Execution,
    status: TaskStatus,
    kind: &str,
) -> Result<ResponseBody, Fault> {
    // Preserve unmodeled data in historical rows while recording process state.
    transaction.execute(
        "UPDATE executions SET record=json_set(
             CASE WHEN ?1 IS NULL THEN record ELSE json_set(record,'$.lead',json(?1)) END,
             '$.phase',json(?2), '$.process',json(?3), '$.finished_at',json(?4)),
             active=?5 WHERE id=?6",
        params![
            execution
                .provider_session
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
            serde_json::to_string(&execution.phase)?,
            serde_json::to_string(&execution.process)?,
            serde_json::to_string(&execution.finished_at)?,
            if execution.provider_session.is_some() {
                execution.phase.active()
            } else {
                !execution.phase.stopped()
            },
            execution.id
        ],
    )?;
    let attention = match execution.phase {
        Phase::Finished { success: true, .. } => Some(crate::core::exec::Attention::Finished),
        Phase::Finished { .. } | Phase::Interrupted { .. } => {
            Some(crate::core::exec::Attention::Failed)
        }
        _ => None,
    };
    if let Some(attention) = attention {
        set_attention(transaction, &execution.id, attention)?;
    }
    let mut task = todo(transaction, &execution.task_id)?;
    task.status = status;
    task.revision += 1;
    task.updated_at = timestamp()?;
    transaction.execute(
        "UPDATE tasks SET status=?1,revision=?2,updated_at=?3 WHERE id=?4",
        params![
            serde_json::to_value(status)?.as_str(),
            task.revision,
            task.updated_at,
            task.id
        ],
    )?;
    let project = transaction.query_row(
        "SELECT id,name,repo_path,created_at,registration FROM projects WHERE id=?1",
        [&task.project_id],
        read_project,
    )?;
    record_change(
        transaction,
        database,
        kind,
        Change {
            project,
            todo: task,
        },
        timestamp()?,
    )
}
// Menda does not start a replacement or signal the recorded process.
pub(super) fn fence_historical(
    connection: &mut Connection,
    database_id: &str,
) -> Result<(), Fault> {
    let records = {
        let mut stmt = connection
            .prepare("SELECT record FROM executions WHERE active=1 AND kind='autonomous'")?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?
    };
    for record in records {
        let mut execution: Execution = serde_json::from_str(&record)?;
        if matches!(execution.phase, Phase::Interrupted { .. }) {
            // Earlier versions kept interrupted lead runs in the runtime slot.
            if execution.provider_session.is_some() {
                connection.execute(
                    "UPDATE executions SET active=0 WHERE id=?1",
                    [&execution.id],
                )?;
            }
            continue;
        }
        let observation = execution
            .process
            .as_ref()
            .map(|p| match rustix::process::Pid::from_raw(p.pid as i32) {
                Some(pid) => format!(
                    "recorded leader currently observable: {}",
                    rustix::process::test_kill_process(pid).is_ok()
                ),
                None => "invalid recorded PID".into(),
            })
            .unwrap_or_else(|| "spawn ownership metadata absent".into());
        execution.phase = Phase::Interrupted {
            stopped: false,
            reason: format!(
                "The daemon restarted. Menda cannot confirm termination ({observation}). Menda kept ownership and did not start a replacement."
            ),
        };
        execution.finished_at = Some(timestamp()?);
        let transaction = connection.transaction()?;
        let (status, kind) = if execution.provider_session.is_some() {
            (
                todo(&transaction, &execution.task_id)?.status,
                "RunInterrupted",
            )
        } else {
            (TaskStatus::Blocked, "ExecutionInterrupted")
        };
        persist(&transaction, database_id, &execution, status, kind)?;
        transaction.commit()?;
    }
    Ok(())
}

pub(super) fn set_attention(
    tx: &Transaction,
    id: &str,
    state: crate::core::exec::Attention,
) -> Result<(), Fault> {
    set_attention_at(tx, id, state, crate::core::exec::attention_time())
}
fn set_attention_at(
    tx: &Transaction,
    id: &str,
    state: crate::core::exec::Attention,
    observed_at: i64,
) -> Result<(), Fault> {
    tx.execute("UPDATE executions SET attention=?1,attention_observed_at=?3 WHERE id=?2 AND attention_observed_at<=?3",
        params![state.as_str(),id,observed_at.min(crate::core::exec::attention_time())])?;
    Ok(())
}

pub(crate) fn start(
    tx: &Transaction,
    database: &str,
    config: &crate::config::Config,
    task_id: &str,
    provider: Provider,
    parent: Option<&str>,
    owner_pid: u32,
) -> Result<ResponseBody, Fault> {
    let task = todo(tx, task_id)?;
    let (provider, workspace, command, session_id) = if let Some(id) = parent {
        let prior = owned(tx, task_id, id)?;
        let lead = prior
            .provider_session
            .ok_or_else(|| Fault::new("session", "Missing provider session."))?;
        if !prior.phase.stopped() {
            return Err(Fault::new(
                "busy",
                "The saved session must be stopped before resume.",
            ));
        }
        let id = lead
            .session_id
            .ok_or_else(|| Fault::new("session", "Missing provider session ID."))?;
        verify(&lead.workspace)?;
        (
            lead.provider,
            lead.workspace,
            prior.spec.executable,
            Some(id),
        )
    } else {
        (
            provider,
            resolve(tx, &task.project_id)?,
            config.agent_command(provider).to_path_buf(),
            None,
        )
    };
    let id = uuid::Uuid::new_v4().to_string();
    let session_id = session_id.or_else(|| (provider == Provider::Claude).then(|| id.clone()));
    let execution = Execution {
        id: id.clone(),
        task_id: task_id.into(),
        launch_token: None,
        kind: Kind::Interactive,
        parent_execution_id: parent.map(str::to_owned),
        fixture: None,
        provider_session: Some(ProviderSession {
            provider,
            workspace: workspace.clone(),
            session_id: session_id.clone(),
        }),
        spec: Spec {
            executable: command.clone(),
            arguments: None,
            directory: workspace.path.clone(),
            prompt: None,
            timeout_seconds: None,
            output_limit: None,
            artifacts: None,
            permission: None,
        },
        phase: Phase::LaunchIntended,
        process: None,
        cancellation_requested: None,
        intended_at: timestamp()?,
        finished_at: None,
    };
    tx.execute("INSERT INTO executions(id,workstream_id,record,active,kind,parent_execution_id,owner_pid,attention) VALUES(?1,?2,?3,1,'interactive',?4,?5,'idle')",params![id,task_id,serde_json::to_string(&execution)?,parent,owner_pid])?;
    persist(tx, database, &execution, task.status, "InteractiveOpening")?;
    Ok(ResponseBody::InteractiveLaunch {
        provider,
        execution_id: id,
        session_id,
        directory: workspace.path,
        command,
    })
}

fn active(tx: &Transaction, id: &str) -> Result<Execution, Fault> {
    let run = load(tx, id)?;
    if !run.interactive() || !run.phase.active() {
        return Err(Fault::new(
            "invalid_state",
            "This interactive session is not active.",
        ));
    }
    Ok(run)
}
// Reports and provider signals accept only a session whose terminal process the desktop registered.
pub(crate) fn registered(tx: &Transaction, id: &str) -> Result<Execution, Fault> {
    let run = active(tx, id)?;
    if run.phase == Phase::LaunchIntended {
        return Err(Fault::new(
            "registration_pending",
            "The desktop is registering the terminal process.",
        ));
    }
    Ok(run)
}

pub(crate) fn started(
    tx: &Transaction,
    db: &str,
    id: &str,
    pid: u32,
) -> Result<ResponseBody, Fault> {
    let mut run = active(tx, id)?;
    if run.phase != Phase::LaunchIntended
        || i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .is_none()
    {
        return Err(Fault::new(
            "invalid_state",
            "Invalid interactive process registration.",
        ));
    }
    run.phase = Phase::Running;
    run.process = Some(ProcessIdentity {
        pid,
        group: pid,
        start_observation: "Desktop-owned PTY".into(),
    });
    persist(
        tx,
        db,
        &run,
        todo(tx, &run.task_id)?.status,
        "InteractiveStarted",
    )
}
pub(crate) fn exited(
    tx: &Transaction,
    db: &str,
    id: &str,
    code: Option<i32>,
) -> Result<ResponseBody, Fault> {
    let mut run = load(tx, id)?;
    // Reconciliation can observe a dead PID before a delayed desktop exit arrives.
    if !run.interactive()
        || (!run.phase.active() && !matches!(run.phase, Phase::Interrupted { .. }))
    {
        return Err(Fault::new(
            "invalid_state",
            "This interactive session has already ended.",
        ));
    }
    run.phase = Phase::Finished {
        success: code == Some(0),
        stopped: true,
        exit_code: code,
        reason: code.map_or_else(
            || "Terminal closed.".into(),
            |code| format!("Terminal exited ({code})."),
        ),
    };
    run.finished_at = Some(timestamp()?);
    persist(
        tx,
        db,
        &run,
        todo(tx, &run.task_id)?.status,
        "InteractiveExited",
    )
}
pub(super) fn reconcile(tx: &Transaction<'_>, database_id: &str) -> Result<bool, Fault> {
    let mut query = tx
        .prepare("SELECT record,owner_pid FROM executions WHERE kind='interactive' AND active=1")?;
    let records = query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(query);
    let mut changed = false;
    for (record, owner) in records {
        let mut run: Execution = serde_json::from_str(&record)?;
        // The owner covers the gap before PID registration. After registration, check the child.
        let dead = |pid: u32| {
            i32::try_from(pid)
                .ok()
                .and_then(rustix::process::Pid::from_raw)
                .is_none_or(|pid| {
                    rustix::process::test_kill_process(pid) == Err(rustix::io::Errno::SRCH)
                })
        };
        if run
            .process
            .as_ref()
            .map_or_else(|| dead(owner), |p| dead(p.pid))
        {
            run.phase = Phase::Interrupted {
                stopped: true,
                reason: "Interactive terminal process disappeared.".into(),
            };
            run.finished_at = Some(timestamp()?);
            persist(
                tx,
                database_id,
                &run,
                todo(tx, &run.task_id)?.status,
                "InteractiveInterrupted",
            )?;
            changed = true;
        }
    }
    Ok(changed)
}

pub(crate) fn attention(
    tx: &Transaction,
    db: &str,
    id: &str,
    state: Option<crate::core::exec::Attention>,
    provider_session_id: Option<&str>,
    observed_at: Option<i64>,
) -> Result<ResponseBody, Fault> {
    use crate::core::exec::Attention;
    let mut run = registered(tx, id)?;
    if let Some(id) = provider_session_id {
        uuid::Uuid::parse_str(id)
            .map_err(|_| Fault::new("validation", "Invalid provider session ID."))?;
        let lead = run
            .provider_session
            .as_mut()
            .ok_or_else(|| Fault::new("session", "Missing interactive provider."))?;
        // Background Codex threads inherit the lead's notify command.
        if state.is_some() && lead.session_id.as_deref() != Some(id) {
            return Ok(ResponseBody::SessionEventIgnored);
        }
        if lead.session_id.as_deref().is_some_and(|saved| saved != id) {
            return Err(Fault::new("session", "Provider session ID changed."));
        }
        lead.session_id = Some(id.into());
    }
    let Some(state) = state else {
        if provider_session_id.is_none() {
            return Err(Fault::new("validation", "Session identity is required."));
        }
        return persist(
            tx,
            db,
            &run,
            todo(tx, &run.task_id)?.status,
            "SessionIdentified",
        );
    };
    if matches!(state, Attention::Failed | Attention::Finished) {
        return Err(Fault::new(
            "validation",
            "Session event must be working, idle, or waiting.",
        ));
    }
    set_attention_at(
        tx,
        id,
        state,
        observed_at.unwrap_or_else(crate::core::exec::attention_time),
    )?;
    persist(
        tx,
        db,
        &run,
        todo(tx, &run.task_id)?.status,
        "SessionAttentionChanged",
    )
}

fn resolve(connection: &Connection, project_id: &str) -> Result<WorkspaceIdentity, Fault> {
    let path: String = connection.query_row(
        "SELECT repo_path FROM projects WHERE id=?1",
        [project_id],
        |row| row.get(0),
    )?;
    let identity = WorkspaceIdentity::read(Path::new(&path))
        .map_err(|error| Fault::new("workspace", error.to_string()))?;
    verify(&identity)?;
    Ok(identity)
}

fn verify(workspace: &WorkspaceIdentity) -> Result<(), Fault> {
    if !workspace.matches_directory() {
        return Err(Fault::new(
            "workspace",
            "The original workspace no longer matches the saved directory.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_directory_identity_rejects_a_replacement() {
        let directory = tempfile::tempdir().expect("workspace fixture");
        let path = directory.path().join("workspace");
        std::fs::create_dir(&path).expect("original workspace");
        let saved = WorkspaceIdentity::read(&path).expect("original identity");
        verify(&saved).expect("unchanged workspace");
        std::fs::rename(&path, directory.path().join("original")).expect("move the original");
        std::fs::create_dir(path).expect("replacement workspace");
        assert_eq!(
            verify(&saved).expect_err("reject the replacement").code,
            "workspace"
        );
    }
}
