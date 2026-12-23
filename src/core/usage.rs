pub(crate) mod claude;

use std::collections::BTreeSet;
use std::ops::AddAssign;

use crate::core::agent::Provider;
use crate::core::exec::Execution;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tokens {
    pub(crate) input: u64,
    pub(crate) cache_write: u64,
    pub(crate) cache_read: u64,
    pub(crate) output: u64,
}

impl Tokens {
    pub(crate) fn used(self) -> u64 {
        self.input
            .saturating_add(self.cache_write)
            .saturating_add(self.output)
    }
}

impl AddAssign for Tokens {
    fn add_assign(&mut self, other: Self) {
        self.input = self.input.saturating_add(other.input);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.output = self.output.saturating_add(other.output);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Usage {
    pub(crate) tokens: Tokens,
    pub(crate) cost: f64,
    pub(crate) priced_replies: u64,
    pub(crate) unpriced: BTreeSet<String>,
}

pub(crate) fn claude_sessions(executions: &[Execution]) -> Vec<String> {
    let mut sessions: Vec<String> = Vec::new();
    for id in executions
        .iter()
        .filter_map(|execution| execution.provider_session.as_ref())
        .filter(|lead| lead.provider == Provider::Claude)
        .filter_map(|lead| lead.session_id.as_ref())
    {
        if !sessions.contains(id) {
            sessions.push(id.clone());
        }
    }
    sessions
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn execution(id: &str, provider: &str, session_id: Option<&str>) -> Execution {
        serde_json::from_value(json!({
            "id": id,
            "workstream_id": "task",
            "spec": { "executable": "/bin/agent", "directory": "/work" },
            "phase": { "phase": "running" },
            "process": null,
            "intended_at": 0,
            "finished_at": null,
            "lead": {
                "provider": provider,
                "workspace": { "path": "/work", "device": 1, "inode": 2 },
                "session_id": session_id,
            },
        }))
        .expect("fixture execution")
    }

    #[test]
    fn a_resumed_claude_session_counts_once_and_codex_sessions_are_skipped() {
        let executions = [
            execution("first", "claude", Some("first")),
            execution("resumed", "claude", Some("first")),
            execution("codex", "codex", Some("thread")),
            execution("unbound", "claude", None),
            execution("second", "claude", Some("other")),
        ];
        assert_eq!(claude_sessions(&executions), ["first", "other"]);
    }
}
