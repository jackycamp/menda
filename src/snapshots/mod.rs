//! Bounded immutable review captures; native Git and the source index remain read-only.
mod files;
mod render;
use crate::core::snapshot::{Entry, Snapshot, Source};
use crate::git_command as git;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;
const PATH_LIMIT: usize = 512;
const TOTAL_LIMIT: usize = 16 * 1024 * 1024;
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Captured {
    pub(crate) source: Source,
    pub(crate) blobs: BTreeMap<String, Vec<u8>>,
}
fn command(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    git::run(root, args, None).map_err(|e| e.message)
}
fn hash(root: &Path, bytes: &[u8]) -> Result<String, String> {
    String::from_utf8(
        git::bytes_input(root, &["hash-object", "--stdin"], bytes).map_err(|e| e.message)?,
    )
    .map(|s| s.trim().to_owned())
    .map_err(|e| e.to_string())
}
fn path(bytes: &[u8]) -> Result<String, String> {
    let value =
        std::str::from_utf8(bytes).map_err(|_| "Snapshot cannot retain a non-UTF-8 path")?;
    if value.is_empty() {
        return Err("Empty snapshot path".into());
    }
    Ok(value.into())
}
fn mode(value: &str) -> Result<(), String> {
    if matches!(value, "100644" | "100755" | "120000") {
        Ok(())
    } else {
        Err(format!(
            "Unsupported Git mode {value}; submodules require separate support"
        ))
    }
}
fn tree(root: &Path, reference: &str) -> Result<Vec<Entry>, String> {
    let bytes = command(root, &["ls-tree", "-rz", "--full-tree", reference])?;
    let mut entries = Vec::new();
    for row in bytes.split(|b| *b == 0).filter(|row| !row.is_empty()) {
        let tab = row
            .iter()
            .position(|b| *b == b'\t')
            .ok_or("Invalid Git tree entry")?;
        let header = std::str::from_utf8(&row[..tab])
            .map_err(|e| e.to_string())?
            .split_whitespace()
            .collect::<Vec<_>>();
        if header.len() != 3 || header[1] != "blob" {
            return Err("Snapshot cannot retain non-blob Git entries, including submodules".into());
        }
        mode(header[0])?;
        entries.push(Entry {
            path: path(&row[tab + 1..])?,
            mode: header[0].into(),
            blob: header[2].into(),
        });
    }
    Ok(entries)
}
fn index(root: &Path) -> Result<Vec<Entry>, String> {
    let bytes = command(root, &["ls-files", "--stage", "-z"])?;
    let mut entries = Vec::new();
    for row in bytes.split(|b| *b == 0).filter(|row| !row.is_empty()) {
        let tab = row
            .iter()
            .position(|b| *b == b'\t')
            .ok_or("Invalid Git index entry")?;
        let header = std::str::from_utf8(&row[..tab])
            .map_err(|e| e.to_string())?
            .split_whitespace()
            .collect::<Vec<_>>();
        if header.len() != 3 || header[2] != "0" {
            return Err("Snapshot cannot retain an unmerged index".into());
        }
        mode(header[0])?;
        entries.push(Entry {
            path: path(&row[tab + 1..])?,
            mode: header[0].into(),
            blob: header[1].into(),
        });
    }
    Ok(entries)
}
fn insert(
    blobs: &mut BTreeMap<String, Vec<u8>>,
    blob: String,
    bytes: Vec<u8>,
) -> Result<(), String> {
    if bytes.len() > files::FILE_LIMIT {
        return Err("Snapshot version exceeds 1 MiB".into());
    }
    if !blobs.contains_key(&blob) {
        if blobs.values().map(Vec::len).sum::<usize>() + bytes.len() > TOTAL_LIMIT {
            return Err("Snapshot content exceeds 16 MiB".into());
        }
        blobs.insert(blob, bytes);
    }
    Ok(())
}
fn once(root: &Path, base: &str) -> Result<Captured, String> {
    let observed = crate::checkout::inspect(root.to_str().ok_or("Snapshot root must be UTF-8")?)
        .map_err(|e| e.message)?;
    let starting_commit = crate::worktrees::commit(root, base).map_err(|e| e.message)?;
    let mut source = Source {
        starting_commit,
        head: observed.commit,
        branch: observed.branch,
        base: tree(root, base)?,
        committed: tree(root, "HEAD")?,
        index: index(root)?,
        worktree: Vec::new(),
        untracked: Vec::new(),
        fingerprint: String::new(),
    };
    let tracked: BTreeSet<_> = source
        .base
        .iter()
        .chain(&source.committed)
        .chain(&source.index)
        .map(|entry| entry.path.clone())
        .collect();
    let untracked = command(root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let untracked = untracked
        .split(|b| *b == 0)
        .filter(|row| !row.is_empty())
        .map(path)
        .collect::<Result<BTreeSet<_>, _>>()?;
    if tracked.len() + untracked.len() > PATH_LIMIT {
        return Err("Snapshot exceeds 512 paths".into());
    }
    let mut blobs = BTreeMap::new();
    for entry in source
        .base
        .iter()
        .chain(&source.committed)
        .chain(&source.index)
    {
        if !blobs.contains_key(&entry.blob) {
            insert(
                &mut blobs,
                entry.blob.clone(),
                command(root, &["cat-file", "blob", &entry.blob])?,
            )?;
        }
    }
    let fd = files::root(root)?;
    for (paths, entries) in [
        (&tracked, &mut source.worktree),
        (&untracked, &mut source.untracked),
    ] {
        for path in paths {
            if let Some((mode, bytes)) = files::read(&fd, path)? {
                let blob = hash(root, &bytes)?;
                insert(&mut blobs, blob.clone(), bytes)?;
                entries.push(Entry {
                    path: path.clone(),
                    mode,
                    blob,
                });
            }
        }
    }
    let manifest = serde_json::to_vec(&source).map_err(|e| e.to_string())?;
    if manifest.len() > 1024 * 1024 {
        return Err("Snapshot metadata exceeds 1 MiB".into());
    }
    source.fingerprint = digest(&manifest);
    Ok(Captured { source, blobs })
}
pub(crate) fn capture(root: &Path, base: &str) -> Result<Captured, String> {
    capture_between(root, base, || {})
}
fn capture_between(root: &Path, base: &str, between: impl FnOnce()) -> Result<Captured, String> {
    let before = once(root, base)?;
    between();
    let after = once(root, base)?;
    if before != after {
        return Err("Workspace changed during snapshot capture; approval blocked".into());
    }
    Ok(after)
}
fn private(path: &Path) -> Result<(), String> {
    fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .or_else(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                Ok(())
            } else {
                Err(e)
            }
        })
        .map_err(|e| e.to_string())?;
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_dir()
        || meta.file_type().is_symlink()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o077 != 0
    {
        return Err("Snapshot directory is not private and owned".into());
    }
    Ok(())
}
fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| e.to_string())?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| e.to_string())
}
pub(crate) fn retain(
    root: &Path,
    task: &str,
    initial: Option<String>,
    captured: &Captured,
) -> Result<Snapshot, String> {
    retain_inner(root, task, initial, captured, None, None)
}
pub(crate) fn retain_review(
    root: &Path,
    task: &str,
    initial: &Snapshot,
    captured: &Captured,
    context: crate::core::snapshot::Context,
) -> Result<Snapshot, String> {
    verify(initial)?;
    retain_inner(
        root,
        task,
        Some(initial.id.clone()),
        captured,
        Some(context),
        Some(initial),
    )
}
fn retain_inner(
    root: &Path,
    task: &str,
    initial: Option<String>,
    captured: &Captured,
    context: Option<crate::core::snapshot::Context>,
    initial_snapshot: Option<&Snapshot>,
) -> Result<Snapshot, String> {
    let artifacts = root.join("artifacts");
    private(&artifacts)?;
    let task_root = artifacts.join(task);
    private(&task_root)?;
    let snapshots = task_root.join("snapshots");
    private(&snapshots)?;
    let id = uuid::Uuid::new_v4().to_string();
    let directory = snapshots.join(&id);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .map_err(|e| e.to_string())?;
    let blob_root = directory.join("blobs");
    private(&blob_root)?;
    for (hash, bytes) in &captured.blobs {
        write(&blob_root.join(hash), bytes)?;
    }
    let mut snapshot = Snapshot {
        id,
        task: task.into(),
        directory: directory.clone(),
        digests: captured
            .blobs
            .iter()
            .map(|(hash, bytes)| (hash.clone(), digest(bytes)))
            .collect(),
        initial,
        source: captured.source.clone(),
        context,
        report_digest: None,
    };
    if let Some(initial_snapshot) = initial_snapshot {
        let report = render::report(&snapshot, initial_snapshot)?;
        snapshot.report_digest = Some(digest(report.as_bytes()));
        write(&directory.join("review.txt"), report.as_bytes())?;
    }
    write(
        &directory.join("manifest.json"),
        &serde_json::to_vec(&snapshot).map_err(|e| e.to_string())?,
    )?;
    for path in [
        &blob_root, &directory, &snapshots, &task_root, &artifacts, root,
    ] {
        sync_directory(path)?;
    }
    Ok(snapshot)
}
#[cfg(test)]
thread_local! {static SYNC_FAILURE:std::cell::RefCell<Option<std::path::PathBuf>>=const {std::cell::RefCell::new(None)};}
#[cfg(test)]
pub(crate) fn fail_next_directory_sync(path: &Path) {
    SYNC_FAILURE.with(|fault| *fault.borrow_mut() = Some(path.to_path_buf()));
}
fn sync_directory(path: &Path) -> Result<(), String> {
    #[cfg(test)]
    if SYNC_FAILURE.with(|fault| {
        let mut fault = fault.borrow_mut();
        if fault.as_deref() == Some(path) {
            fault.take();
            true
        } else {
            false
        }
    }) {
        return Err(format!(
            "Injected snapshot ancestor sync failure: {}",
            path.display()
        ));
    }
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|e| format!("Snapshot directory sync failed: {}: {e}", path.display()))
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
#[cfg(test)]
pub(crate) fn read(snapshot: &Snapshot, blob: &str) -> Result<Vec<u8>, String> {
    verify_manifest(snapshot)?;
    blob_bytes(snapshot, blob)
}
fn verify_manifest(snapshot: &Snapshot) -> Result<(), String> {
    let fd = files::root(&snapshot.directory)?;
    let (_, data) =
        files::read(&fd, "manifest.json")?.ok_or("Retained snapshot manifest missing")?;
    let retained: Snapshot = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    if &retained != snapshot {
        return Err("Retained snapshot manifest differs".into());
    }
    Ok(())
}
fn blob_bytes(snapshot: &Snapshot, blob: &str) -> Result<Vec<u8>, String> {
    let expected = snapshot
        .digests
        .get(blob)
        .ok_or("Blob is not part of the retained snapshot")?;
    let fd = files::root(&snapshot.directory)?;
    let (mode, bytes) =
        files::read(&fd, &format!("blobs/{blob}"))?.ok_or("Retained snapshot blob missing")?;
    if mode != "100644" || digest(&bytes) != *expected {
        return Err("Retained snapshot blob digest or type differs".into());
    }
    Ok(bytes)
}
pub(crate) fn verify(snapshot: &Snapshot) -> Result<(), String> {
    verify_manifest(snapshot)?;
    for blob in snapshot.digests.keys() {
        blob_bytes(snapshot, blob)?;
    }
    if snapshot.report_digest.is_some() {
        review_page(snapshot, 0, 1)?;
    }
    Ok(())
}
pub(crate) fn review_page(
    snapshot: &Snapshot,
    offset: u64,
    limit: u32,
) -> Result<crate::core::snapshot::Page, String> {
    if limit == 0 || limit > 16384 {
        return Err("Review page limit must be 1..16384 bytes".into());
    }
    verify_manifest(snapshot)?;
    let expected = snapshot
        .report_digest
        .as_ref()
        .ok_or("Snapshot has no review report")?;
    let fd = files::root(&snapshot.directory)?;
    let (mode, bytes) =
        files::read_limited(&fd, "review.txt", 64 * 1024 * 1024)?.ok_or("Review report missing")?;
    if mode != "100644" || digest(&bytes) != *expected {
        return Err("Retained review digest or type differs".into());
    }
    let start = usize::try_from(offset).map_err(|_| "Review offset too large")?;
    if start > bytes.len() {
        return Err("Review offset exceeds retained report".into());
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| "Retained review is not UTF-8")?;
    if !text.is_char_boundary(start) {
        return Err("Review offset splits a UTF-8 character".into());
    }
    let mut end = (start + limit as usize).min(bytes.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    if end == start && start < bytes.len() {
        return Err("Review page limit splits a UTF-8 character".into());
    }
    Ok(crate::core::snapshot::Page {
        snapshot_id: snapshot.id.clone(),
        offset,
        next_offset: end as u64,
        eof: end == bytes.len(),
        text: text[start..end].to_owned(),
    })
}

#[cfg(test)]
mod tests;
