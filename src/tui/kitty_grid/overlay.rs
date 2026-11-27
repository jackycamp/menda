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

    pub fn open(&self) -> Result<(), &'static str> {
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
        } else {
            Err("Kitty launch failed. Check remote control")
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Menu {
    task: Task,
    error: Option<&'static str>,
}

impl Menu {
    pub fn new(task: Task) -> Self {
        Self { task, error: None }
    }

    pub fn confirm(&mut self, binding: &Result<Option<Binding>, &'static str>) -> bool {
        if self.task == ATLAS_MAIN
            && let Ok(Some(binding)) = binding
        {
            match binding.open() {
                Ok(()) => return true,
                Err(error) => self.error = Some(error),
            }
        }
        false
    }

    pub fn text(self, binding: &Result<Option<Binding>, &'static str>) -> String {
        let status = if self.task != ATLAS_MAIN {
            "No saved session"
        } else {
            self.error.unwrap_or(match binding {
                Ok(Some(_)) => "Enter open",
                Ok(None) => "No saved session",
                Err(error) => error,
            })
        };
        let title = TERRITORIES[self.task.project].titles[self.task.ordinal];
        format!("[Main session] {status}  Esc back  |  {title}")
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
    fn an_unbound_hex_cannot_launch_a_session() {
        let mut menu = Menu::new(ATLAS_MAIN);
        assert!(!menu.confirm(&Ok(None)));
        assert!(menu.text(&Ok(None)).contains("No saved session"));
    }
}
