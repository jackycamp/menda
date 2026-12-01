//! Agent-facing report commands. Send to the run’s daemon, with stdout fallback for offline runs.

use std::io::Read;
use std::num::NonZeroU32;
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::core::task_output::{FileOutput, Output};
use crate::core::task_plan::Plan;
use crate::core::task_report::{
    self, EXECUTION_ID_ENV, MAX_RECORD_BYTES, Report, Status, WorkflowReport,
};

pub(crate) fn run(args: &[String]) -> Result<()> {
    let report = match args {
        [command, id, state] if command == "step" => {
            let state = serde_json::from_value(serde_json::Value::String(state.clone()))
                .context("expected started, done, failed, or blocked")?;
            Report::Step(task_report::StepReport::Step {
                id: id.clone(),
                state,
            })
        }
        [command, message] if command == "update" => {
            Report::Status(Status::Update(message.to_owned()))
        }
        [command, message] if command == "blocked" => {
            Report::Status(Status::Blocked(message.to_owned()))
        }
        [command, args @ ..] if command == "output" => Report::Output(output(args)?),
        [command] if command == "set-workflow" => {
            Report::Workflow(WorkflowReport::SetWorkflow(plan(std::io::stdin().lock())?))
        }
        _ => bail!(
            "usage: menda task [update | blocked] MESSAGE | menda task output … | menda task set-workflow"
        ),
    };
    let execution_id = std::env::var(EXECUTION_ID_ENV)
        .ok()
        .and_then(|id| uuid::Uuid::parse_str(&id).ok())
        .context("run this command from a Menda agent run")?;
    if let Some(socket) = std::env::var_os(task_report::SOCKET_ENV) {
        report.validate()?;
        let operation = crate::ipc::Operation::ReportTask {
            execution_id: execution_id.to_string(),
            report: report.clone(),
        };
        if tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(crate::ipc::client::send_agent_operation(
                Path::new(&socket),
                operation,
            ))?
        {
            return Ok(());
        }
    }
    task_report::write_record(std::io::stdout().lock(), execution_id, report)
}

fn plan(input: impl Read) -> Result<Plan> {
    let mut bytes = Vec::new();
    input
        .take(MAX_RECORD_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .context("could not read the plan from stdin")?;
    if bytes.len() > MAX_RECORD_BYTES {
        bail!("the plan document must be at most {MAX_RECORD_BYTES} bytes");
    }
    serde_json::from_slice(&bytes).context("expected one JSON plan document on stdin")
}

fn output(args: &[String]) -> Result<Output> {
    Ok(match args {
        [kind, name] if kind == "branch" => Output::Branch { name: name.clone() },
        [kind, url] if kind == "pr" => Output::Pr { url: url.clone() },
        [kind, path, line @ ..] if kind == "file" && line.len() < 2 => {
            let line = line
                .first()
                .map(|line| {
                    if !line.bytes().all(|byte| byte.is_ascii_digit()) {
                        bail!("line must be a positive decimal number");
                    }
                    line.parse::<NonZeroU32>()
                        .context("line must be a positive decimal number")
                })
                .transpose()?;
            Output::File(FileOutput::discover(Path::new(path), line)?)
        }
        _ => bail!("usage: menda task output branch NAME | pr URL | file PATH [LINE]"),
    })
}
