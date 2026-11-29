//! Resolve an explicit terminal launch without changing task or session records.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

use crate::config::{Config, Provider};
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;

use super::TaskKey;

const RESUME_OPTIONS: [&str; 5] = [
    "--no-daemon",
    "--sandbox",
    "read-only",
    "--ask-for-approval",
    "never",
];
const DISABLED_RESUME_FEATURES: [&str; 4] = ["hooks", "apps", "plugins", "multi_agent"];

pub(super) struct Launch {
    pub(super) program: String,
    pub(super) args: Vec<String>,
    pub(super) cwd: PathBuf,
}

impl Launch {
    pub(super) fn prepare(
        key: TaskKey,
        workspace: PathBuf,
        paths: Option<AppPaths>,
        provider: Provider,
    ) -> Result<Self> {
        let (config, cwd, linked) = match (key, paths) {
            (TaskKey::Saved(id), Some(paths)) => crate::app::runtime()?.block_on(async {
                let ResponseBody::Config { config, .. } =
                    client::request(&paths, Operation::GetConfig).await?
                else {
                    bail!("expected the agent configuration");
                };
                let ResponseBody::MainSession {
                    workspace,
                    session_id,
                    ..
                } = client::request(&paths, Operation::GetMainSession { id }).await?
                else {
                    bail!("expected the task's workspace");
                };
                Ok((*config, workspace.path, session_id))
            })?,
            (TaskKey::Demo(_), _) => (Config::defaults(&workspace), workspace, None),
            (TaskKey::Saved(_), None) => bail!("saved tasks require a daemon connection"),
        };
        ensure!(cwd.is_dir(), "workspace does not exist: {}", cwd.display());
        let executable = match provider {
            Provider::Codex => &config.codex.command,
            Provider::Claude => &config.claude.command,
        };
        Ok(Self {
            program: resolve_program(executable)?,
            args: arguments(provider, linked),
            cwd,
        })
    }
}

pub(super) fn label(provider: Provider) -> &'static str {
    match provider {
        Provider::Codex => "Codex",
        Provider::Claude => "Claude Code",
    }
}

fn arguments(provider: Provider, linked: Option<String>) -> Vec<String> {
    let Some(id) = linked.filter(|_| provider == Provider::Codex) else {
        return Vec::new();
    };
    let mut args = vec!["resume".into(), id];
    args.extend(RESUME_OPTIONS.map(str::to_owned));
    for feature in DISABLED_RESUME_FEATURES {
        args.extend(["--disable".into(), feature.into()]);
    }
    args
}

fn resolve_program(path: &Path) -> Result<String> {
    let executable = |candidate: &Path| {
        candidate
            .metadata()
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    };
    let resolved = if path.is_absolute() {
        executable(path).then(|| path.to_owned())
    } else {
        let dirs = std::env::var_os("PATH").context("PATH is not set")?;
        std::env::split_paths(&dirs)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(path))
            .find(|candidate| executable(candidate))
    };
    resolved
        .and_then(|path| path.into_os_string().into_string().ok())
        .with_context(|| format!(
            "could not find an executable at {}; install the CLI or set its command in menda.conf",
            path.display()
        ))
}
