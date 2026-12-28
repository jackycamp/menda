//! Task rows: create, update, titles, outputs, plans, reports, soft delete, restore, purge.

use std::path::{Component, Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use uuid::Uuid;

use crate::core::exec::{Attention, Execution, Phase};
use crate::core::geom::Placement;
use crate::core::task::output::{Output, SavedOutput};
use crate::core::task::plan::{Graph, Plan, SavedPlan};
use crate::core::task::report::{Report, SavedStatus, Status, StepReport, WorkflowReport};
use crate::core::task::{ManualStatus, Task, TaskDraft, TaskStatus, instructions, title};

use super::Error;
use super::events::TaskChange;
use super::layout::{self, Spot};
use super::project::{project, read_project};
use super::rows::{bounded_rows, read_json, timestamp};
use super::session::set_attention;

pub(crate) fn create(
    transaction: &Transaction<'_>,
    draft: &TaskDraft,
    territory: Option<(&str, Spot<'_>)>,
) -> Result<TaskChange, Error> {
    if territory.is_none() {
        draft.validate().map_err(Error::Validation)?;
    }
    let now = timestamp()?;
    let project = project(transaction, &draft.repo_path, None, None, now)?;
    if territory.is_some_and(|(id, _)| id != project.id) {
        return Err(Error::Folder(
            "The selected project's folder now resolves to a different project.".into(),
        ));
    }
    let id = Uuid::new_v4();
    let title = if draft.title.trim().is_empty() {
        title::generate(id)
    } else {
        draft.title.clone()
    };
    let todo = Task {
        execution: None,
        sessions: Vec::new(),
        has_started_run: false,
        task_report: None,
        manual_status: None,
        unread_reply: None,
        latest_output_id: None,
        latest_step_event_id: None,
        latest_workflow_id: None,
        planned: None,
        managed: None,
        checkout: None,
        linked_from: Vec::new(),
        id: id.to_string(),
        project_id: project.id.clone(),
        title,
        objective: draft.objective.clone(),
        acceptance: draft.acceptance.clone(),
        status: TaskStatus::Todo,
        revision: 1,
        created_at: now,
        updated_at: now,
    };
    transaction.execute("INSERT INTO tasks(id,project_id,title,objective,acceptance,revision,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![todo.id, todo.project_id, todo.title, todo.objective, todo.acceptance, todo.revision, todo.created_at, todo.updated_at])?;
    layout::task(
        transaction,
        &todo.id,
        &todo.project_id,
        territory.map_or(Spot::NearAnchor, |(_, spot)| spot),
    )?;
    Ok(TaskChange {
        event_type: "WorkstreamCreated",
        project,
        task: todo,
        timestamp: now,
    })
}

pub(crate) fn create_in_territory(
    transaction: &Transaction<'_>,
    project_id: &str,
    title: &str,
    objective: &str,
    spot: Spot<'_>,
) -> Result<TaskChange, Error> {
    let repo_path = transaction
        .query_row(
            "SELECT repo_path FROM projects WHERE id=?1",
            [project_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(Error::NotFound("Project territory no longer exists."))?;
    let draft = TaskDraft {
        repo_path,
        title: title.to_owned(),
        objective: objective.to_owned(),
        acceptance: String::new(),
        base_branch: None,
    };
    create(transaction, &draft, Some((project_id, spot)))
}

// The caller gets `run` from `session::registered`.
pub(crate) fn create_from_session(
    transaction: &Transaction<'_>,
    run: &Execution,
    title: &str,
    objective: &str,
) -> Result<TaskChange, Error> {
    let title = title::checked(title).map_err(Error::Validation)?;
    let objective = if objective.is_empty() {
        objective
    } else {
        instructions::checked(objective).map_err(Error::Validation)?
    };
    let creator = todo(transaction, &run.task_id)?;
    let mut change = create_in_territory(
        transaction,
        &creator.project_id,
        title,
        objective,
        Spot::NearTask(&creator.id),
    )?;
    transaction.execute(
        "INSERT INTO task_links(from_task_id,to_task_id) VALUES(?1,?2)",
        params![creator.id, change.task.id],
    )?;
    change.task.linked_from.push(creator.id);
    Ok(change)
}

// The placement is the task's revised map position when the task moved to another project.
pub(crate) fn update(
    transaction: &Transaction<'_>,
    id: &str,
    revision: i64,
    draft: &TaskDraft,
) -> Result<(TaskChange, Option<Placement>), Error> {
    draft.validate().map_err(Error::Validation)?;
    let mut todo = todo(transaction, id)?;
    if todo.status != TaskStatus::Todo || todo.execution.is_some() {
        return Err(Error::InvalidState("only unstarted Todos can be edited"));
    }
    if todo.revision != revision {
        return Err(Error::StaleRevision(
            "Todo changed; get the latest revision before editing",
        ));
    }
    let now = timestamp()?;
    let project = project(transaction, &draft.repo_path, None, None, now)?;
    let project_changed = todo.project_id != project.id;
    todo.project_id = project.id.clone();
    todo.title.clone_from(&draft.title);
    todo.objective.clone_from(&draft.objective);
    todo.acceptance.clone_from(&draft.acceptance);
    todo.revision += 1;
    todo.updated_at = now;
    transaction.execute("UPDATE tasks SET project_id=?1,title=?2,objective=?3,acceptance=?4,revision=?5,updated_at=?6 WHERE id=?7 AND status='todo'",
        params![todo.project_id, todo.title, todo.objective, todo.acceptance, todo.revision, todo.updated_at, todo.id])?;
    let placement = if project_changed {
        layout::task(transaction, &todo.id, &todo.project_id, Spot::NearAnchor)?;
        Some(layout::revise_task(transaction, &todo.id)?)
    } else {
        None
    };
    let change = TaskChange {
        event_type: "WorkstreamUpdated",
        project,
        task: todo,
        timestamp: now,
    };
    Ok((change, placement))
}

const TASK_FIELDS: &str = "id,project_id,title,objective,acceptance,revision,created_at,updated_at,
    planned,status,
    (SELECT record FROM executions WHERE workstream_id=tasks.id AND kind='autonomous' ORDER BY rowid DESC LIMIT 1),
    task_report,
    (SELECT max(id) FROM task_outputs WHERE task_id=tasks.id),
    (SELECT max(id) FROM task_workflows WHERE task_id=tasks.id),
    EXISTS(SELECT 1 FROM executions WHERE workstream_id=tasks.id AND json_type(record,'$.process')='object'),
    (SELECT json_group_array(json(summary)) FROM (
        -- A closed session is resumable only after a confirmed stop, as StartInteractive requires.
        -- The saved view checks only the provider session ID, so legacy unconfirmed runs
        -- are refined here.
        SELECT json_set(status.summary,'$.resumable',json(CASE
            WHEN json_extract(status.summary,'$.resumable')
                AND (status.active=1 OR json_extract(execution.record,'$.phase.stopped') IS 1)
            THEN 'true' ELSE 'false' END)) AS summary
        FROM task_session_status AS status
        JOIN executions AS execution ON execution.rowid=status.ordinal
        WHERE status.workstream_id=tasks.id AND (status.active=1 OR status.ordinal=(
            SELECT ordinal FROM task_session_status WHERE workstream_id=tasks.id
            ORDER BY active DESC,ordinal DESC LIMIT 1))
        ORDER BY status.active DESC,status.ordinal DESC)),
    (SELECT max(id) FROM task_step_events WHERE task_id=tasks.id),
    CASE WHEN json_valid(managed) THEN managed END,
    CASE WHEN json_valid(checkout) THEN checkout END,
    (SELECT json_group_array(from_task_id ORDER BY rowid) FROM task_links WHERE to_task_id=tasks.id),
    json_quote(manual_status),unread_reply";

pub(crate) fn todo(connection: &Connection, id: &str) -> Result<Task, Error> {
    connection
        .query_row(
            &format!("SELECT {TASK_FIELDS} FROM tasks WHERE id=?1 AND deleted_at IS NULL"),
            [id],
            read_todo,
        )
        .optional()?
        .ok_or(Error::NotFound("Todo does not exist"))
}

fn read_todo(row: &Row<'_>) -> rusqlite::Result<Task> {
    Ok(Task {
        execution: read_json(row, 10)?,
        sessions: read_json(row, 15)?.unwrap_or_default(),
        has_started_run: row.get(14)?,
        task_report: read_json(row, 11)?,
        manual_status: read_json(row, 20)?,
        unread_reply: read_json(row, 21)?,
        latest_output_id: row.get(12)?,
        latest_step_event_id: row.get(16)?,
        latest_workflow_id: row.get(13)?,
        planned: read_json(row, 8)?,
        managed: read_json(row, 17)?,
        checkout: read_json(row, 18)?,
        linked_from: read_json(row, 19)?.unwrap_or_default(),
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

pub(crate) fn todos(connection: &Connection) -> Result<Vec<Task>, Error> {
    // New rows take increasing rowids and the table rebuilds kept row order, so
    // rowid order is creation order. The map steps through tasks in this order.
    let mut statement = connection.prepare(&format!(
        "SELECT {TASK_FIELDS} FROM tasks WHERE deleted_at IS NULL ORDER BY rowid"
    ))?;
    bounded_rows(statement.query_map([], |row| {
        let mut task = read_todo(row)?;
        task.strip_execution();
        Ok(task)
    })?)
}

fn revised_change(
    transaction: &Transaction<'_>,
    id: &str,
    revision: i64,
    stale: Error,
    event_type: &'static str,
) -> Result<TaskChange, Error> {
    let mut task = todo(transaction, id)?;
    if task.revision != revision {
        return Err(stale);
    }
    let project = transaction.query_row(
        "SELECT id,name,repo_path,created_at,registration FROM projects WHERE id=?1",
        [&task.project_id],
        read_project,
    )?;
    let now = timestamp()?;
    task.revision += 1;
    task.updated_at = now;
    Ok(TaskChange {
        event_type,
        project,
        task,
        timestamp: now,
    })
}

pub(crate) fn rename(
    transaction: &Transaction<'_>,
    id: &str,
    revision: i64,
    title: &str,
) -> Result<TaskChange, Error> {
    let title = title.trim();
    if title.is_empty() {
        return Err(Error::Validation("A task title is required.".into()));
    }
    let mut change = revised_change(
        transaction,
        id,
        revision,
        Error::StaleRevision("The task changed. Reopen Rename task and try again."),
        "WorkstreamUpdated",
    )?;
    let task = &mut change.task;
    task.title = title.into();
    transaction.execute(
        "UPDATE tasks SET title=?1,revision=?2,updated_at=?3 WHERE id=?4",
        params![task.title, task.revision, task.updated_at, task.id],
    )?;
    Ok(change)
}

// Reading a reply does not edit the task or invalidate an open rename form.
pub(crate) fn mark_reply_read(
    tx: &Transaction<'_>,
    id: &str,
    token: i64,
) -> Result<Option<TaskChange>, Error> {
    if tx.execute(
        "UPDATE tasks SET unread_reply=NULL WHERE id=?1 AND deleted_at IS NULL
         AND json_extract(unread_reply,'$.token')=?2",
        params![id, token],
    )? == 0
    {
        return Ok(None);
    }
    let task = todo(tx, id)?;
    let project = tx.query_row(
        "SELECT id,name,repo_path,created_at,registration FROM projects WHERE id=?1",
        [&task.project_id],
        read_project,
    )?;
    Ok(Some(TaskChange {
        event_type: "ReplyRead",
        task,
        project,
        timestamp: timestamp()?,
    }))
}

pub(crate) fn set_manual_status(
    transaction: &Transaction<'_>,
    id: &str,
    revision: i64,
    status: Option<ManualStatus>,
) -> Result<TaskChange, Error> {
    let mut change = revised_change(
        transaction,
        id,
        revision,
        Error::StaleRevision("The task changed. Choose its status again."),
        "TaskStatusSet",
    )?;
    let task = &mut change.task;
    task.manual_status = status;
    transaction.execute(
        "UPDATE tasks SET manual_status=?1,revision=?2,updated_at=?3 WHERE id=?4",
        params![
            serde_json::to_value(status)?.as_str(),
            task.revision,
            task.updated_at,
            task.id
        ],
    )?;
    Ok(change)
}

const OUTPUT_PAGE_SIZE: u16 = 8;

fn append_output(
    transaction: &Transaction<'_>,
    run: &Execution,
    output: &Output,
    now: i64,
) -> Result<i64, Error> {
    transaction.execute(
        "INSERT INTO task_outputs(task_id,run_id,reported_at,output) VALUES(?1,?2,?3,?4)",
        params![run.task_id, run.id, now, serde_json::to_string(output)?],
    )?;
    Ok(transaction.last_insert_rowid())
}

pub(crate) fn output_page(
    connection: &Connection,
    task_id: &str,
    before: Option<i64>,
) -> Result<(Vec<SavedOutput>, Option<i64>), Error> {
    let _ = todo(connection, task_id)?;
    let mut statement = connection.prepare(
        "SELECT id,run_id,reported_at,output FROM task_outputs
         WHERE task_id=?1 AND (?2 IS NULL OR id<?2)
         ORDER BY id DESC LIMIT ?3",
    )?;
    let mut outputs = statement
        .query_map(params![task_id, before, OUTPUT_PAGE_SIZE + 1], read_output)?
        .collect::<Result<Vec<_>, _>>()?;
    let next = if outputs.len() > usize::from(OUTPUT_PAGE_SIZE) {
        outputs.pop();
        outputs.last().map(|output| output.id)
    } else {
        None
    };
    Ok((outputs, next))
}

pub(crate) fn output(
    connection: &Connection,
    task_id: &str,
    output_id: i64,
) -> Result<SavedOutput, Error> {
    let _ = todo(connection, task_id)?;
    connection
        .query_row(
            "SELECT id,run_id,reported_at,output FROM task_outputs WHERE task_id=?1 AND id=?2",
            params![task_id, output_id],
            read_output,
        )
        .optional()?
        .ok_or(Error::NotFound("Task output does not exist."))
}

fn read_output(row: &Row<'_>) -> rusqlite::Result<SavedOutput> {
    Ok(SavedOutput {
        id: row.get(0)?,
        run_id: row.get(1)?,
        reported_at: row.get(2)?,
        output: read_json(row, 3)?.ok_or_else(|| {
            rusqlite::Error::InvalidColumnType(3, "output".into(), rusqlite::types::Type::Null)
        })?,
    })
}

const PLAN_PAGE_SIZE: u16 = 8;

fn append_plan(
    transaction: &Transaction<'_>,
    run: &Execution,
    plan: &Plan,
    now: i64,
) -> Result<i64, Error> {
    transaction.execute(
        "INSERT INTO task_workflows(task_id,run_id,reported_at,plan) VALUES(?1,?2,?3,?4)",
        params![run.task_id, run.id, now, serde_json::to_string(plan)?],
    )?;
    Ok(transaction.last_insert_rowid())
}

pub(crate) fn plan_page(
    connection: &Connection,
    task_id: &str,
    before: Option<i64>,
) -> Result<(Vec<SavedPlan>, Option<i64>), Error> {
    let _ = todo(connection, task_id)?;
    let mut statement = connection.prepare(&format!(
        "{SELECT_WORKFLOW} AND (?2 IS NULL OR id<?2) ORDER BY id DESC LIMIT ?3"
    ))?;
    let mut workflows = statement
        .query_map(params![task_id, before, PLAN_PAGE_SIZE + 1], read_plan)?
        .collect::<Result<Vec<_>, _>>()?;
    let next = if workflows.len() > usize::from(PLAN_PAGE_SIZE) {
        workflows.pop();
        workflows.last().map(|workflow| workflow.id)
    } else {
        None
    };
    Ok((workflows, next))
}

fn read_plan(row: &Row<'_>) -> rusqlite::Result<SavedPlan> {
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

pub(crate) fn plan_graph(connection: &Connection, id: &str) -> Result<Option<Graph>, Error> {
    let _ = todo(connection, id)?;
    let Some(workflow) = connection
        .query_row(
            &format!("{SELECT_WORKFLOW} ORDER BY id DESC LIMIT 1"),
            [id],
            read_plan,
        )
        .optional()?
    else {
        return Ok(None);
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
    Ok(Some(Graph { workflow, states }))
}

// The caller gets `run` from `session::registered`.
pub(crate) fn record_report(
    transaction: &Transaction,
    run: &Execution,
    report: Report,
) -> Result<TaskChange, Error> {
    report
        .validate()
        .map_err(|error| Error::Validation(error.to_string()))?;
    if matches!(&report, Report::Status(Status::Blocked(_))) {
        set_attention(transaction, &run.id, Attention::Waiting)?;
    }
    let mut task = todo(transaction, &run.task_id)?;
    let now = timestamp()?;
    let kind = match report {
        Report::Status(status) => {
            let report = SavedStatus {
                run_id: run.id.clone(),
                reported_at: now,
                status,
            };
            transaction.execute(
                "UPDATE tasks SET task_report=?1 WHERE id=?2",
                params![serde_json::to_string(&report)?, task.id],
            )?;
            task.task_report = Some(report);
            "TaskStatusReported"
        }
        Report::Output(output) => {
            let output = match output {
                Output::File(file) => Output::File(
                    file.into_canonical()
                        .map_err(|error| Error::Validation(error.to_string()))?,
                ),
                other => other,
            };
            task.latest_output_id = Some(append_output(transaction, run, &output, now)?);
            "TaskOutputReported"
        }
        Report::Step(StepReport::Step { id, state }) => {
            transaction.execute("INSERT INTO task_step_events(task_id,run_id,step_id,state,reported_at) VALUES(?1,?2,?3,?4,?5)",params![task.id,run.id,id,serde_json::to_value(state)?.as_str(),now])?;
            task.latest_step_event_id = Some(transaction.last_insert_rowid());
            "TaskStepReported"
        }
        Report::Workflow(WorkflowReport::SetWorkflow(plan)) => {
            task.latest_workflow_id = Some(append_plan(transaction, run, &plan, now)?);
            "TaskWorkflowReported"
        }
    };
    task.revision += 1;
    task.updated_at = now;
    transaction.execute(
        "UPDATE tasks SET revision=?1,updated_at=?2 WHERE id=?3",
        params![task.revision, now, task.id],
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
        timestamp: now,
    })
}

// Rejecting a leading '.' keeps task directories apart from `.purged-*` tombstones.
fn task_artifacts(root: &Path, id: &str) -> Result<PathBuf, Error> {
    let mut parts = Path::new(id).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(_)), None) if !id.starts_with('.') => {
            Ok(root.join("artifacts").join(id))
        }
        _ => Err(Error::InvalidTaskId),
    }
}

fn stopped(transaction: &Transaction<'_>, task: &Task) -> Result<(), Error> {
    let mut statement =
        transaction.prepare("SELECT record,active FROM executions WHERE workstream_id=?1")?;
    for row in statement.query_map([&task.id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
    })? {
        let (json, active) = row?;
        let execution: Execution = serde_json::from_str(&json)?;
        if execution.task_id != task.id {
            return Err(Error::DeleteUncertain(
                "Execution ownership differs from this task. Keep it for inspection.",
            ));
        }
        match execution.phase {
            ref phase if phase.stopped() && !active => {}
            Phase::LaunchIntended | Phase::Running | Phase::Cancelling => {
                return Err(Error::DeleteActive("Close this task's terminal first."));
            }
            _ => {
                return Err(Error::DeleteUncertain(
                    "Execution termination is unproven. The task and its ownership must be kept; inspect its blocked reason.",
                ));
            }
        }
    }
    let unexplained: bool = transaction.query_row("SELECT EXISTS(SELECT 1 FROM events WHERE workstream_id=?1 AND event_type IN ('StepStarted','WorkflowStarted')) AND NOT EXISTS(SELECT 1 FROM executions WHERE workstream_id=?1) AND NOT EXISTS(SELECT 1 FROM attempts WHERE workstream_id=?1)", [&task.id], |r| r.get(0))?;
    if unexplained {
        return Err(Error::DeleteUncertain(
            "Execution history has no confirmed stopped record. Keep this task for inspection.",
        ));
    }
    let (unfinished, has_retired_workflow): (bool, bool) = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE workstream_id=?1 AND (finished_at IS NULL OR result IS NULL)),
                workflow IS NOT NULL AND workflow!='null'
         FROM tasks WHERE id=?1",
        [&task.id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if unfinished {
        return Err(Error::DeleteActive(
            "An earlier execution has no recorded result. Keep this task for inspection.",
        ));
    }
    if has_retired_workflow {
        return Err(Error::DeleteUncertain(
            "A retired workflow does not prove execution stopped. Keep the task for inspection.",
        ));
    }
    if task.status == TaskStatus::Running || task.status == TaskStatus::Cancelling {
        return Err(Error::DeleteUncertain(
            "The task has no confirmed stopped state. Keep it until execution termination is confirmed.",
        ));
    }
    Ok(())
}
fn prepare_removal(
    transaction: &Transaction<'_>,
    id: &str,
    expected_revision: i64,
) -> Result<(), Error> {
    let task = todo(transaction, id)?;
    if task.revision != expected_revision {
        return Err(Error::StaleRevision(
            "Task changed; inspect its latest revision before deleting",
        ));
    }
    stopped(transaction, &task)
}

#[must_use = "record the deletion event, or the change log misses the deletion"]
pub(crate) struct Deletion {
    pub(crate) timestamp: i64,
}

pub(crate) fn delete(
    transaction: &Transaction<'_>,
    id: &str,
    expected_revision: i64,
) -> Result<Deletion, Error> {
    prepare_removal(transaction, id, expected_revision)?;
    let now = timestamp()?;
    transaction.execute(
        "UPDATE tasks SET deleted_at=?1 WHERE id=?2",
        params![now, id],
    )?;
    Ok(Deletion { timestamp: now })
}

// Order satisfies foreign keys.
const PURGED_ROWS: &[&str] = &[
    "DELETE FROM approval_decisions WHERE workstream_id=?1",
    "DELETE FROM review_snapshots WHERE workstream_id=?1",
    "DELETE FROM task_outputs WHERE task_id=?1",
    "DELETE FROM task_workflows WHERE task_id=?1",
    "DELETE FROM task_step_events WHERE task_id=?1",
    "DELETE FROM task_links WHERE from_task_id=?1 OR to_task_id=?1",
    "DELETE FROM attempts WHERE workstream_id=?1",
    "DELETE FROM main_sessions WHERE task_id=?1",
    // Older databases can still hold these inert ownership records.
    "DELETE FROM provisioning_requests WHERE workstream_id=?1",
    "DELETE FROM workspace_reservations WHERE workstream_id=?1",
    "DELETE FROM executions WHERE workstream_id=?1",
    "DELETE FROM events WHERE workstream_id=?1",
    "DELETE FROM events WHERE workstream_id IS NULL
        AND json_extract(payload,'$.placement.target.kind')='task'
        AND json_extract(payload,'$.placement.target.id')=?1",
    "UPDATE events SET payload=json_set(payload,'$.todo.linked_from',json((
            SELECT json_group_array(value ORDER BY key) FROM json_each(payload,'$.todo.linked_from')
            WHERE value<>?1)))
        WHERE instr(payload,json_quote(?1))>0
        AND EXISTS(SELECT 1 FROM json_each(payload,'$.todo.linked_from') WHERE value=?1)",
    "DELETE FROM map_positions WHERE kind='task' AND entity_id=?1",
    // Idempotency records keep task names and objectives in their saved responses.
    "DELETE FROM requests WHERE instr(operation,json_quote(?1))>0 OR instr(response,json_quote(?1))>0",
    "DELETE FROM tasks WHERE id=?1",
];

#[must_use = "record the purge event and set the artifacts aside"]
pub(crate) struct Purge {
    pub(crate) artifacts: PathBuf,
    pub(crate) timestamp: i64,
}

pub(crate) fn purge(
    transaction: &Transaction<'_>,
    root: &Path,
    id: &str,
    expected_revision: i64,
) -> Result<Purge, Error> {
    let artifacts = task_artifacts(root, id)?;
    prepare_removal(transaction, id, expected_revision)?;
    for statement in PURGED_ROWS {
        transaction.execute(statement, [id])?;
    }
    Ok(Purge {
        artifacts,
        timestamp: timestamp()?,
    })
}

const TOMBSTONE_PREFIX: &str = ".purged-";

pub(super) struct Tombstone {
    original: PathBuf,
    moved: PathBuf,
    committed: bool,
}

impl Tombstone {
    pub(super) fn new(original: PathBuf, id: &str) -> Result<Option<Self>, Error> {
        let moved = original.with_file_name(format!("{TOMBSTONE_PREFIX}{id}-{}", Uuid::new_v4()));
        match std::fs::rename(&original, &moved) {
            Ok(()) => Ok(Some(Self {
                original,
                moved,
                committed: false,
            })),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Error::PurgeFiles(format!(
                "Could not move {} aside, so the task was kept: {error}",
                original.display()
            ))),
        }
    }

    pub(super) fn discard(mut self) {
        self.committed = true;
        remove_tombstone(&self.moved);
    }
}

impl Drop for Tombstone {
    fn drop(&mut self) {
        if !self.committed
            && let Err(error) = std::fs::rename(&self.moved, &self.original)
        {
            eprintln!(
                "menda: could not restore {} to {}: {error}",
                self.moved.display(),
                self.original.display()
            );
        }
    }
}

fn remove_tombstone(path: &Path) {
    if let Err(error) = std::fs::remove_dir_all(path) {
        eprintln!(
            "menda: could not remove purged artifacts {}: {error}",
            path.display()
        );
    }
}

fn tombstone_task(name: &str) -> Option<&str> {
    let rest = name.strip_prefix(TOMBSTONE_PREFIX)?;
    let suffix_len = 1 + uuid::fmt::Hyphenated::LENGTH;
    let (id, suffix) = rest.split_at_checked(rest.len().checked_sub(suffix_len)?)?;
    let suffix = suffix.strip_prefix('-')?;
    (!id.is_empty() && Uuid::try_parse(suffix).is_ok()).then_some(id)
}

// A crash between rename and commit leaves a tombstone for a live task, so check the database first.
pub(super) fn sweep_purged(connection: &Connection, root: &Path) {
    let Ok(entries) = std::fs::read_dir(root.join("artifacts")) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name
            .to_str()
            .filter(|name| name.starts_with(TOMBSTONE_PREFIX))
        else {
            continue;
        };
        let path = entry.path();
        let Some(id) = tombstone_task(name) else {
            eprintln!("menda: kept unrecognized tombstone {}", path.display());
            continue;
        };
        let task = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1)",
            [id],
            |row| row.get::<_, bool>(0),
        );
        let original = task_artifacts(root, id);
        match (task, original) {
            (Ok(false), _) => remove_tombstone(&path),
            (Ok(true), Ok(original)) if !original.exists() => {
                if let Err(error) = std::fs::rename(&path, &original) {
                    eprintln!(
                        "menda: could not restore {} to {}: {error}",
                        path.display(),
                        original.display()
                    );
                }
            }
            _ => eprintln!(
                "menda: kept tombstone {} because its task state is uncertain",
                path.display()
            ),
        }
    }
}
