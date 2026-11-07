//! Bounded fixture execution details; authoritative state stays in the daemon.
use crate::model::Task;
pub(super) fn details(task: &Task, logs: &super::execution_log::View) -> String {
    let Some(execution) = task.record.as_ref().and_then(|r| r.execution.as_ref()) else {
        return String::new();
    };
    let log = logs
        .page(&execution.id)
        .map(|page| {
            format!(
                "{:?} bytes {}..{}\n{}",
                page.stream, page.offset, page.next_offset, page.text
            )
        })
        .unwrap_or_else(|| "No log page loaded for this execution.".into());
    format!(
        "FIXTURE EXECUTION — real local subprocess, no provider work\n{}\nStatus: {}\nExecution: {}\nScenario: {}\nPhase: {:?}\nCancellation requested: {}\n\nWorkspace: {}\nArtifacts: {}\nProcess identity: {:?}\nTimeout: {}s | Log quota: {} bytes\nPermission: {}\n\nNo production review or task completion is implemented.\n\nc: confirm Cancel | o: stdout | O: stderr | ]: next stdout chunk\nLast bounded log chunk\n{}\n\nEsc: board",
        task.draft.title,
        task.status.label(),
        execution.id,
        execution.scenario.map(|s| s.name()).unwrap_or("native"),
        execution.phase,
        execution.cancellation_requested,
        execution.spec.directory.display(),
        execution.spec.artifacts.display(),
        execution.process,
        execution.spec.timeout_seconds,
        execution.spec.output_limit,
        execution.spec.permission,
        log
    )
}
