//! Bounded fixture execution details; authoritative state stays in the daemon.
use crate::model::Task;
pub(super) fn details(task: &Task, log: &str) -> String {
    let Some(execution) = task.record.as_ref().and_then(|r| r.execution.as_ref()) else {
        return String::new();
    };
    format!(
        "FIXTURE EXECUTION — real local subprocess, no provider work\n{}\nStatus: {}\nExecution: {}\nScenario: {}\nPhase: {:?}\nCancellation requested: {}\n\nWorkspace: {}\nArtifacts: {}\nProcess identity: {:?}\nTimeout: {}s | Log quota: {} bytes\nPermission: {}\n\nNo production review or task completion is implemented.\n\nc: confirm Cancel | o: stdout | O: stderr | ]: next stdout chunk\nLast bounded log chunk\n{}\n\nEsc: board",
        task.draft.title,
        task.status.label(),
        execution.id,
        execution.scenario.name(),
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
