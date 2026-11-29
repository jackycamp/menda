//! Resolve an exact, stopped Codex run for interactive resume.

use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};

use crate::adapters::codex;
use crate::core::settings::Provider;
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;

pub(super) struct Launch {
    pub(super) program: String,
    pub(super) args: Vec<String>,
    pub(super) cwd: PathBuf,
}

impl Launch {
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
}
