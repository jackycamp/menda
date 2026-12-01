//! Resolve saved desktop terminal targets.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::adapters::codex;
use crate::core::settings::Provider;
use crate::core::task_output::Output;
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;

pub(super) struct Launch {
    pub(super) program: String,
    pub(super) args: Vec<String>,
    pub(super) session: Option<InteractiveSession>,
    pub(super) cwd: PathBuf,
}

impl Launch {
    pub(super) fn manual(id: String, provider: Provider, paths: AppPaths) -> Result<Self> {
        Self::interactive(id, provider, None, paths)
    }
    pub(super) fn prepare(id: String, execution_id: String, paths: AppPaths) -> Result<Self> {
        Self::interactive(id, Provider::Codex, Some(execution_id), paths)
    }
    fn interactive(
        id: String,
        provider: Provider,
        parent_execution_id: Option<String>,
        paths: AppPaths,
    ) -> Result<Self> {
        let resume = parent_execution_id.is_some();
        let ResponseBody::InteractiveLaunch {
            provider,
            execution_id,
            session_id,
            directory,
            command,
        } = crate::app::runtime()?.block_on(client::request_existing(
            &paths,
            Operation::StartInteractive {
                id,
                provider,
                parent_execution_id,
                owner_pid: std::process::id(),
            },
        ))?
        else {
            bail!("Expected the interactive launch context.")
        };
        let mut session = InteractiveSession {
            settings: None,
            paths,
            id: execution_id,
            exit_code: None,
        };
        let program = crate::paths::find_executable(&command).with_context(|| {
            format!(
                "Could not find {}. Install the provider or set its command in menda.conf.",
                command.display()
            )
        })?;
        let instructions =
            crate::adapters::report_instructions(crate::core::execution::Kind::Interactive);
        let mut args = match provider {
            Provider::Codex => {
                let mut args = session_id
                    .map(codex::resume_arguments)
                    .unwrap_or_else(|| vec!["--no-daemon".into()]);
                args.extend([
                    "-c".into(),
                    format!(
                        "developer_instructions={}",
                        serde_json::Value::String(instructions)
                    ),
                ]);
                args
            }
            Provider::Claude => vec![
                if resume { "--resume" } else { "--session-id" }.into(),
                session_id.context("Claude session ID missing.")?,
                "--append-system-prompt".into(),
                instructions,
            ],
        };
        session.settings = super::hooks::configure(provider, &mut args, &session.paths)?;
        Ok(Self {
            program: program
                .to_str()
                .context("Agent executable path is not UTF-8.")?
                .into(),
            args,
            cwd: directory,
            session: Some(session),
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
            session: None,
            cwd: file.worktree.path,
        })
    }
}

pub(super) struct InteractiveSession {
    settings: Option<tempfile::NamedTempFile>,
    pub(super) paths: AppPaths,
    pub(super) id: String,
    pub(super) exit_code: Option<i32>,
}
impl InteractiveSession {
    pub(super) fn submitted(&self) -> Result<()> {
        crate::app::runtime()?.block_on(client::request_existing(
            &self.paths,
            Operation::SessionEvent {
                provider_session_id: None,
                execution_id: self.id.clone(),
                state: crate::core::execution::Attention::Working,
            },
        ))?;
        Ok(())
    }
    pub(super) fn started(&self, pid: u32) -> Result<()> {
        crate::app::runtime()?.block_on(client::request_existing(
            &self.paths,
            Operation::InteractiveStarted {
                execution_id: self.id.clone(),
                pid,
            },
        ))?;
        Ok(())
    }
}
impl Drop for InteractiveSession {
    fn drop(&mut self) {
        let sent = crate::app::runtime().and_then(|rt| {
            rt.block_on(client::request_existing(
                &self.paths,
                Operation::InteractiveExited {
                    execution_id: self.id.clone(),
                    exit_code: self.exit_code,
                },
            ))
        });
        if let Err(error) = sent {
            eprintln!("menda: could not record terminal exit: {error:#}");
        }
    }
}
