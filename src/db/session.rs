//! Agent run rows: start, resume, attention, stop, workspace.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::core::agent::Provider;
use crate::core::exec::{
    Execution, Kind, Phase, ProcessIdentity, ProviderSession, Spec, WorkspaceIdentity,
};
use crate::core::task::{TaskStatus, UnreadReply, instructions};

use super::events::TaskChange;
use super::project::read_project;
use super::rows::timestamp;
use super::task::todo;
use super::{Error, RecordChange};

pub(crate) fn load(connection: &Connection, id: &str) -> Result<Execution, Error> {
    let json: String = connection
        .query_row("SELECT record FROM executions WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .optional()?
        .ok_or(Error::NotFound("execution does not exist"))?;
    Ok(serde_json::from_str(&json)?)
}
pub(crate) fn owned(
    connection: &Connection,
    id: &str,
    execution_id: &str,
) -> Result<Execution, Error> {
    let record: Option<String> = connection
        .query_row(
            "SELECT e.record FROM executions e JOIN tasks t ON t.id=e.workstream_id
             WHERE e.id=?1 AND t.id=?2 AND t.deleted_at IS NULL",
            params![execution_id, id],
            |row| row.get(0),
        )
        .optional()?;
    let execution: Execution = serde_json::from_str(
        &record.ok_or(Error::NotFound("Execution does not belong to this task."))?,
    )?;
    if execution.task_id != id || execution.id != execution_id {
        return Err(Error::Execution);
    }

    Ok(execution)
}

pub(crate) fn history(
    connection: &Connection,
    id: &str,
    after: Option<&str>,
) -> Result<(Vec<Execution>, Option<String>), Error> {
    let start = if let Some(after) = after {
        connection
            .query_row(
                "SELECT rowid FROM executions WHERE id=?1 AND workstream_id=?2",
                params![after, id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .ok_or(Error::NotFound(
                "History cursor does not belong to this task.",
            ))?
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
            let previous = records.last().ok_or(Error::HistoryLimit)?;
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
    execution: &Execution,
    status: TaskStatus,
    kind: &'static str,
) -> Result<TaskChange, Error> {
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
    Ok(TaskChange {
        event_type: kind,
        project,
        task,
        timestamp: timestamp()?,
    })
}
// Menda does not start a replacement or signal the recorded process.
pub(super) fn fence_historical(
    connection: &mut Connection,
    record_change: RecordChange,
) -> Result<(), Error> {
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
        record_change(
            &transaction,
            persist(&transaction, &execution, status, kind)?,
        )?;
        transaction.commit()?;
    }
    Ok(())
}

pub(super) fn set_attention(
    tx: &Transaction,
    id: &str,
    state: crate::core::exec::Attention,
) -> Result<(), Error> {
    set_attention_at(tx, id, state, crate::core::exec::attention_time())
}
fn set_attention_at(
    tx: &Transaction,
    id: &str,
    state: crate::core::exec::Attention,
    observed_at: i64,
) -> Result<(), Error> {
    tx.execute("UPDATE executions SET attention=?1,attention_observed_at=?3 WHERE id=?2 AND attention_observed_at<=?3",
        params![state.as_str(),id,observed_at.min(crate::core::exec::attention_time())])?;
    Ok(())
}

pub(crate) struct Launch {
    pub(crate) provider: Provider,
    pub(crate) execution_id: String,
    pub(crate) session_id: Option<String>,
    pub(crate) directory: PathBuf,
    pub(crate) command: PathBuf,
    pub(crate) prompt: Option<String>,
}

pub(crate) fn start(
    tx: &Transaction,
    config: &crate::config::Config,
    task_id: &str,
    provider: Provider,
    parent: Option<&str>,
    owner_pid: u32,
) -> Result<(Launch, TaskChange), Error> {
    let task = todo(tx, task_id)?;
    let (provider, workspace, command, session_id) = if let Some(id) = parent {
        let prior = owned(tx, task_id, id)?;
        let lead = prior
            .provider_session
            .ok_or(Error::Session("Missing provider session."))?;
        if !prior.phase.stopped() {
            return Err(Error::Busy);
        }
        let id = lead
            .session_id
            .ok_or(Error::Session("Missing provider session ID."))?;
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
    if parent.is_some()
        && let Some(reply) = task.unread_reply
        && owned(tx, task_id, &reply.execution_id)?.provider_session == execution.provider_session
    {
        tx.execute(
            "UPDATE tasks SET unread_reply=json_set(unread_reply,'$.pending_resume',?1) WHERE id=?2",
            params![id, task_id],
        )?;
    }
    let change = persist(tx, &execution, task.status, "InteractiveOpening")?;
    let prompt = if parent.is_none() && !task.has_started_run {
        instructions::checked(&task.objective)
            .ok()
            .map(str::to_owned)
    } else {
        None
    };
    let launch = Launch {
        provider,
        execution_id: id,
        session_id,
        directory: workspace.path,
        command,
        prompt,
    };
    Ok((launch, change))
}

fn active(tx: &Transaction, id: &str) -> Result<Execution, Error> {
    let run = load(tx, id)?;
    if !run.interactive() || !run.phase.active() {
        return Err(Error::InvalidState(
            "This interactive session is not active.",
        ));
    }
    Ok(run)
}
// Reports and provider signals accept only a session whose terminal process the desktop registered.
pub(crate) fn registered(tx: &Transaction, id: &str) -> Result<Execution, Error> {
    let run = active(tx, id)?;
    if run.phase == Phase::LaunchIntended {
        return Err(Error::RegistrationPending);
    }
    Ok(run)
}

pub(crate) fn started(tx: &Transaction, id: &str, pid: u32) -> Result<TaskChange, Error> {
    let mut run = active(tx, id)?;
    if run.phase != Phase::LaunchIntended
        || i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .is_none()
    {
        return Err(Error::InvalidState(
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
        &run,
        todo(tx, &run.task_id)?.status,
        "InteractiveStarted",
    )
}
pub(crate) fn exited(tx: &Transaction, id: &str, code: Option<i32>) -> Result<TaskChange, Error> {
    let mut run = load(tx, id)?;
    // Reconciliation can observe a dead PID before a delayed desktop exit arrives.
    if !run.interactive()
        || (!run.phase.active() && !matches!(run.phase, Phase::Interrupted { .. }))
    {
        return Err(Error::InvalidState(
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
        &run,
        todo(tx, &run.task_id)?.status,
        "InteractiveExited",
    )
}
pub(super) fn reconcile(tx: &Transaction<'_>, record_change: RecordChange) -> Result<bool, Error> {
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
            let change = persist(
                tx,
                &run,
                todo(tx, &run.task_id)?.status,
                "InteractiveInterrupted",
            )?;
            record_change(tx, change)?;
            changed = true;
        }
    }
    Ok(changed)
}

// Returns None when the event belongs to a background thread and changes nothing.
pub(crate) fn attention(
    tx: &Transaction,
    id: &str,
    state: Option<crate::core::exec::Attention>,
    provider_session_id: Option<&str>,
    observed_at: Option<i64>,
    turn_complete: bool,
) -> Result<Option<TaskChange>, Error> {
    use crate::core::exec::Attention;
    let mut run = registered(tx, id)?;
    if let Some(id) = provider_session_id {
        uuid::Uuid::parse_str(id)
            .map_err(|_| Error::Validation("Invalid provider session ID.".into()))?;
        let lead = run
            .provider_session
            .as_mut()
            .ok_or(Error::Session("Missing interactive provider."))?;
        // Background Codex threads inherit the lead's notify command.
        if state.is_some() && lead.session_id.as_deref() != Some(id) {
            return Ok(None);
        }
        if lead.session_id.as_deref().is_some_and(|saved| saved != id) {
            return Err(Error::Session("Provider session ID changed."));
        }
        lead.session_id = Some(id.into());
    }
    if turn_complete {
        let provider = run.provider_session.as_ref().map(|lead| lead.provider);
        match (provider, provider_session_id, state) {
            (Some(Provider::Codex), Some(_), Some(Attention::Idle))
            | (Some(Provider::Claude), None, Some(Attention::Working | Attention::Idle)) => {}
            _ => return Err(Error::Validation("Invalid turn completion.".into())),
        }
    }
    let task = todo(tx, &run.task_id)?;
    let Some(state) = state else {
        if provider_session_id.is_none() {
            return Err(Error::Validation("Session identity is required.".into()));
        }
        // Wait for the provider to identify the conversation before a view counts as a read.
        if let Some(mut reply) = task.unread_reply
            && reply.pending_resume.as_deref() == Some(id)
        {
            reply.execution_id = run.id.clone();
            reply.pending_resume = None;
            tx.execute(
                "UPDATE tasks SET unread_reply=?1 WHERE id=?2",
                params![serde_json::to_string(&reply)?, task.id],
            )?;
        }
        return persist(tx, &run, task.status, "SessionIdentified").map(Some);
    };
    if matches!(state, Attention::Failed | Attention::Finished) {
        return Err(Error::Validation(
            "Session event must be working, idle, or waiting.".into(),
        ));
    }
    let now = crate::core::exec::attention_time();
    let observed_at = observed_at.unwrap_or(now).min(now);
    set_attention_at(tx, id, state, observed_at)?;
    // A later prompt can arrive before the last reply. Order replies separately
    // from attention and retain the clock after a read to reject late duplicates.
    if turn_complete {
        let reply = UnreadReply {
            execution_id: run.id.clone(),
            token: task.revision + 1,
            pending_resume: None,
        };
        tx.execute(
            "UPDATE tasks SET unread_reply=?1,reply_observed_at=?3 WHERE id=?2 AND reply_observed_at<?3",
            params![serde_json::to_string(&reply)?, task.id, observed_at],
        )?;
    }
    persist(tx, &run, task.status, "SessionAttentionChanged").map(Some)
}

fn resolve(connection: &Connection, project_id: &str) -> Result<WorkspaceIdentity, Error> {
    let path: String = connection.query_row(
        "SELECT repo_path FROM projects WHERE id=?1",
        [project_id],
        |row| row.get(0),
    )?;
    let identity = WorkspaceIdentity::read(Path::new(&path))
        .map_err(|error| Error::Workspace(error.to_string()))?;
    verify(&identity)?;
    Ok(identity)
}

fn verify(workspace: &WorkspaceIdentity) -> Result<(), Error> {
    if !workspace.matches_directory() {
        return Err(Error::Workspace(
            "The original workspace no longer matches the saved directory.".into(),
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
        assert!(matches!(
            verify(&saved).expect_err("reject the replacement"),
            Error::Workspace(_)
        ));
    }
}
