//! Resolve and verify a reported file before opening it in Neovim.

use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::app::executable::{ProcessCommand, find_executable};
use crate::core::task_output::Output;
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;

pub(super) fn prepare(id: String, output_id: i64, paths: AppPaths) -> Result<ProcessCommand> {
    let ResponseBody::TaskOutput { output } = crate::app::runtime()?.block_on(client::request(
        &paths,
        Operation::GetTaskOutput { id, output_id },
    ))?
    else {
        bail!("Expected the saved task output.");
    };
    let Output::File(file) = output.output else {
        bail!("This task output is not a file.");
    };
    let path = file.verify().context("Cannot open the reported file.")?;
    let cwd = path
        .parent()
        .context("Reported file has no parent folder.")?
        .to_path_buf();
    let program = find_executable(Path::new("nvim")).context("Could not find nvim on PATH.")?;
    let mut args = Vec::new();
    if let Some(line) = file.line {
        args.push(format!("+{line}"));
    }
    args.push("--".into());
    args.push(
        path.into_os_string()
            .into_string()
            .ok()
            .context("Reported file path is not UTF-8.")?,
    );
    Ok(ProcessCommand {
        program: program
            .into_os_string()
            .into_string()
            .ok()
            .context("Neovim executable path is not UTF-8.")?,
        args,
        cwd,
    })
}
