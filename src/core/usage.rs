pub(crate) mod claude;

use std::collections::BTreeSet;
use std::ops::AddAssign;
use std::path::PathBuf;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Session {
    pub(crate) id: String,
    pub(crate) workspace: PathBuf,
}

pub(crate) fn claude_sessions(executions: &[Execution]) -> Vec<Session> {
    let mut sessions: Vec<Session> = Vec::new();
    for lead in executions
        .iter()
        .filter_map(|execution| execution.provider_session.as_ref())
        .filter(|lead| lead.provider == Provider::Claude)
    {
        if let Some(id) = &lead.session_id
            && !sessions.iter().any(|known| &known.id == id)
        {
            sessions.push(Session {
                id: id.clone(),
                workspace: lead.workspace.path.clone(),
            });
        }
    }
    sessions
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn execution(id: &str, provider: &str, session_id: Option<&str>, path: &str) -> Execution {
        serde_json::from_value(json!({
            "id": id,
            "workstream_id": "task",
            "spec": { "executable": "/bin/agent", "directory": path },
            "phase": { "phase": "running" },
            "process": null,
            "intended_at": 0,
            "finished_at": null,
            "lead": {
                "provider": provider,
                "workspace": { "path": path, "device": 1, "inode": 2 },
                "session_id": session_id,
            },
        }))
        .expect("fixture execution")
    }

    #[test]
    fn a_resumed_claude_session_counts_once_and_codex_sessions_are_skipped() {
        let executions = [
            execution("first", "claude", Some("first"), "/work/one"),
            execution("resumed", "claude", Some("first"), "/work/one"),
            execution("codex", "codex", Some("thread"), "/work/one"),
            execution("unbound", "claude", None, "/work/one"),
            execution("second", "claude", Some("other"), "/work/two"),
        ];
        assert_eq!(
            claude_sessions(&executions),
            [
                Session {
                    id: "first".into(),
                    workspace: "/work/one".into(),
                },
                Session {
                    id: "other".into(),
                    workspace: "/work/two".into(),
                },
            ]
        );
    }
}
