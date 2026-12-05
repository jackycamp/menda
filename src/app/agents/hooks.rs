//! Launch-scoped hooks. A Claude settings file lives as long as its terminal.
use crate::core::settings::Provider;
use crate::paths::AppPaths;
use anyhow::{Context, Result};
use serde_json::json;
use std::io::Write;

pub(crate) fn configure(
    provider: Provider,
    args: &mut Vec<String>,
    paths: &AppPaths,
) -> Result<Option<tempfile::NamedTempFile>> {
    let executable = std::env::current_exe()?.with_file_name("menda");
    let exe = executable
        .to_str()
        .context("Menda executable path is not UTF-8.")?;
    let quoted = format!("'{}'", exe.replace('\'', "'\"'\"'"));
    let command = |state: &str| format!("{quoted} session event {state}");
    match provider {
        Provider::Codex => {
            args.extend([
                "-c".into(),
                format!("notify={}", json!([exe, "session", "event", "idle"])),
            ]);
            for (event, state) in [
                ("PermissionRequest", "waiting"),
                ("SessionStart", "idle --bind-session"),
            ] {
                let command = json!(command(state));
                args.extend([
                    "-c".into(),
                    format!("hooks.{event}=[{{hooks=[{{type=\"command\",command={command}}}]}}]"),
                ]);
            }
            Ok(None)
        }
        Provider::Claude => {
            let hook =
                |state: &str| json!([{"hooks":[{"type":"command","command":command(state)}]}]);
            let settings = json!({"hooks":{
                "Notification":[{"matcher":"permission_prompt|idle_prompt","hooks":[{"type":"command","command":command("waiting")}]}],
                "Stop":hook("idle"),"UserPromptSubmit":hook("working")
            }});
            let mut file = tempfile::NamedTempFile::new_in(paths.root.join("run"))?;
            serde_json::to_writer(file.as_file_mut(), &settings)?;
            file.flush()?;
            args.extend([
                "--settings".into(),
                file.path()
                    .to_str()
                    .context("Settings path is not UTF-8.")?
                    .into(),
            ]);
            Ok(Some(file))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_hooks_only_use_the_launch_context() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::prepare(&dir.path().join("data")).unwrap();
        let mut args = Vec::new();
        assert!(
            configure(Provider::Codex, &mut args, &paths)
                .unwrap()
                .is_none()
        );
        assert!(args.iter().any(
            |arg| arg.starts_with("hooks.PermissionRequest=") && arg.contains("event waiting")
        ));
        assert!(
            args.iter()
                .any(|arg| arg.starts_with("notify=") && arg.contains("idle"))
        );
        assert!(args.iter().any(|arg| {
            arg.starts_with("hooks.SessionStart=")
                && arg.contains("session event idle --bind-session")
        }));
        let mut args = Vec::new();
        let file = configure(Provider::Claude, &mut args, &paths)
            .unwrap()
            .unwrap();
        assert_eq!(args, ["--settings", file.path().to_str().unwrap()]);
        let settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(file.path()).unwrap()).unwrap();
        for (event, state) in [
            ("Stop", "idle"),
            ("Notification", "waiting"),
            ("UserPromptSubmit", "working"),
        ] {
            assert!(
                settings["hooks"][event][0]["hooks"][0]["command"]
                    .as_str()
                    .unwrap()
                    .ends_with(&format!("session event {state}"))
            );
        }
    }
}
