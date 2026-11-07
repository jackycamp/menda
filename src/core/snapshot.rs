//! Immutable source versions retain the index independently from the working tree.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) path: String,
    pub(crate) mode: String,
    pub(crate) blob: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Source {
    pub(crate) starting_commit: String,
    pub(crate) head: String,
    pub(crate) branch: String,
    pub(crate) base: Vec<Entry>,
    pub(crate) committed: Vec<Entry>,
    pub(crate) index: Vec<Entry>,
    pub(crate) worktree: Vec<Entry>,
    pub(crate) untracked: Vec<Entry>,
    pub(crate) fingerprint: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub(crate) id: String,
    pub(crate) task: String,
    pub(crate) directory: PathBuf,
    pub(crate) digests: std::collections::BTreeMap<String, String>,
    pub(crate) initial: Option<String>,
    pub(crate) source: Source,
    pub(crate) context: Option<Context>,
    pub(crate) report_digest: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Context {
    #[serde(default)]
    pub(crate) execution_evidence: Vec<super::provider::CommandEvidence>,
    pub(crate) title: String,
    pub(crate) objective: String,
    pub(crate) acceptance: String,
    pub(crate) implementation_execution: String,
    pub(crate) review_execution: String,
    pub(crate) implementation: super::outcomes::Implementation,
    pub(crate) review: super::outcomes::Review,
    pub(crate) assessment: super::outcomes::Assessment,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Page {
    pub(crate) snapshot_id: String,
    pub(crate) offset: u64,
    pub(crate) next_offset: u64,
    pub(crate) eof: bool,
    pub(crate) text: String,
}
