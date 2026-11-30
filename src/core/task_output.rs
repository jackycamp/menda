//! Agent-reported output references and the worktree that contains a reported file.

use std::num::NonZeroU32;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::workspace::Identity;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Output {
    Branch { name: String },
    Pr { url: String },
    File(FileOutput),
}

impl Output {
    pub(crate) fn validate(&self) -> Result<()> {
        let value = match self {
            Self::Branch { name } => name,
            Self::Pr { url } => {
                let parsed = url::Url::parse(url).context("invalid PR URL")?;
                ensure!(
                    url.split_once("://").is_some_and(|(scheme, _)| {
                        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
                    }) && parsed.host().is_some(),
                    "a PR URL must use HTTP or HTTPS"
                );
                ensure!(
                    parsed.username().is_empty() && parsed.password().is_none(),
                    "a PR URL must not include credentials"
                );
                url
            }
            Self::File(file) => return file.validate(),
        };
        ensure!(!value.trim().is_empty(), "an output value is required");
        ensure!(
            value.len() <= 2048,
            "an output value must be at most 2048 bytes"
        );
        ensure!(
            !value.chars().any(char::is_control),
            "an output value must be a single line without control characters"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileOutput {
    pub(crate) worktree: Identity,
    pub(crate) path: PathBuf,
    pub(crate) line: Option<NonZeroU32>,
}

impl FileOutput {
    /// Resolve the file against the worktree that contains it, including linked worktrees.
    pub(crate) fn discover(path: &Path, line: Option<NonZeroU32>) -> Result<Self> {
        let path = path
            .canonicalize()
            .with_context(|| format!("could not resolve file {}", path.display()))?;
        ensure!(path.is_file(), "{} is not a regular file", path.display());
        let parent = path.parent().context("file has no parent directory")?;
        let root = crate::git_command::text(parent, &["rev-parse", "--show-toplevel"]).map_err(
            |fault| anyhow::anyhow!("could not locate the file's worktree: {}", fault.message),
        )?;
        let worktree = crate::worktrees::identity(Path::new(&root))
            .map_err(|fault| anyhow::anyhow!("{}", fault.message))?;
        let relative = path
            .strip_prefix(&worktree.path)
            .context("file is outside its worktree")?;
        let output = Self {
            worktree,
            path: relative.to_owned(),
            line,
        };
        output.validate()?;
        Ok(output)
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.worktree.path.is_absolute()
                && self
                    .worktree
                    .path
                    .components()
                    .all(|part| { matches!(part, Component::RootDir | Component::Normal(_)) }),
            "a file output requires an absolute worktree path"
        );
        ensure!(
            !self.path.as_os_str().is_empty()
                && self
                    .path
                    .components()
                    .all(|part| matches!(part, Component::Normal(_))),
            "a file output requires a path inside its worktree"
        );
        for path in [&self.worktree.path, &self.path] {
            let text = path.to_str().context("file output paths must be UTF-8")?;
            ensure!(
                text.len() <= 2048 && !text.chars().any(char::is_control),
                "file output paths must be at most 2048 bytes without control characters"
            );
        }
        Ok(())
    }

    /// Check the saved worktree identity and canonical path before opening the file.
    #[cfg(feature = "desktop")]
    pub(crate) fn verify(&self) -> Result<()> {
        self.validate()?;
        let current = Self::discover(&self.worktree.path.join(&self.path), self.line)?;
        ensure!(
            current.worktree == self.worktree && current.path == self.path,
            "the reported file no longer resolves to its saved worktree and path"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct SavedOutput {
    pub(crate) id: i64,
    pub(crate) run_id: String,
    pub(crate) reported_at: i64,
    pub(crate) output: Output,
}
