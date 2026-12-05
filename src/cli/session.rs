//! Report an interactive provider signal to the Menda desktop.
use crate::core::execution::Attention;
use crate::core::task_report::{EXECUTION_ID_ENV, SOCKET_ENV};
use crate::ipc::{Operation, client};
use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use std::io::Read;
use std::path::Path;

/// Bounds the provider hook JSON read from stdin.
const MAX_HOOK_PAYLOAD: u64 = 64 * 1024;

#[derive(Subcommand)]
pub(super) enum Command {
    /// Report a provider attention event.
    Event {
        #[arg(value_parser = parse_state)]
        state: Attention,
        /// Bind the provider session using the hook payload on stdin.
        #[arg(long, conflicts_with = "payload")]
        bind_session: bool,
        /// Optional completion event appended by Codex.
        payload: Option<String>,
    },
}

pub(super) fn run(
    Command::Event {
        state,
        bind_session,
        payload,
    }: Command,
) -> Result<()> {
    let observed_at = crate::core::execution::attention_time();
    let mut state = Some(state);
    let mut provider_session_id = None;
    if bind_session {
        state = None;
        let mut bytes = Vec::new();
        std::io::stdin()
            .lock()
            .take(MAX_HOOK_PAYLOAD + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_HOOK_PAYLOAD,
            "hook payload is too large"
        );
        let payload: serde_json::Value = serde_json::from_slice(&bytes)?;
        provider_session_id = Some(
            payload["session_id"]
                .as_str()
                .context("hook omitted session_id")?
                .into(),
        );
    } else if let Some(payload) = payload {
        // Codex appends a JSON argument to its notify command.
        ensure!(
            state == Some(Attention::Idle),
            "unexpected session event arguments"
        );
        let event: serde_json::Value = serde_json::from_str(&payload)?;
        if event["type"] != "agent-turn-complete" {
            return Ok(());
        }
        provider_session_id = Some(
            event["thread-id"]
                .as_str()
                .context("completion omitted thread-id")?
                .into(),
        );
    }
    let execution_id =
        std::env::var(EXECUTION_ID_ENV).context("run this command inside a Menda terminal")?;
    let socket = std::env::var_os(SOCKET_ENV).context("missing Menda socket")?;
    let operation = Operation::SessionEvent {
        observed_at: Some(observed_at),
        execution_id,
        state,
        provider_session_id,
    };
    client::send_from_session(Path::new(&socket), operation)
}

fn parse_state(value: &str) -> Result<Attention, String> {
    match value {
        "working" => Ok(Attention::Working),
        "waiting" => Ok(Attention::Waiting),
        "idle" => Ok(Attention::Idle),
        _ => Err("expected working, waiting, or idle".into()),
    }
}
