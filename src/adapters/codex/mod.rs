//! Open-ended Codex runs and exact interactive resume.

mod events;
pub(crate) use events::{Event, Events};

use std::path::{Path, PathBuf};

use crate::config::CodexRunPermissions;
use crate::core::settings::{Agent, Effort};
use crate::ipc::Fault;

pub(crate) fn executable(path: &Path) -> Result<PathBuf, Fault> {
    crate::paths::find_executable(path).ok_or_else(|| {
        Fault::new(
            "provider",
            format!(
                "Could not find {}; install Codex or set its command in menda.conf.",
                path.display()
            ),
        )
    })
}

pub(crate) fn run_arguments(agent: &Agent, permissions: &CodexRunPermissions) -> Vec<String> {
    let mut args = [
        "--no-daemon",
        "exec",
        "--sandbox",
        permissions.sandbox.as_str(),
        "-c",
        &format!("approval_policy={:?}", permissions.approval),
        "--json",
        "--color",
        "never",
    ]
    .map(str::to_owned)
    .to_vec();
    if let Some(network) = permissions.workspace_network() {
        args.extend([
            "-c".into(),
            format!("sandbox_workspace_write.network_access={network}"),
        ]);
    }
    if let Some(model) = &agent.model {
        args.extend(["--model".into(), model.clone()]);
    }
    if let Some(effort) = agent.effort {
        let name = match effort {
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::Xhigh => "xhigh",
            Effort::Max => "max",
        };
        args.extend(["-c".into(), format!("model_reasoning_effort={name:?}")]);
    }
    let instructions = serde_json::Value::String(super::report_instructions(
        crate::core::execution::Kind::Autonomous,
    ));
    args.extend([
        "-c".into(),
        format!("developer_instructions={instructions}"),
    ]);
    args.push("-".into());
    args
}

#[cfg(feature = "desktop")]
pub(crate) fn resume_arguments(session_id: String) -> Vec<String> {
    // The provider handles workspace trust. Resume must not create another session.
    let mut args = ["--no-daemon", "resume"].map(str::to_owned).to_vec();
    args.push(session_id);
    args
}
