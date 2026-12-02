//! Report an interactive provider signal to its owning daemon.
use crate::core::execution::Attention;
use crate::core::task_report::{EXECUTION_ID_ENV, SOCKET_ENV};
use crate::ipc::{Operation, client};
use anyhow::{Context, Result, bail, ensure};
use std::io::Read;
use std::path::Path;

pub(crate) fn run(args: &[String]) -> Result<()> {
    let observed_at = crate::core::execution::attention_time();
    let [event, state, extra @ ..] = args else {
        bail!("usage: menda session event working|waiting|idle")
    };
    ensure!(event == "event", "expected session event");
    let mut state = Some(match state.as_str() {
        "working" => Attention::Working,
        "waiting" => Attention::Waiting,
        "idle" => Attention::Idle,
        _ => bail!("expected working, waiting, or idle"),
    });
    let mut provider_session_id = None;
    match extra {
        [] => {}
        [flag] if flag == "--bind-session" => {
            state = None;
            let mut bytes = Vec::new();
            std::io::stdin()
                .lock()
                .take(65537)
                .read_to_end(&mut bytes)?;
            ensure!(bytes.len() <= 65536, "hook payload is too large");
            let payload: serde_json::Value = serde_json::from_slice(&bytes)?;
            provider_session_id = Some(
                payload["session_id"]
                    .as_str()
                    .context("hook omitted session_id")?
                    .into(),
            );
        }
        // Codex appends a JSON argument to its notify command.
        [payload] if state == Some(Attention::Idle) => {
            let event: serde_json::Value = serde_json::from_str(payload)?;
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
        _ => bail!("unexpected session event arguments"),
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
    ensure!(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(client::send_agent_operation(Path::new(&socket), operation))?,
        "Menda daemon is unavailable"
    );
    Ok(())
}
