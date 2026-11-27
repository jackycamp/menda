//! An opt-in native session binding for the Atlas prototype.
use super::focus::Task;
use super::scene::TERRITORIES;
use std::env;
use std::ffi::{OsStr, OsString};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::Command;
use uuid::Uuid;

// Demo tasks are fictional. Only PLAN ROUTE can be bound to an existing session.
const ATLAS_MAIN: Task = Task {
    project: 0,
    ordinal: 0,
};

pub(super) struct Binding {
    id: Uuid,
    workspace: PathBuf,
}

impl Binding {
    pub fn from_env() -> Result<Option<Self>, &'static str> {
        let id = env::var_os("MENDA_DEMO_SESSION_ID");
        let workspace = env::var_os("MENDA_DEMO_SESSION_CWD");
        match (id, workspace) {
            (None, None) => Ok(None),
            (Some(id), Some(workspace)) => {
                let id = id
                    .to_str()
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .ok_or("Invalid session UUID")?;
                let workspace = PathBuf::from(workspace);
                if !workspace.is_absolute() || !workspace.is_dir() {
                    return Err("Session workspace must be an existing absolute path");
                }
                Ok(Some(Self { id, workspace }))
            }
            _ => Err("Set both demo session variables"),
        }
    }

    fn command(
        &self,
        window: NonZeroU32,
        codex: &Path,
        path: &OsStr,
        codex_home: Option<&OsStr>,
    ) -> Command {
        let mut cmd = Command::new("kitten");
        cmd.args([
            "@",
            "launch",
            "--type=overlay",
            "--title=Menda main session",
        ])
        .arg(format!("--match=window_id:{window}"))
        .arg(format!("--source-window=id:{window}"))
        .arg("--cwd")
        .arg(&self.workspace);
        for (name, value) in [("PATH", Some(path)), ("CODEX_HOME", codex_home)] {
            if let Some(value) = value {
                let mut setting = OsString::from(format!("{name}="));
                setting.push(value);
                cmd.arg("--env").arg(setting);
            }
        }
        cmd.arg("--")
            .arg(codex)
            .arg("resume")
            .arg(self.id.to_string());
        cmd
    }

    fn open(&self) -> Result<(), &'static str> {
        let window = env::var("KITTY_WINDOW_ID")
            .ok()
            .and_then(|id| id.parse().ok())
            .ok_or("No Kitty window")?;
        let path = env::var_os("PATH").ok_or("Codex is not on PATH")?;
        let codex = env::split_paths(&path)
            .map(|dir| dir.join("codex"))
            .find(|path| path.is_absolute() && path.is_file())
            .ok_or("Codex is not on PATH")?;
        let output = self
            .command(window, &codex, &path, env::var_os("CODEX_HOME").as_deref())
            .output()
            .map_err(|_| "Could not run kitten")?;
        if output.status.success() {
            Ok(())
        } else if String::from_utf8_lossy(&output.stderr).contains("Remote control is disabled") {
            Err("Kitty remote control is disabled")
        } else {
            Err("Kitty launch failed. Check remote control")
        }
    }
}

pub(super) fn open(
    task: Option<Task>,
    binding: &Result<Option<Binding>, &'static str>,
) -> Result<(), String> {
    let task = task.ok_or("No task under the crosshair")?;
    let title = TERRITORIES[task.project].titles[task.ordinal];
    if task != ATLAS_MAIN {
        return Err(format!(
            "{title}: only PLAN ROUTE can link to a demo session"
        ));
    }
    match binding {
        Ok(Some(binding)) => binding.open().map_err(str::to_owned),
        Ok(None) => Err(format!("{title}: launch Menda with a saved session")),
        Err(error) => Err((*error).to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn overlay_targets_the_exact_window_workspace_and_session() {
        let id = Uuid::parse_str("01900000-0000-7000-8000-000000000002").unwrap();
        let binding = Binding {
            id,
            workspace: "/tmp/work space".into(),
        };
        let cmd = binding.command(
            7.try_into().unwrap(),
            Path::new("/tools/codex"),
            OsStr::new("/tools:/bin"),
            Some(OsStr::new("/store with spaces")),
        );
        assert_eq!(cmd.get_program(), "kitten");
        let args: Vec<_> = cmd.get_args().collect();
        assert!(args.contains(&OsStr::new("--match=window_id:7")));
        assert!(args.contains(&OsStr::new("--type=overlay")));
        assert!(args.contains(&OsStr::new("PATH=/tools:/bin")));
        assert!(args.contains(&OsStr::new("CODEX_HOME=/store with spaces")));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--cwd", "/tmp/work space"])
        );
        assert_eq!(
            &args[args.len() - 4..],
            [
                "--",
                "/tools/codex",
                "resume",
                "01900000-0000-7000-8000-000000000002"
            ]
        );
    }

    #[test]
    fn errors_distinguish_empty_unlinked_and_unconfigured_hexes() {
        assert_eq!(
            open(None, &Ok(None)).unwrap_err(),
            "No task under the crosshair"
        );
        let other = Task {
            project: 0,
            ordinal: 1,
        };
        assert!(
            open(Some(other), &Ok(None))
                .unwrap_err()
                .starts_with("BUILD INDEX:")
        );
        assert!(
            open(Some(ATLAS_MAIN), &Ok(None))
                .unwrap_err()
                .starts_with("PLAN ROUTE: launch")
        );
    }
}
