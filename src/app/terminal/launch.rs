//! Resolve saved desktop terminal targets.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

use crate::adapters::codex;
use crate::core::settings::Provider;
use crate::core::task_output::Output;
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;

pub(super) struct Launch {
    pub(super) program: String,
    pub(super) args: Vec<String>,
    pub(super) cwd: PathBuf,
}

impl Launch {
    pub(super) fn manual(id: String, provider: Provider, paths: AppPaths) -> Result<Self> {
        let ResponseBody::ManualLaunch { directory, command } = crate::app::runtime()?.block_on(
            client::request_existing(&paths, Operation::GetManualLaunch { id, provider }),
        )?
        else {
            bail!("Expected the manual agent launch context.");
        };
        let program = crate::paths::find_executable(&command).with_context(|| {
            format!(
                "Could not find {}. Install the provider or set its command in menda.conf.",
                command.display()
            )
        })?;
        Ok(Self {
            program: program
                .into_os_string()
                .into_string()
                .ok()
                .context("Agent executable path is not UTF-8.")?,
            // Let the native CLI handle trust and interactive defaults. Never resume a run here.
            args: Vec::new(),
            cwd: directory,
        })
    }

    pub(super) fn prepare(id: String, execution_id: String, paths: AppPaths) -> Result<Self> {
        let ResponseBody::RunSession {
            provider,
            session_id,
            directory,
            executable,
        } = crate::app::runtime()?.block_on(client::request_existing(
            &paths,
            Operation::GetRunSession { id, execution_id },
        ))?
        else {
            bail!("Expected the saved agent session.");
        };
        ensure!(
            provider == Provider::Codex,
            "This provider does not support interactive resume."
        );
        let program =
            codex::executable(&executable).map_err(|fault| anyhow::anyhow!("{}", fault.message))?;
        Ok(Self {
            program: program
                .into_os_string()
                .into_string()
                .ok()
                .context("Codex executable path is not UTF-8.")?,
            args: codex::resume_arguments(session_id),
            cwd: directory,
        })
    }

    pub(super) fn file(id: String, output_id: i64, paths: AppPaths) -> Result<Self> {
        let ResponseBody::TaskOutput { output } = crate::app::runtime()?.block_on(
            client::request_existing(&paths, Operation::GetTaskOutput { id, output_id }),
        )?
        else {
            bail!("Expected the saved task output.");
        };
        let Output::File(file) = output.output else {
            bail!("This task output is not a file.");
        };
        file.verify().context("Cannot open the reported file.")?;
        let program = crate::paths::find_executable(Path::new("nvim"))
            .context("Could not find nvim on PATH.")?;
        let mut args = Vec::new();
        if let Some(line) = file.line {
            args.push(format!("+{line}"));
        }
        args.push("--".into());
        args.push(
            file.path
                .into_os_string()
                .into_string()
                .ok()
                .context("Reported file path is not UTF-8.")?,
        );
        Ok(Self {
            program: program
                .into_os_string()
                .into_string()
                .ok()
                .context("Neovim executable path is not UTF-8.")?,
            args,
            cwd: file.worktree.path,
        })
    }
}
