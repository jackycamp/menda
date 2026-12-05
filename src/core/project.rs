//! Project.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Project {
    // Opaque branch metadata from older databases and saved replies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) registration: Option<serde_json::Value>,
    pub(crate) id: String,
    pub(crate) name: String,
    // Project folder. The saved and wire field name predates folder support.
    pub(crate) repo_path: String,
    pub(crate) created_at: i64,
}
