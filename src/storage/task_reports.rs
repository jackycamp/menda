//! Agent reports from an active session: status, outputs, plan revisions, and step states.

use rusqlite::{Transaction, params};

use super::execution::set_attention;
use super::{read_project, record_change, timestamp, todo};
use crate::core::execution::{Attention, Execution, Phase};
use crate::core::task_report::{Report, SavedStatus, Status, StepReport, WorkflowReport};
use crate::ipc::{Change, Fault, ResponseBody};

/// Save one report from a session and publish the changed task.
pub(super) fn record(
    transaction: &Transaction,
    database: &str,
    run: &Execution,
    report: Report,
) -> Result<ResponseBody, Fault> {
    if run.interactive() && run.phase == Phase::LaunchIntended {
        return Err(Fault::new(
            "registration_pending",
            "The desktop is registering the terminal process.",
        ));
    }
    if !matches!(run.phase, Phase::Running | Phase::Cancelling) || run.lead.is_none() {
        return Err(Fault::new(
            "invalid_state",
            "Only an active lead can submit task reports.",
        ));
    }
    report
        .validate()
        .map_err(|error| Fault::new("validation", error.to_string()))?;
    if matches!(&report, Report::Status(Status::Blocked(_))) {
        set_attention(transaction, &run.id, Attention::Waiting)?;
    }
    let mut task = todo(transaction, &run.workstream_id)?;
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
            task.latest_output_id =
                Some(super::task_outputs::append(transaction, run, &output, now)?);
            "TaskOutputReported"
        }
        Report::Step(StepReport::Step { id, state }) => {
            transaction.execute("INSERT INTO task_step_events(task_id,run_id,step_id,state,reported_at) VALUES(?1,?2,?3,?4,?5)",params![task.id,run.id,id,serde_json::to_value(state)?.as_str(),now])?;
            task.latest_step_event_id = Some(transaction.last_insert_rowid());
            "TaskStepReported"
        }
        Report::Workflow(WorkflowReport::SetWorkflow(plan)) => {
            task.latest_workflow_id =
                Some(super::task_workflows::append(transaction, run, &plan, now)?);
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
    record_change(
        transaction,
        database,
        kind,
        Change {
            project,
            todo: task,
        },
        now,
    )
}
