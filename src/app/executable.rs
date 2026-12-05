use std::path::{Path, PathBuf};

#[derive(Debug)]
pub(super) struct ProcessCommand {
    pub(super) program: String,
    pub(super) args: Vec<String>,
    pub(super) cwd: PathBuf,
}

// Relative PATH entries are skipped, so the current folder cannot supply the program.
pub(super) fn find_executable(path: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    let is_executable = |path: &Path| {
        path.metadata()
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    };
    if path.is_absolute() {
        is_executable(path).then(|| path.to_owned())
    } else {
        std::env::var_os("PATH").and_then(|dirs| {
            std::env::split_paths(&dirs)
                .filter(|directory| directory.is_absolute())
                .map(|directory| directory.join(path))
                .find(|candidate| is_executable(candidate))
        })
    }
}
