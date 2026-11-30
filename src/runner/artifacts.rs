//! Private bounded execution artifacts and offset-based log reads.
use crate::core::execution::{Execution, FixtureResult, LogStream};
use crate::ipc::ResponseBody;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

pub(crate) fn create(path: &Path) -> Result<File, String> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))
}
pub(super) fn prepare(execution: &Execution) -> Result<(File, File), String> {
    if execution.spec.prompt.len() > 64 * 1024 {
        return Err("prompt exceeds 64 KiB".into());
    }
    let path = &execution.spec.artifacts;
    let mut directories: Vec<_> = path.ancestors().take(4).collect();
    directories.reverse();
    for current in directories {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(current)
            .or_else(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    Ok(())
                } else {
                    Err(error)
                }
            })
            .map_err(|e| e.to_string())?;
        let meta = fs::symlink_metadata(current).map_err(|e| e.to_string())?;
        if !meta.is_dir()
            || meta.file_type().is_symlink()
            || meta.uid() != rustix::process::geteuid().as_raw()
            || meta.mode() & 0o077 != 0
        {
            return Err("artifact directory is not private and owned".into());
        }
    }
    let mut specification = create(&path.join("invocation.json"))?;
    serde_json::to_writer(&mut specification, execution).map_err(|e| e.to_string())?;
    specification.sync_all().map_err(|e| e.to_string())?;
    let prompt_file = if execution.fixture {
        "prompt.json"
    } else {
        "prompt.txt"
    };
    let mut prompt = create(&path.join(prompt_file))?;
    prompt
        .write_all(execution.spec.prompt.as_bytes())
        .and_then(|()| prompt.sync_all())
        .map_err(|e| e.to_string())?;
    Ok((
        create(&path.join("stdout.log"))?,
        create(&path.join("stderr.log"))?,
    ))
}
fn read(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
        .open(path)
        .map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("artifact must be a regular file".into());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("result exceeds 64 KiB".into());
    }
    Ok(bytes)
}
pub(super) fn validate(execution: &Execution) -> Result<(), String> {
    let result: FixtureResult = serde_json::from_slice(&read(
        &execution.spec.artifacts.join("fixture-result.json"),
        64 * 1024,
    )?)
    .map_err(|e| format!("invalid fixture result: {e}"))?;
    if !result.fixture
        || result.execution_id != execution.id
        || result.launch_token != execution.launch_token
        || !result.verification_passed
        || result.summary.trim().is_empty()
    {
        return Err("fixture result lacks matching identity or required verification".into());
    }
    if read(
        &execution.spec.directory.join("fixture-output.txt"),
        64 * 1024,
    )? != b"fixture subprocess wrote this file\n"
    {
        return Err("fixture output evidence differs".into());
    }
    if read(
        &execution.spec.directory.join("fixture-prompt.json"),
        64 * 1024,
    )? != execution.spec.prompt.as_bytes()
    {
        return Err("fixture stdin evidence differs".into());
    }
    Ok(())
}
pub(super) fn manifest(execution: &Execution, value: &impl serde::Serialize) -> Result<(), String> {
    for path in execution.spec.artifacts.ancestors().take(4) {
        private_directory(path)?;
    }
    let mut file = create(&execution.spec.artifacts.join("final.json.tmp"))?;
    serde_json::to_writer(&mut file, &serde_json::json!({"fixture":execution.fixture,"execution_id":execution.id,"launch_token":execution.launch_token,"observed_outcome":value})).map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    fs::rename(
        execution.spec.artifacts.join("final.json.tmp"),
        execution.spec.artifacts.join("final.json"),
    )
    .map_err(|e| e.to_string())?;
    File::open(&execution.spec.artifacts)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())
}
pub(crate) fn log(
    execution: &Execution,
    stream: LogStream,
    offset: u64,
    limit: u32,
) -> Result<ResponseBody, String> {
    if limit == 0 || limit > 16 * 1024 || offset > execution.spec.output_limit {
        return Err("log limit must be 1..16384 and offset within output quota".into());
    }
    for path in execution.spec.artifacts.ancestors().take(4) {
        private_directory(path)?;
    }
    let path = execution.spec.artifacts.join(stream.filename());
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
        .open(path)
        .map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("log must be regular file".into());
    }
    file.seek(SeekFrom::Start(offset))
        .map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(u64::from(limit))
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    // Codex writes UTF-8 JSONL. Leave a split character for the next read so
    // output remains readable across page boundaries and concurrent writes.
    if stream == LogStream::Stdout
        && execution.lead.is_some()
        && limit >= 4
        && let Err(error) = std::str::from_utf8(&bytes)
        && error.error_len().is_none()
    {
        bytes.truncate(error.valid_up_to());
    }
    Ok(ResponseBody::Log {
        execution_id: execution.id.clone(),
        stream,
        offset,
        next_offset: offset + bytes.len() as u64,
        text: String::from_utf8_lossy(&bytes).into_owned(),
    })
}

fn private_directory(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_dir()
        || meta.file_type().is_symlink()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o077 != 0
    {
        return Err("artifact directory is not private and owned".into());
    }
    Ok(())
}

/// Open without following links; observations refer to the checked file descriptor.
pub(super) fn preview_file(execution: &Execution) -> Result<(File, Observation), String> {
    for path in execution.spec.artifacts.ancestors().take(4) {
        private_directory(path)?;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
        .open(execution.spec.artifacts.join("stdout.log"))
        .map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o077 != 0
    {
        return Err("preview log must be a private owned regular file".into());
    }
    if meta.len() > execution.spec.output_limit.min(8 * 1024 * 1024) {
        return Err("preview log exceeds quota".into());
    }
    Ok((
        file,
        Observation {
            device: meta.dev(),
            inode: meta.ino(),
            length: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        },
    ))
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Observation {
    device: u64,
    inode: u64,
    length: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}
