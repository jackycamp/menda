//! Read immutable review reports from the retired workflow.
mod files;
#[cfg(test)]
mod fixtures;

use crate::core::snapshot::Snapshot;
#[cfg(test)]
use fixtures::*;
use sha2::{Digest, Sha256};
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
#[cfg(test)]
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
#[cfg(test)]
fn verify(snapshot: &Snapshot) -> Result<(), String> {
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
