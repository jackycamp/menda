//! Reply fields that published version 13 clients still require.
//!
//! These adapters do not read configuration or change durable session records.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Serialize, Serializer};

use crate::config::Config;
use crate::core::execution::Execution;
use crate::core::settings::Provider;

#[derive(Serialize)]
struct Agent<'a> {
    command: &'a Path,
    model: Option<&'a str>,
    effort: Option<&'a str>,
    model_configured: bool,
    effort_configured: bool,
}

impl<'a> Agent<'a> {
    fn command(command: &'a Path) -> Self {
        Self {
            command,
            model: None,
            effort: None,
            model_configured: false,
            effort_configured: false,
        }
    }
}

#[derive(Serialize)]
struct ConfigReply<'a> {
    codex: Agent<'a>,
    claude: Agent<'a>,
    default_agent: Provider,
    default_model: Option<&'a str>,
    default_effort: Option<&'a str>,
    review_agent: Provider,
    lead_agent: Provider,
    max_concurrent_agents: u32,
    default_workspace_mode: &'a str,
    worktree_directory: &'a Path,
    default_base_branch: &'a str,
    cleanup: &'a str,
    max_review_iterations: u32,
    max_process_retries: u32,
    step_timeout_seconds: u32,
    unattended_execution: bool,
    resume_sessions: bool,
    mouse_enabled: bool,
    show_activity: bool,
    refresh_interval: u32,
    keybindings: BTreeMap<&'a str, &'a str>,
}

pub(crate) fn config<S: Serializer>(value: &Config, serializer: S) -> Result<S::Ok, S::Error> {
    // Retired settings have inert placeholders. Only the configured commands
    // describe the live application.
    ConfigReply {
        codex: Agent::command(&value.codex.command),
        claude: Agent::command(&value.claude.command),
        default_agent: Provider::Codex,
        default_model: None,
        default_effort: None,
        review_agent: Provider::Codex,
        lead_agent: Provider::Codex,
        max_concurrent_agents: 0,
        default_workspace_mode: "existing",
        worktree_directory: Path::new(""),
        default_base_branch: "auto",
        cleanup: "never",
        max_review_iterations: 0,
        max_process_retries: 0,
        step_timeout_seconds: 0,
        unattended_execution: false,
        resume_sessions: true,
        mouse_enabled: true,
        show_activity: true,
        refresh_interval: 250,
        keybindings: BTreeMap::new(),
    }
    .serialize(serializer)
}

struct ExecutionReply<'a>(&'a Execution);

impl Serialize for ExecutionReply<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut reply = self.0.clone();
        reply.launch_token.get_or_insert_with(|| reply.id.clone());
        reply.fixture.get_or_insert(false);
        reply.cancellation_requested.get_or_insert(false);
        reply.spec.arguments.get_or_insert_default();
        reply.spec.prompt.get_or_insert_default();
        reply.spec.timeout_seconds.get_or_insert_default();
        reply.spec.output_limit.get_or_insert_default();
        reply.spec.artifacts.get_or_insert_default();
        reply.spec.permission.get_or_insert_default();
        reply.serialize(serializer)
    }
}

pub(crate) fn execution<S: Serializer>(
    value: &Execution,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    ExecutionReply(value).serialize(serializer)
}

pub(crate) fn executions<S: Serializer>(
    values: &[Execution],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(values.iter().map(ExecutionReply))
}
