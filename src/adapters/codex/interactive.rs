//! Create a persisted Codex conversation without asking the model to run a turn.
use std::{path::Path, process::Stdio, time::Duration};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout, Command},
    time::timeout,
};
use uuid::Uuid;

pub(crate) const DISABLED_FEATURES: [&str; 4] = ["hooks", "apps", "plugins", "multi_agent"];

pub(crate) async fn create(workspace: &Path, context: &str) -> Result<String> {
    timeout(Duration::from_secs(12), create_inner(workspace, context))
        .await
        .context("Codex did not create a saved session in time")?
}

async fn create_inner(workspace: &Path, context: &str) -> Result<String> {
    let mut command = Command::new("codex");
    command.args(["app-server", "--listen", "stdio://"]);
    for feature in DISABLED_FEATURES {
        command.args(["--disable", feature]);
    }
    let mut child = command
        .current_dir(workspace)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("could not start the local Codex app server")?;
    let mut input = child.stdin.take().context("missing Codex input")?;
    let mut output = BufReader::new(child.stdout.take().context("missing Codex output")?);
    let call = |id, method, params| json!({"id":id,"method":method,"params":params});
    send(
        &mut input,
        &call(
            1,
            "initialize",
            json!({"clientInfo":{"name":"menda","version":env!("CARGO_PKG_VERSION")}}),
        ),
    )
    .await?;
    receive(&mut output, 1).await?;
    send(&mut input, &json!({"method":"initialized"})).await?;
    send(
        &mut input,
        &call(
            2,
            "thread/start",
            json!({
                "cwd":workspace, "approvalPolicy":"never", "sandbox":"read-only", "ephemeral":false
            }),
        ),
    )
    .await?;
    let started = receive(&mut output, 2).await?;
    let id = started
        .pointer("/thread/id")
        .and_then(Value::as_str)
        .context("Codex did not return a session ID")?;
    let id = Uuid::parse_str(id)
        .context("Codex returned an invalid session ID")?
        .to_string();
    // Start alone does not flush a rollout. Injecting the task context persists
    // the thread without starting a model turn or running tools.
    send(
        &mut input,
        &call(
            3,
            "thread/inject_items",
            json!({"threadId":id,"items":[
                {"type":"message","role":"user","content":[{"type":"input_text","text":context}]}
            ]}),
        ),
    )
    .await?;
    receive(&mut output, 3).await?;
    drop(input);
    ensure!(
        child.wait().await?.success(),
        "Codex did not finish saving the session"
    );
    Ok(id)
}

async fn send(input: &mut ChildStdin, value: &Value) -> Result<()> {
    input.write_all(&serde_json::to_vec(value)?).await?;
    input.write_all(b"\n").await?;
    Ok(())
}

async fn receive(output: &mut BufReader<ChildStdout>, id: u64) -> Result<Value> {
    loop {
        let frame = crate::ipc::read_frame(output, crate::ipc::protocol::MAX_RESPONSE)
            .await?
            .context("Codex closed its response stream")?;
        let mut response: Value = serde_json::from_slice(&frame)?;
        if response["id"].as_u64() != Some(id) {
            continue;
        }
        ensure!(
            response.get("result").is_some(),
            "Codex rejected session setup: {}",
            response["error"]["message"]
                .as_str()
                .unwrap_or("unknown error")
        );
        return Ok(response["result"].take());
    }
}
