//! Open-ended Codex runs and exact interactive resume.

mod activity;
mod events;
pub(crate) use activity::Activity;
pub(crate) use events::{Event, Events};

use std::path::{Path, PathBuf};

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
        "Report meaningful task outcomes with `{menda} task update MESSAGE`. \
         If you cannot proceed, use `{menda} task blocked MESSAGE` with the reason or question. \
         Quote the message as one argument. Do not report routine progress. \
         Report outputs with `{menda} task output branch NAME`, \
         `{menda} task output pr URL`, or `{menda} task output file PATH [LINE]`. \
         Report only known PR links. Quote a path as one argument. \
         If you make or revise a plan, send the full JSON plan on stdin to `{menda} task set-workflow`. \
         Example: {{\"steps\":[{{\"id\":\"inspect\",\"name\":\"Inspect the patch\"}},\
         {{\"id\":\"verify\",\"name\":\"Verify the fix\",\"depends_on\":[\"inspect\"]}}]}}. \
         Keep the same ID for a step when its name or dependencies change. \
         Plans are optional. Menda records them and does not schedule steps."
    )
}

#[cfg(feature = "desktop")]
pub(crate) fn resume_arguments(session_id: String) -> Vec<String> {
    // The provider handles workspace trust. Resume must not create another session.
    let mut args = ["--no-daemon", "resume"].map(str::to_owned).to_vec();
    args.push(session_id);
    args
}
