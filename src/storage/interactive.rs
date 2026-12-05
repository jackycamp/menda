//! Interactive executions are owned by a desktop PTY. The local service only observes their lifetime.
use super::{load, persist, task_workspace, timestamp, todo};
use crate::core::execution::{Execution, Kind, Lead, Phase, ProcessIdentity, Spec};
use crate::core::settings::Provider;
use crate::ipc::{Fault, ResponseBody};
use rusqlite::{Transaction, params};

pub(in crate::storage::store) fn start(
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
        let prior = super::owned(tx, task_id, id)?;
        let lead = prior
            .lead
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
        task_workspace::verify(&lead.workspace)?;
        (
            lead.provider,
            lead.workspace,
            prior.spec.executable,
            Some(id),
        )
    } else {
        (
            provider,
            task_workspace::resolve(tx, &task.project_id)?,
            config.agent_command(provider).to_path_buf(),
            None,
        )
    };
    let id = uuid::Uuid::new_v4().to_string();
    let session_id = session_id.or_else(|| (provider == Provider::Claude).then(|| id.clone()));
    let execution = Execution {
        id: id.clone(),
        workstream_id: task_id.into(),
        launch_token: uuid::Uuid::new_v4().to_string(),
        kind: Kind::Interactive,
        parent_execution_id: parent.map(str::to_owned),
        fixture: false,
        lead: Some(Lead {
            provider,
            workspace: workspace.clone(),
            session_id: session_id.clone(),
        }),
        spec: Spec {
            executable: command.clone(),
            arguments: vec![],
            directory: workspace.path.clone(),
            prompt: String::new(),
            timeout_seconds: 0,
            output_limit: 0,
            artifacts: Default::default(),
            permission: "Interactive provider session".into(),
        },
        phase: Phase::LaunchIntended,
        process: None,
        cancellation_requested: false,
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
/// Return an active interactive session whose terminal process the desktop has registered.
/// Reports and provider signals use this gate.
pub(in crate::storage::store) fn registered(
    tx: &Transaction,
    id: &str,
) -> Result<Execution, Fault> {
    let run = active(tx, id)?;
    if run.phase == Phase::LaunchIntended {
        return Err(Fault::new(
            "registration_pending",
            "The desktop is registering the terminal process.",
        ));
    }
    Ok(run)
}

pub(in crate::storage::store) fn started(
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
        todo(tx, &run.workstream_id)?.status,
        "InteractiveStarted",
    )
}
pub(in crate::storage::store) fn exited(
    tx: &Transaction,
    db: &str,
    id: &str,
    code: Option<i32>,
) -> Result<ResponseBody, Fault> {
    let mut run = super::load(tx, id)?;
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
        todo(tx, &run.workstream_id)?.status,
        "InteractiveExited",
    )
}
pub(in crate::storage::store) fn reconcile(store: &mut super::Store) -> Result<bool, Fault> {
    let tx = store.connection.transaction()?;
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
                &tx,
                &store.database_id,
                &run,
                todo(&tx, &run.workstream_id)?.status,
                "InteractiveInterrupted",
            )?;
            changed = true;
        }
    }
    tx.commit()?;
    Ok(changed)
}

pub(in crate::storage::store) fn attention(
    tx: &Transaction,
    db: &str,
    id: &str,
    state: Option<crate::core::execution::Attention>,
    provider_session_id: Option<&str>,
    observed_at: Option<i64>,
) -> Result<ResponseBody, Fault> {
    use crate::core::execution::Attention;
    let mut run = registered(tx, id)?;
    if let Some(id) = provider_session_id {
        uuid::Uuid::parse_str(id)
            .map_err(|_| Fault::new("validation", "Invalid provider session ID."))?;
        let lead = run
            .lead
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
            todo(tx, &run.workstream_id)?.status,
            "SessionIdentified",
        );
    };
    if matches!(state, Attention::Failed | Attention::Finished) {
        return Err(Fault::new(
            "validation",
            "Session event must be working, idle, or waiting.",
        ));
    }
    super::set_attention_at(
        tx,
        id,
        state,
        observed_at.unwrap_or_else(crate::core::execution::attention_time),
    )?;
    persist(
        tx,
        db,
        &run,
        todo(tx, &run.workstream_id)?.status,
        "SessionAttentionChanged",
    )
}
