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
    pub(crate) unpriced_models: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Session {
    pub(crate) id: String,
    pub(crate) workspace: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Sessions {
    pub(crate) claude: Vec<Session>,
    pub(crate) codex: bool,
}

impl Sessions {
    pub(crate) fn of(executions: &[Execution]) -> Self {
        let mut sessions = Self::default();
        for lead in executions
            .iter()
            .filter_map(|execution| execution.provider_session.as_ref())
        {
            match (lead.provider, &lead.session_id) {
                (Provider::Codex, _) => sessions.codex = true,
                (Provider::Claude, Some(id))
                    if !sessions.claude.iter().any(|known| &known.id == id) =>
                {
                    sessions.claude.push(Session {
                        id: id.clone(),
                        workspace: lead.workspace.path.clone(),
                    });
                }
                (Provider::Claude, _) => {}
            }
        }
        sessions
    }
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
    fn a_resumed_claude_session_counts_once_and_codex_sessions_only_show_that_they_exist() {
        let executions = [
            execution("first", "claude", Some("first"), "/work/one"),
            execution("resumed", "claude", Some("first"), "/work/one"),
            execution("codex", "codex", None, "/work/one"),
            execution("unbound", "claude", None, "/work/one"),
            execution("second", "claude", Some("other"), "/work/two"),
        ];
        assert_eq!(
            Sessions::of(&executions),
            Sessions {
                claude: vec![
                    Session {
                        id: "first".into(),
                        workspace: "/work/one".into(),
                    },
                    Session {
                        id: "other".into(),
                        workspace: "/work/two".into(),
                    },
                ],
                codex: true,
            }
        );
        assert!(!Sessions::of(&executions[..2]).codex);
    }

    #[test]
    fn tokens_used_leave_out_cache_reads() {
        let tokens = Tokens {
            input: 1,
            cache_write: 20,
            cache_read: 300,
            output: 4_000,
        };
        assert_eq!(tokens.used(), 4_021);
    }
}
