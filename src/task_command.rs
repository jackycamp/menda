//! Agent-facing report commands. These commands only write to stdout.

use anyhow::{Context, Result, bail};

use crate::core::task_report::{self, EXECUTION_ID_ENV, Status};

pub(crate) fn run(args: &[String]) -> Result<()> {
    let report = match args {
        [command, message] if command == "update" => Status::Update(message.to_owned()),
        [command, message] if command == "blocked" => Status::Blocked(message.to_owned()),
        _ => bail!("usage: menda task [update | blocked] MESSAGE"),
    };
    let execution_id = std::env::var(EXECUTION_ID_ENV)
        .ok()
        .and_then(|id| uuid::Uuid::parse_str(&id).ok())
        .context("run this command from a Menda agent run")?;
    task_report::write_record(std::io::stdout().lock(), execution_id, report)
}
