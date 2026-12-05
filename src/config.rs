//! Typed configuration, with separate tokenization and line validation.

mod parser;

use std::collections::BTreeSet;
use std::fs;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub(crate) use parser::parse;

use crate::core::settings::Provider;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct AgentCommand {
    pub(crate) command: PathBuf,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Config {
    pub(crate) codex: AgentCommand,
    pub(crate) claude: AgentCommand,
    /// Accepted for older files, but never used to configure a launch.
    #[serde(skip)]
    pub(crate) retired: BTreeSet<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            codex: AgentCommand {
                command: "codex".into(),
            },
            claude: AgentCommand {
                command: "claude".into(),
            },
            retired: BTreeSet::new(),
        }
    }
}

impl Config {
    pub(crate) fn load(directory: &Path) -> Result<Self> {
        let path = directory.join("menda.conf");
        let text =
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        parse(&path, &text)
    }

    pub(crate) fn load_or_create(directory: &Path) -> Result<Self> {
        let path = directory.join("menda.conf");
        if !path.exists() {
            // Publish a complete default file without replacing a user's concurrent edit.
            let temporary = directory.join(format!(".menda.conf.{}", uuid::Uuid::new_v4()));
            let result = (|| -> Result<()> {
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&temporary)?;
                file.write_all(include_bytes!("config/default.conf"))?;
                file.sync_all()?;
                match fs::hard_link(&temporary, &path) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
                    Err(error) => Err(error.into()),
                }
            })();
            let _ = fs::remove_file(&temporary);
            result?;
        }
        Self::load(directory)
    }

    pub(crate) fn agent_command(&self, provider: Provider) -> &Path {
        match provider {
            Provider::Codex => &self.codex.command,
            Provider::Claude => &self.claude.command,
        }
    }
}

#[cfg(test)]
mod tests;
