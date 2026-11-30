//! Open-ended Codex runs and exact interactive resume.

mod events;
pub(crate) use events::{Event, Events};

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::core::settings::{Agent, Effort};
use crate::ipc::Fault;

pub(crate) fn executable(path: &Path) -> Result<PathBuf, Fault> {
    let is_executable = |path: &Path| {
        path.metadata()
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    };
    let found = if path.is_absolute() {
        is_executable(path).then(|| path.to_owned())
    } else {
        std::env::var_os("PATH").and_then(|dirs| {
            std::env::split_paths(&dirs)
                .filter(|directory| directory.is_absolute())
                .map(|directory| directory.join(path))
                .find(|candidate| is_executable(candidate))
        })
    };
    found.ok_or_else(|| {
        Fault::new(
            "provider",
            format!(
                "Could not find {}; install Codex or set its command in menda.conf.",
                path.display()
            ),
        )
    })
}

pub(crate) fn run_arguments(agent: &Agent) -> Vec<String> {
    let mut args = [
        "--no-daemon",
        "exec",
        "--sandbox",
        "workspace-write",
        "-c",
        "approval_policy=\"never\"",
        "--json",
        "--color",
        "never",
    ]
    .map(str::to_owned)
    .to_vec();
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
    let instructions = serde_json::Value::String(report_instructions());
    args.extend([
        "-c".into(),
        format!("developer_instructions={instructions}"),
    ]);
    args.push("-".into());
    args
}

fn report_instructions() -> String {
    let menda = std::env::current_exe()
        .ok()
        .and_then(|path| executable(&path.with_file_name("menda")).ok())
        .and_then(|path| path.into_os_string().into_string().ok())
        .map_or_else(
            || "menda".into(),
            |path| format!("'{}'", path.replace('\'', "'\\''")),
        );
    format!(
        "Report meaningful task outcomes with `{menda} task update MESSAGE`. If you cannot proceed, use `{menda} task blocked MESSAGE` with the reason or question. Quote the message as one argument. Do not report routine progress."
    )
}

#[cfg(feature = "desktop")]
pub(crate) fn resume_arguments(session_id: String) -> Vec<String> {
    // The provider handles workspace trust. Resume must not create another session.
    let mut args = ["--no-daemon", "resume"].map(str::to_owned).to_vec();
    args.push(session_id);
    args
}
