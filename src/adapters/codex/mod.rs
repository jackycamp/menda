//! Codex CLI 0.166.0 commands with explicit policy, exact sessions, and strict results.
mod events;
pub(crate) mod interactive;
mod schema;
use crate::core::execution::Execution;
use crate::core::provider::{Contract, NativeResult, Policy, ResultContract, Session};
use crate::core::settings::Agent;
use crate::core::workflow::Step;
use crate::core::workspace::Identity;
use std::path::Path;

pub(crate) fn capability(agent: &Agent, directory: &Path) -> Result<String, String> {
    reject_project_config(directory)?;
    let bytes = crate::git_command::native(directory, &agent.command, &["--version"])
        .map_err(|e| format!("Codex capability check failed: {}", e.message))?;
    let version = String::from_utf8(bytes)
        .map_err(|_| "Codex version is not UTF-8")?
        .trim()
        .to_owned();
    if version != "codex-cli 0.166.0" {
        return Err(format!(
            "Unsupported Codex CLI {version:?}; this adapter requires tested codex-cli 0.166.0"
        ));
    }
    Ok(version)
}
fn reject_project_config(directory: &Path) -> Result<(), String> {
    let root = crate::git_command::text(directory, &["rev-parse", "--show-toplevel"])
        .map_err(|e| e.message)?;
    let root = Path::new(&root).canonicalize().map_err(|e| e.to_string())?;
    let directory = directory.canonicalize().map_err(|e| e.to_string())?;
    if !directory.starts_with(&root) {
        return Err("Codex cwd is outside the project root".into());
    }
    for layer in directory.ancestors() {
        let config = layer.join(".codex/config.toml");
        match std::fs::symlink_metadata(&config) {
            Ok(_) => {
                return Err(format!(
                    "Project Codex configuration is unsupported for supervised execution: {}. Remove this project layer or use a project without it; no permissions were broadened",
                    config.display()
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "Cannot inspect project Codex configuration: {error}"
                ));
            }
        }
        if layer == root {
            break;
        }
    }
    Ok(())
}
pub(crate) fn contract(
    task: &str,
    step: Step,
    agent: Agent,
    directory: &Identity,
    version: String,
    resume: Option<&Session>,
) -> Result<Contract, String> {
    let policy = Policy::for_step(step);
    if let Some(session) = resume {
        let compatible_role = session.step == step
            || matches!(
                (session.step, step),
                (Step::Plan, Step::Assess) | (Step::Assess, Step::Plan)
            );
        if step == Step::Review
            || !compatible_role
            || session.task != task
            || session.agent != agent
            || session.directory != *directory
            || session.policy != policy
            || uuid::Uuid::parse_str(&session.id).is_err()
        {
            return Err("Requested Codex session is incompatible with this task, role, model, cwd or sandbox; no fallback session was created".into());
        }
    }
    Ok(Contract {
        step,
        agent,
        cli_version: version,
        policy,
        requested_session: resume.map(|s| s.id.clone()),
        source_fingerprint: None,
    })
}
pub(crate) fn arguments(contract: &Contract, directory: &Path, artifacts: &Path) -> Vec<String> {
    let mut args = vec![
        "--no-daemon".into(),
        "exec".into(),
        "--ignore-user-config".into(),
    ];
    for feature in ["hooks", "apps", "plugins", "multi_agent"] {
        args.extend(["--disable".into(), feature.into()]);
    }
    args.extend([
        "-c".into(),
        "approval_policy=\"never\"".into(),
        "--sandbox".into(),
        contract.policy.name().into(),
        "-C".into(),
        directory.to_string_lossy().into_owned(),
        "--json".into(),
        "--output-schema".into(),
        artifacts
            .join("result-schema.json")
            .to_string_lossy()
            .into_owned(),
    ]);
    if let Some(model) = &contract.agent.model {
        args.extend(["--model".into(), model.clone()]);
    }
    if let Some(effort) = contract.agent.effort {
        let value = serde_json::to_value(effort).expect("effort enum");
        args.extend(["-c".into(), format!("model_reasoning_effort={value}")]);
    }
    if let Some(id) = &contract.requested_session {
        args.extend(["resume".into(), id.clone()]);
    }
    args.extend([
        "-o".into(),
        artifacts
            .join("native-result.json")
            .to_string_lossy()
            .into_owned(),
        "-".into(),
    ]);
    args
}
pub(crate) fn prepare(execution: &Execution) -> Result<(), String> {
    let ResultContract::Codex(contract) = &execution.contract else {
        return Ok(());
    };
    let mut file =
        crate::runner::artifacts::create(&execution.spec.artifacts.join("result-schema.json"))?;
    serde_json::to_writer(&mut file, &schema::for_step(contract.step))
        .map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())
}
pub(crate) fn validate(execution: &Execution, contract: &Contract) -> Result<NativeResult, String> {
    events::validate(&execution.spec.artifacts, contract)
}
pub(crate) fn retained(execution: &Execution) -> Result<NativeResult, String> {
    serde_json::from_slice(&events::read(
        &execution.spec.artifacts.join("validated-result.json"),
        256 * 1024,
    )?)
    .map_err(|e| format!("Retained native result is invalid: {e}"))
}
/// Select command records only; native agent messages and conversation prompts stay private.
pub(crate) fn verification_evidence(
    execution: &Execution,
) -> Result<Vec<crate::core::provider::CommandEvidence>, String> {
    let bytes = events::read(
        &execution.spec.artifacts.join("stdout.log"),
        8 * 1024 * 1024,
    )?;
    let mut evidence = Vec::new();
    for line in bytes.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
        if line.len() > 256 * 1024 {
            return Err("Native command evidence event exceeded its bound".into());
        }
        let event: serde_json::Value = serde_json::from_slice(line).map_err(|e| e.to_string())?;
        if event["type"] == "item.completed" && event["item"]["type"] == "command_execution" {
            let item = &event["item"];
            let output = item["aggregated_output"].as_str().unwrap_or("");
            evidence.push(crate::core::provider::CommandEvidence {
                execution_id: execution.id.clone(),
                command: item["command"]
                    .as_str()
                    .unwrap_or("Command not reported")
                    .chars()
                    .take(1024)
                    .collect(),
                exit_code: item["exit_code"]
                    .as_i64()
                    .and_then(|code| i32::try_from(code).ok()),
                output: output.chars().take(1024).collect(),
                output_truncated: output.chars().count() > 1024,
            });
            if evidence.len() > 4 {
                evidence.remove(0);
            }
        }
    }
    Ok(evidence)
}

#[cfg(test)]
mod tests;
