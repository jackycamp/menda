//! Agent-reported output references. New file links use a canonical absolute path.

use std::num::NonZeroU32;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::workspace::Identity;

/// Byte limit for a branch, pull request URL, or other one-line output value.
const MAX_VALUE: usize = 2048;
/// Byte limit for a reported file path.
const MAX_PATH: usize = 4096;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Output {
    Branch { name: String },
    Pr { url: String },
    File(FileOutput),
}

impl Output {
    pub(super) fn validate(&self) -> Result<()> {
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
            value.len() <= MAX_VALUE,
            "an output value must be at most {MAX_VALUE} bytes"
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
    /// Old reports and old clients used a path relative to a saved directory.
    #[serde(default, rename = "worktree", skip_serializing_if = "Option::is_none")]
    legacy_directory: Option<Identity>,
    path: PathBuf,
    pub(crate) line: Option<NonZeroU32>,
}

impl FileOutput {
    /// Resolve the submitted path from the caller's current directory.
    pub(crate) fn discover(path: &Path, line: Option<NonZeroU32>) -> Result<Self> {
        let output = Self {
            path: regular_file(path)?,
            line,
            legacy_directory: None,
        };
        output.validate()?;
        Ok(output)
    }

    /// The path shown for this link, even if the file no longer exists.
    pub(crate) fn path(&self) -> PathBuf {
        self.legacy_directory
            .as_ref()
            .map_or_else(|| self.path.clone(), |dir| dir.path.join(&self.path))
    }

    fn validate(&self) -> Result<()> {
        if let Some(directory) = &self.legacy_directory {
            validate_absolute_path(&directory.path)?;
            ensure!(
                !self.path.as_os_str().is_empty()
                    && self
                        .path
                        .components()
                        .all(|part| matches!(part, Component::Normal(_))),
                "an older file output must have a path inside its saved folder"
            );
            validate_path_text(&self.path)
        } else {
            validate_absolute_path(&self.path)
        }
    }

    /// Check that the saved path still points to a regular file, not a new target.
    pub(crate) fn verify(&self) -> Result<PathBuf> {
        self.validate()?;
        if let Some(directory) = &self.legacy_directory {
            ensure!(
                directory.matches_directory(),
                "the original folder no longer matches the saved folder"
            );
        }
        let path = self.path();
        let resolved = regular_file(&path)?;
        ensure!(
            resolved == path,
            "the reported file no longer resolves to its saved path"
        );
        Ok(resolved)
    }

    /// Normalize old inputs as well as current reports before they are saved.
    pub(crate) fn into_canonical(mut self) -> Result<Self> {
        self.path = self.verify()?;
        self.legacy_directory = None;
        self.validate()?;
        Ok(self)
    }
}

fn regular_file(path: &Path) -> Result<PathBuf> {
    let resolved = path
        .canonicalize()
        .with_context(|| format!("could not resolve file {}", path.display()))?;
    ensure!(
        resolved.is_file(),
        "{} is not a regular file",
        resolved.display()
    );
    Ok(resolved)
}

fn validate_absolute_path(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && path
                .components()
                .all(|part| matches!(part, Component::RootDir | Component::Normal(_))),
        "a file output requires an absolute path"
    );
    validate_path_text(path)
}

fn validate_path_text(path: &Path) -> Result<()> {
    let text = path.to_str().context("file output paths must be UTF-8")?;
    ensure!(
        text.len() <= MAX_PATH && !text.chars().any(char::is_control),
        "file output paths must be at most {MAX_PATH} bytes without control characters"
    );
    Ok(())
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct SavedOutput {
    pub(crate) id: i64,
    pub(crate) run_id: String,
    pub(crate) reported_at: i64,
    pub(crate) output: Output,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_new_reference_canonicalizes_a_file_and_refuses_a_retargeted_symlink() {
        let root = tempfile::tempdir().expect("plain fixture folder");
        let file = root.path().join("actual.txt");
        let alias = root.path().join("alias.txt");
        std::fs::write(&file, "contents").expect("fixture file");
        std::os::unix::fs::symlink(&file, &alias).expect("alias");
        let absolute = file.canonicalize().expect("canonical path");
        let output = FileOutput::discover(&alias, NonZeroU32::new(7)).expect("resolve the file");
        assert_eq!(output.path(), absolute);
        assert_eq!(
            serde_json::to_value(&output).unwrap(),
            json!({"path":absolute,"line":7})
        );
        assert_eq!(output.verify().expect("open the original file"), absolute);
        assert!(FileOutput::discover(root.path(), None).is_err());
        assert!(FileOutput::discover(&root.path().join("missing"), None).is_err());
        std::fs::remove_file(&file).expect("remove the original file");
        let different = root.path().join("different.txt");
        std::fs::write(&different, "different file").expect("replacement target");
        std::os::unix::fs::symlink(&different, &file).expect("replacement symlink");
        assert!(
            output
                .verify()
                .unwrap_err()
                .to_string()
                .contains("saved path")
        );
    }

    #[test]
    fn an_old_reference_opens_without_git_but_requires_its_saved_folder_identity() {
        let root = tempfile::tempdir().expect("plain fixture folder");
        let folder = root.path().join("previous workspace");
        std::fs::create_dir_all(folder.join("notes")).expect("original folder");
        let file = folder.join("notes/file.txt");
        std::fs::write(&file, "saved output").expect("fixture file");
        let directory = Identity::read(&folder).expect("older directory identity");
        let old = format!(
            r#"{{"worktree":{},"path":"notes//./file.txt","line":null}}"#,
            serde_json::to_string(&directory).unwrap()
        );
        let output: FileOutput = serde_json::from_str(&old).expect("read the saved link");
        assert_eq!(
            serde_json::to_string(&output).unwrap(),
            old,
            "old retries keep their shape"
        );
        assert_eq!(
            output.verify().expect("open without Git").as_os_str(),
            file.canonicalize()
                .expect("canonical saved file")
                .as_os_str()
        );
        assert_eq!(
            serde_json::to_value(
                output
                    .clone()
                    .into_canonical()
                    .expect("normalize older input")
            )
            .unwrap(),
            json!({"path":directory.path.join("notes/file.txt"),"line":null})
        );
        let escaped: FileOutput =
            serde_json::from_value(json!({"worktree":directory,"path":"../notes.txt"}))
                .expect("parse before path validation");
        assert!(escaped.verify().is_err());
        std::fs::rename(&folder, root.path().join("moved-original")).expect("preserve old inode");
        std::fs::create_dir_all(folder.join("notes")).expect("replace folder");
        std::fs::write(file, "new file").expect("matching name in replacement folder");
        assert!(
            output
                .verify()
                .unwrap_err()
                .to_string()
                .contains("saved folder")
        );
    }
}
