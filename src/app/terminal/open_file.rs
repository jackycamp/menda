use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::app::executable::{ProcessCommand, find_executable};
use crate::core::task_output::{FileOutput, Output};
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;

pub(super) fn prepare(id: String, output_id: i64, paths: &AppPaths) -> Result<ProcessCommand> {
    let ResponseBody::TaskOutput { output } = crate::app::runtime()?.block_on(client::request(
        paths,
        Operation::GetTaskOutput { id, output_id },
    ))?
    else {
        bail!("Expected the saved task output.");
    };
    let Output::File(file) = output.output else {
        bail!("This task output is not a file.");
    };
    editor_command(&file, || {
        find_executable(Path::new("nvim")).context("Could not find nvim on PATH.")
    })
}

// The file is verified before the Neovim lookup, so a stale link reports its own error first.
fn editor_command(
    file: &FileOutput,
    find_nvim: impl FnOnce() -> Result<PathBuf>,
) -> Result<ProcessCommand> {
    let path = file.verify().context("Cannot open the reported file.")?;
    let cwd = path
        .parent()
        .context("Reported file has no parent folder.")?
        .to_path_buf();
    let program = find_nvim()?;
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

#[cfg(test)]
mod tests {
    use std::fs;
    use std::num::NonZeroU32;
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::core::workspace::Identity;

    fn nvim() -> Result<PathBuf> {
        Ok(PathBuf::from("/fixture/bin/nvim"))
    }

    #[test]
    fn opens_the_file_by_absolute_path_from_its_parent_folder() {
        let directory = tempfile::tempdir().expect("fixture folder");
        let folder = directory.path().canonicalize().expect("canonical folder");
        let file = folder.join("notes.txt");
        fs::write(&file, "notes").expect("fixture file");
        let output = FileOutput::discover(&file, NonZeroU32::new(7)).expect("file output");

        let command = editor_command(&output, nvim).expect("editor command");

        assert_eq!(command.program, "/fixture/bin/nvim");
        assert_eq!(command.cwd, folder);
        assert_eq!(
            command.args,
            ["+7", "--", file.to_str().expect("UTF-8 fixture path")]
        );
    }

    #[test]
    fn an_old_folder_and_relative_path_reference_opens_the_same_file() {
        let directory = tempfile::tempdir().expect("fixture folder");
        let folder = directory.path().canonicalize().expect("canonical folder");
        fs::create_dir(folder.join("notes")).expect("fixture subfolder");
        let file = folder.join("notes/file.txt");
        fs::write(&file, "notes").expect("fixture file");
        let saved = Identity::read(&folder).expect("saved folder identity");
        let output: FileOutput = serde_json::from_value(serde_json::json!({
            "worktree": saved,
            "path": "notes/file.txt",
        }))
        .expect("old file output");

        let command = editor_command(&output, nvim).expect("editor command");

        assert_eq!(command.cwd, folder.join("notes"));
        assert_eq!(
            command.args,
            ["--", file.to_str().expect("UTF-8 fixture path")]
        );
    }

    #[test]
    fn a_retargeted_link_is_refused_before_the_editor_lookup() {
        let directory = tempfile::tempdir().expect("fixture folder");
        let folder = directory.path().canonicalize().expect("canonical folder");
        let first = folder.join("first.txt");
        let second = folder.join("second.txt");
        fs::write(&first, "first").expect("first file");
        fs::write(&second, "second").expect("second file");
        let link = folder.join("link.txt");
        fs::write(&link, "saved").expect("saved file");
        let output = FileOutput::discover(&link, None).expect("file output");
        fs::remove_file(&link).expect("remove saved file");
        symlink(&second, &link).expect("retarget the saved path");

        let error = editor_command(&output, || panic!("the editor lookup must not run"))
            .expect_err("a retargeted path must not open");

        assert_eq!(error.to_string(), "Cannot open the reported file.");
        assert!(
            format!("{error:#}").contains("no longer resolves to its saved path"),
            "{error:#}"
        );
    }
}
