//! Private application paths and exclusive data-directory ownership.

use std::fs;
#[cfg(any(feature = "desktop", test))]
use std::fs::{File, OpenOptions};
use std::os::unix::fs::MetadataExt;
#[cfg(any(feature = "desktop", test))]
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
#[cfg(any(feature = "desktop", test))]
use fs2::FileExt;

#[derive(Clone, Debug)]
pub(crate) struct AppPaths {
    pub(crate) root: PathBuf,
}

impl AppPaths {
    #[cfg(any(feature = "desktop", test))]
    pub(crate) fn prepare(root: &Path) -> Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root)
            .with_context(|| format!("creating {}", root.display()))?;
        let paths = Self::existing(root)?;
        for directory in ["run", "artifacts", "worktrees"] {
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

    fn existing(root: &Path) -> Result<Self> {
        private_metadata(root, true)?;
        Ok(Self {
            root: root.canonicalize()?,
        })
    }

    pub(crate) fn client(root: &Path) -> Result<Self> {
        let paths = Self::existing(root).with_context(|| {
            format!(
                "cannot access {}. Open the Menda desktop for this data directory",
                root.display()
            )
        })?;
        // The socket may not be published yet. Do not create application state here.
        match private_metadata(&paths.root.join("run"), true) {
            Ok(()) => {}
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) => {}
            Err(error) => return Err(error),
        }
        Ok(paths)
    }

    pub(crate) fn socket(&self) -> PathBuf {
        self.root.join("run/menda.sock")
    }

    #[cfg(any(feature = "desktop", test))]
    pub(crate) fn lock(&self) -> Result<DataDirectoryLock> {
        // Older mendad processes acquire this same persistent lock file.
        let lock = private_file(&self.root.join("run/mendad.lock"))?;
        lock.try_lock_exclusive()
            .with_context(|| format!(
                "cannot lock {}. If another Menda window or an older mendad is running, close it and try again",
                self.root.display()
            ))?;
        let socket = self.socket();
        match fs::symlink_metadata(&socket) {
            Ok(meta) if meta.file_type().is_socket() => fs::remove_file(&socket)?,
            Ok(_) => bail!("refusing to replace a non-socket at {}", socket.display()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Ok(DataDirectoryLock {
            _lock: lock,
            socket,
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

#[cfg(any(feature = "desktop", test))]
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

#[cfg(any(feature = "desktop", test))]
#[derive(Debug)]
pub(crate) struct DataDirectoryLock {
    _lock: File,
    socket: PathBuf,
}

#[cfg(any(feature = "desktop", test))]
impl Drop for DataDirectoryLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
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
