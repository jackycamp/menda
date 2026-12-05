//! The stuff in `~/.menda/`: folder, db path, socket path, lock file, private (0600) files.

use std::fs;
use std::fs::{File, OpenOptions};
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fs2::FileExt;

#[derive(Clone, Debug)]
pub(crate) struct AppData {
    pub(crate) root: PathBuf,
}

impl AppData {
    pub(crate) fn prepare(root: &Path) -> Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root)
            .with_context(|| format!("creating {}", root.display()))?;
        let app_data = Self::existing(root)?;
        for directory in ["run", "artifacts"] {
            let path = app_data.root.join(directory);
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
        Ok(app_data)
    }

    fn existing(root: &Path) -> Result<Self> {
        private_metadata(root, true)?;
        Ok(Self {
            root: root.canonicalize()?,
        })
    }

    pub(crate) fn client(root: &Path) -> Result<Self> {
        let app_data = Self::existing(root).with_context(|| {
            format!(
                "cannot access {}. Open the Menda desktop for this data directory",
                root.display()
            )
        })?;
        // The socket may not be published yet. Do not create application state here.
        match private_metadata(&app_data.root.join("run"), true) {
            Ok(()) => {}
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) => {}
            Err(error) => return Err(error),
        }
        Ok(app_data)
    }

    pub(crate) fn socket(&self) -> PathBuf {
        self.root.join("run/menda.sock")
    }

    pub(crate) fn lock(&self) -> Result<AppDataLock> {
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
        Ok(AppDataLock {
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
pub(crate) struct AppDataLock {
    _lock: File,
    socket: PathBuf,
}

impl Drop for AppDataLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
        // The persistent lock file must not be unlinked: its inode fences writers.
    }
}
