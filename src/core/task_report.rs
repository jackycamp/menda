//! Provider-neutral task reports and their tool-output encoding.

use serde::{Deserialize, Serialize};

use super::task_output::Output;
use super::task_plan::Plan;

/// Each report stays small enough to include in task snapshots and status events.
const MAX_MESSAGE_BYTES: usize = 512;
/// Byte limit for an encoded report or a plan document read by the CLI.
pub(crate) const MAX_RECORD_BYTES: usize = 4096;
const PREFIX: &str = "MENDA_TASK_REPORT ";
const VERSION: u32 = 1;

/// Supplied by the daemon to the provider and its commands.
pub(crate) const SOCKET_ENV: &str = "MENDA_SOCKET";
pub(crate) const EXECUTION_ID_ENV: &str = "MENDA_EXECUTION_ID";

/// An outcome or a blocker. Neither variant changes the provider run phase.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    content = "message",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(crate) enum Status {
    Update(String),
    Blocked(String),
}

impl Status {
    fn validate(&self) -> anyhow::Result<()> {
        let (Self::Update(message) | Self::Blocked(message)) = self;
        anyhow::ensure!(!message.trim().is_empty(), "a report message is required");
        anyhow::ensure!(
            message.len() <= MAX_MESSAGE_BYTES,
            "a report message must be at most {MAX_MESSAGE_BYTES} bytes"
        );
        anyhow::ensure!(
            !message.chars().any(char::is_control),
            "a report message must be a single line without control characters"
        );
        Ok(())
    }
}

/// The status last reported for a task and the run that supplied it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct SavedStatus {
    pub(crate) run_id: String,
    pub(crate) reported_at: i64,
    pub(crate) status: Status,
}

/// Task records carried by the same command-result protocol.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub(crate) enum Report {
    Status(Status),
    Output(Output),
    Workflow(WorkflowReport),
    Step(StepReport),
}

/// A plan replacement that preserves all earlier revisions.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum WorkflowReport {
    SetWorkflow(Plan),
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum StepReport {
    Step {
        id: String,
        state: super::task_plan::StepState,
    },
}
impl Report {
    pub(crate) fn validate(&self) -> anyhow::Result<()> {
        match self {
            Self::Step(StepReport::Step { id, .. }) => super::task_plan::validate_id(id),
            Self::Status(status) => status.validate(),
            Self::Output(output) => output.validate(),
            Self::Workflow(WorkflowReport::SetWorkflow(plan)) => plan.validate(),
        }
    }
}

impl From<Status> for Report {
    fn from(status: Status) -> Self {
        Self::Status(status)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u32,
    execution_id: String,
    report: Report,
}

/// Write a single record for capture by the provider, without opening application data.
pub(crate) fn write_record(
    mut output: impl std::io::Write,
    execution_id: uuid::Uuid,
    report: impl Into<Report>,
) -> anyhow::Result<()> {
    let report = report.into();
    report.validate()?;
    let record = serde_json::to_string(&Envelope {
        version: VERSION,
        execution_id: execution_id.to_string(),
        report,
    })?;
    anyhow::ensure!(
        record.len() <= MAX_RECORD_BYTES,
        "the encoded report is too large"
    );
    writeln!(output, "{PREFIX}{record}")?;
    Ok(())
}

/// Accept only a complete marked line associated with the run whose output is being read.
pub(crate) fn read_record(line: &str, execution_id: &str) -> Option<Report> {
    let record = line.strip_prefix(PREFIX)?;
    if record.len() > MAX_RECORD_BYTES {
        return None;
    }
    let envelope: Envelope = serde_json::from_str(record).ok()?;
    if envelope.version != VERSION || envelope.execution_id != execution_id {
        return None;
    }
    envelope.report.validate().ok()?;
    Some(envelope.report)
}

#[cfg(test)]
mod step_tests {
    use super::*;
    #[test]
    fn step_reports_round_trip_and_share_plan_id_limits() {
        let wire = serde_json::json!({"kind":"step","id":"compile","state":"started"});
        let report: Report = serde_json::from_value(wire.clone()).unwrap();
        assert!(report.validate().is_ok());
        assert_eq!(serde_json::to_value(report).unwrap(), wire);
        for id in ["".to_owned(), "id\n".to_owned(), "a".repeat(65)] {
            let report: Report =
                serde_json::from_value(serde_json::json!({"kind":"step","id":id,"state":"failed"}))
                    .unwrap();
            assert!(report.validate().is_err());
        }
    }
}
