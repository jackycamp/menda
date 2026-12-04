//! Private application paths and OS-level daemon ownership.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fs2::FileExt;

#[derive(Clone, Debug)]
pub(crate) struct AppPaths {
    pub(crate) root: PathBuf,
}

impl AppPaths {
    pub(crate) fn prepare(root: &Path) -> Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root)
            .with_context(|| format!("creating {}", root.display()))?;
        private_metadata(root, true)?;
        let paths = Self {
            root: root.canonicalize()?,
        };
        for directory in ["run", "logs", "artifacts", "worktrees"] {
            let path = paths.root.join(directory);
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&path)
                .or_else(|error| {
                    if error.kind() == std::io::ErrorKind::AlreadyExists {
                        Ok(())
                    } else {
                        Err(error)
                    }
                })?;
            private_metadata(&path, true)?;
        }
        Ok(paths)
    }

    pub(crate) fn socket(&self) -> PathBuf {
        self.root.join("run/menda.sock")
    }

    pub(crate) fn lock(&self) -> Result<DaemonGuard> {
        let lock = private_file(&self.root.join("run/mendad.lock"))?;
        lock.try_lock_exclusive()
            .context("another daemon owns this data directory")?;
        let socket = self.socket();
        match fs::symlink_metadata(&socket) {
            Ok(meta) if meta.file_type().is_socket() => fs::remove_file(&socket)?,
            Ok(_) => bail!("refusing to replace a non-socket at {}", socket.display()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let pid_path = self.root.join("run/mendad.pid");
        let mut pid = private_file(&pid_path)?;
        pid.set_len(0)?;
        writeln!(pid, "{}", std::process::id())?;
        Ok(DaemonGuard {
            _lock: lock,
            socket,
            pid_path,
        })
    }
}

fn private_metadata(path: &Path, directory: bool) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink()
        || meta.is_dir() != directory
        || (!directory && !meta.is_file())
    {
        bail!(
            "{} must be a real {}",
            path.display(),
            if directory {
                "directory"
            } else {
                "regular file"
            }
        );
    }
    if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
        bail!(
            "{} must be owned by the current user with no group or other access",
            path.display()
        );
    }
    Ok(())
}

pub(crate) fn private_file(path: &Path) -> Result<File> {
    if fs::symlink_metadata(path).is_ok() {
        private_metadata(path, false)?;
    }
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .open(path)?;
    private_metadata(path, false)?;
    Ok(file)
}

#[derive(Debug)]
pub(crate) struct DaemonGuard {
    _lock: File,
    socket: PathBuf,
    pid_path: PathBuf,
}

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
        let _ = fs::remove_file(&self.pid_path);
        // The persistent lock file must not be unlinked: its inode fences writers.
    }
}

#[cfg(feature = "desktop")]
/// Find an executable without searching relative PATH entries.
pub(crate) fn find_executable(path: &Path) -> Option<PathBuf> {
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
