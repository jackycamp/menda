//! Agent-facing report commands. These commands only write to stdout.

use std::num::NonZeroU32;
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::core::task_output::{FileOutput, Output};
use crate::core::task_report::{self, EXECUTION_ID_ENV, Report, Status};

pub(crate) fn run(args: &[String]) -> Result<()> {
    let report = match args {
        [command, message] if command == "update" => {
            Report::Status(Status::Update(message.to_owned()))
        }
        [command, message] if command == "blocked" => {
            Report::Status(Status::Blocked(message.to_owned()))
        }
        [command, args @ ..] if command == "output" => Report::Output(output(args)?),
        _ => bail!("usage: menda task [update | blocked] MESSAGE | menda task output …"),
    };
    let execution_id = std::env::var(EXECUTION_ID_ENV)
        .ok()
        .and_then(|id| uuid::Uuid::parse_str(&id).ok())
        .context("run this command from a Menda agent run")?;
    task_report::write_record(std::io::stdout().lock(), execution_id, report)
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
