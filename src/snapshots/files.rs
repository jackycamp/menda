//! Directory-relative reads never follow captured paths or their parent symlinks.
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use std::fs::File;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};
pub(super) const FILE_LIMIT: usize = 1024 * 1024;
pub(super) fn root(path: &Path) -> Result<OwnedFd, String> {
    fs::open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .map_err(|e| e.to_string())
}
pub(super) fn read(root: &OwnedFd, path: &str) -> Result<Option<(String, Vec<u8>)>, String> {
    read_limited(root, path, FILE_LIMIT)
}
pub(super) fn read_limited(
    root: &OwnedFd,
    path: &str,
    limit: usize,
) -> Result<Option<(String, Vec<u8>)>, String> {
    let components: Vec<_> = Path::new(path).components().collect();
    if components.is_empty()
        || components
            .iter()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err("Snapshot path is not a safe relative filename".into());
    }
    let mut parent = rustix::io::dup(root).map_err(|e| e.to_string())?;
    for component in &components[..components.len() - 1] {
        match fs::openat(
            &parent,
            component.as_os_str(),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        ) {
            Ok(fd) => parent = fd,
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(error) => {
                return Err(format!(
                    "Snapshot parent component cannot be read without following symlinks: {path}: {error}"
                ));
            }
        }
    }
    let name = components
        .last()
        .ok_or("Snapshot path missing filename")?
        .as_os_str();
    let metadata = match fs::statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(metadata) => metadata,
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(error) => return Err(format!("Snapshot cannot inspect {path}: {error}")),
    };
    match FileType::from_raw_mode(metadata.st_mode) {
        FileType::Symlink => {
            let bytes = fs::readlinkat(&parent, name, Vec::new())
                .map_err(|e| e.to_string())?
                .into_bytes();
            if bytes.len() > limit {
                return Err(format!("Symlink target exceeds 1 MiB: {path}"));
            }
            Ok(Some(("120000".into(), bytes)))
        }
        FileType::RegularFile => {
            let fd = fs::openat(
                &parent,
                name,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK,
                Mode::empty(),
            )
            .map_err(|e| e.to_string())?;
            let mut file = File::from(fd);
            let before = file.metadata().map_err(|e| e.to_string())?;
            if !before.is_file() || before.len() > limit as u64 {
                return Err(format!("Unsupported or oversized snapshot file: {path}"));
            }
            let mut bytes = Vec::new();
            (&mut file)
                .take((limit + 1) as u64)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            let after = file.metadata().map_err(|e| e.to_string())?;
            if bytes.len() > limit
                || before.dev() != after.dev()
                || before.ino() != after.ino()
                || before.len() != after.len()
                || before.mode() != after.mode()
                || before.mtime() != after.mtime()
                || before.mtime_nsec() != after.mtime_nsec()
            {
                return Err(format!("File changed during snapshot capture: {path}"));
            }
            Ok(Some((
                if before.mode() & 0o111 != 0 {
                    "100755"
                } else {
                    "100644"
                }
                .into(),
                bytes,
            )))
        }
        _ => Err(format!("Snapshot cannot retain special file: {path}")),
    }
}
