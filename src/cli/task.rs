//! Agent-facing report commands. Each report goes to the Menda desktop or fails.

use std::io::Read;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Subcommand;

use crate::core::task_output::{FileOutput, Output};
use crate::core::task_plan::{Plan, StepState};
use crate::core::task_report::{
    self, EXECUTION_ID_ENV, MAX_RECORD_BYTES, Report, Status, WorkflowReport,
};

#[derive(Subcommand)]
pub(super) enum Command {
    /// Report an update for the current task.
    #[command(disable_help_flag = true)]
    Update {
        #[arg(allow_hyphen_values = true)]
        message: String,
    },
    /// Report why work on the current task cannot proceed.
    #[command(disable_help_flag = true)]
    Blocked {
        #[arg(allow_hyphen_values = true)]
        message: String,
    },
    /// Report a branch, pull request or file.
    Output {
        #[command(subcommand)]
        output: OutputCommand,
    },
    /// Read one plan document from stdin.
    SetWorkflow,
    /// Report the state of a plan step.
    #[command(disable_help_flag = true)]
    Step {
        #[arg(allow_hyphen_values = true)]
        id: String,
        #[arg(value_parser = parse_step_state)]
        state: StepState,
    },
}

#[derive(Subcommand)]
pub(crate) enum OutputCommand {
    #[command(disable_help_flag = true)]
    Branch {
        #[arg(allow_hyphen_values = true)]
        name: String,
    },
    #[command(disable_help_flag = true)]
    Pr {
        #[arg(allow_hyphen_values = true)]
        url: String,
    },
    #[command(disable_help_flag = true)]
    File {
        #[arg(allow_hyphen_values = true)]
        path: PathBuf,
        #[arg(value_parser = parse_line)]
        line: Option<NonZeroU32>,
    },
}

pub(super) fn run(command: Command) -> Result<()> {
    let report = match command {
        Command::Step { id, state } => Report::Step(task_report::StepReport::Step { id, state }),
        Command::Update { message } => Report::Status(Status::Update(message)),
        Command::Blocked { message } => Report::Status(Status::Blocked(message)),
        Command::Output { output } => Report::Output(match output {
            OutputCommand::Branch { name } => Output::Branch { name },
            OutputCommand::Pr { url } => Output::Pr { url },
            OutputCommand::File { path, line } => Output::File(FileOutput::discover(&path, line)?),
        }),
        Command::SetWorkflow => {
            Report::Workflow(WorkflowReport::SetWorkflow(plan(std::io::stdin().lock())?))
        }
    };
    let execution_id = std::env::var(EXECUTION_ID_ENV)
        .ok()
        .and_then(|id| uuid::Uuid::parse_str(&id).ok())
        .context("run this command from a Menda agent session")?;
    let socket = std::env::var_os(task_report::SOCKET_ENV)
        .context("run this command from a Menda agent session; MENDA_SOCKET is not set")?;
    report.validate()?;
    let operation = crate::ipc::Operation::ReportTask {
        execution_id: execution_id.to_string(),
        report,
    };
    crate::ipc::client::send_from_session(Path::new(&socket), operation)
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

fn parse_step_state(value: &str) -> Result<StepState, String> {
    match value {
        "started" => Ok(StepState::Started),
        "done" => Ok(StepState::Done),
        "failed" => Ok(StepState::Failed),
        "blocked" => Ok(StepState::Blocked),
        _ => Err("expected started, done, failed, or blocked".into()),
    }
}

fn parse_line(value: &str) -> Result<NonZeroU32, String> {
    let invalid = "line must be a positive decimal number";
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid.into());
    }
    value.parse().map_err(|_| invalid.into())
}
