//! Open saved sessions in separate Kitty windows.
use super::focus::Task;
use super::scene::TERRITORIES;
use std::env;
use std::ffi::{OsStr, OsString};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use uuid::Uuid;

// Demo tasks are fictional. Only PLAN ROUTE can be bound to an existing session.
const ATLAS_MAIN: Task = Task {
    project: 0,
    ordinal: 0,
};

pub(super) struct Binding {
    id: Uuid,
    workspace: PathBuf,
    read_only: bool,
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
                Ok(Some(Self {
                    id,
                    workspace,
                    read_only: false,
                }))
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
            "--type=os-window",
            "--os-window-title=Menda main session",
        ])
        .arg(format!("--match=window_id:{window}"))
        .arg(format!("--source-window=id:{window}"))
        .arg("--var")
        .arg(format!("menda_session={}", self.id))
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
        if self.read_only {
            cmd.args([
                "--no-daemon",
                "--sandbox",
                "read-only",
                "--ask-for-approval",
                "never",
            ]);
            for feature in crate::adapters::codex::interactive::DISABLED_FEATURES {
                cmd.args(["--disable", feature]);
            }
        }
        cmd
    }

    fn open(&self, map_cells: [u16; 2]) -> Result<(), &'static str> {
        let window = window_id()?;
        // The tag lets a new Menda frontend find an existing window in this Kitty instance.
        let target = format!("var:menda_session={}", self.id);
        let focused = remote(&["focus-window", "--match", &target])?;
        if focused.status.success() {
            return Ok(());
        }
        if !String::from_utf8_lossy(&focused.stderr).contains("No matching windows") {
            return Err(remote_error(
                &focused,
                "Kitty could not look up the session window",
            ));
        }
        let path = env::var_os("PATH").ok_or("Codex is not on PATH")?;
        let codex = env::split_paths(&path)
            .map(|dir| dir.join("codex"))
            .find(|path| path.is_absolute() && path.is_file())
            .ok_or("Codex is not on PATH")?;
        let output = self
            .command(window, &codex, &path, env::var_os("CODEX_HOME").as_deref())
            .output()
            .map_err(|_| "Could not run kitten")?;
        if !output.status.success() {
            return Err(remote_error(&output, "Kitty launch failed"));
        }
        let child: NonZeroU32 = String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse()
            .ok()
            .filter(|&id| id != window)
            .ok_or("Session opened, but Kitty did not return its window ID")?;
        let target = format!("id:{child}");
        let [cols, rows] = window_size(map_cells);
        let resized = remote(&[
            "resize-os-window",
            "--match",
            &target,
            "--unit=cells",
            &format!("--width={cols}"),
            &format!("--height={rows}"),
        ])?;
        if !resized.status.success() {
            return Err("Session opened, but Kitty could not resize its window");
        }
        Ok(())
    }
}

fn window_id() -> Result<NonZeroU32, &'static str> {
    env::var("KITTY_WINDOW_ID")
        .ok()
        .and_then(|id| id.parse().ok())
        .ok_or("No Kitty window")
}

/// Check the same remote-control transport used to open the session window.
pub(in crate::tui) fn check_remote_control() -> Result<(), &'static str> {
    let target = format!("id:{}", window_id()?);
    let output = Command::new("kitten")
        .args(["@", "ls", "--match", &target])
        .stdout(Stdio::null())
        .output()
        .map_err(|_| "Could not run kitten")?;
    if output.status.success() {
        Ok(())
    } else {
        Err(remote_error(
            &output,
            "Could not reach Kitty remote control",
        ))
    }
}

pub(in crate::tui) fn open_saved(
    id: &str,
    workspace: PathBuf,
    map_cells: [u16; 2],
) -> Result<(), &'static str> {
    let id = Uuid::parse_str(id).map_err(|_| "Invalid saved Codex session ID")?;
    Binding {
        id,
        workspace,
        read_only: true,
    }
    .open(map_cells)
}

fn remote_error(output: &Output, fallback: &'static str) -> &'static str {
    if String::from_utf8_lossy(&output.stderr).contains("Remote control is disabled") {
        "Kitty remote control is disabled. Relaunch with a private Kitty socket."
    } else {
        fallback
    }
}

fn window_size([cols, rows]: [u16; 2]) -> [u16; 2] {
    let size = |extent: u16, min, max| (extent - extent / 4).clamp(min, max).min(extent);
    [size(cols, 40, 90), size(rows, 14, 26)]
}

fn remote(args: &[&str]) -> Result<Output, &'static str> {
    Command::new("kitten")
        .arg("@")
        .args(args)
        .output()
        .map_err(|_| "Could not run kitten")
}

pub(super) fn open(
    task: Option<Task>,
    binding: &Result<Option<Binding>, &'static str>,
    map_cells: [u16; 2],
) -> Result<(), String> {
    let task = task.ok_or("No task under the crosshair")?;
    let title = TERRITORIES[task.project].titles[task.ordinal];
    if task != ATLAS_MAIN {
        return Err(format!(
            "{title}: only PLAN ROUTE can link to a demo session"
        ));
    }
    match binding {
        Ok(Some(binding)) => binding.open(map_cells).map_err(str::to_owned),
        Ok(None) => Err(format!("{title}: launch Menda with a saved session")),
        Err(error) => Err((*error).to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn separate_window_uses_the_exact_workspace_and_session() {
        let id = Uuid::parse_str("01900000-0000-7000-8000-000000000002").unwrap();
        let binding = Binding {
            id,
            workspace: "/tmp/work space".into(),
            read_only: false,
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
        assert!(args.contains(&OsStr::new("--type=os-window")));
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
            open(None, &Ok(None), [100, 32]).unwrap_err(),
            "No task under the crosshair"
        );
        let other = Task {
            project: 0,
            ordinal: 1,
        };
        assert!(
            open(Some(other), &Ok(None), [100, 32])
                .unwrap_err()
                .starts_with("BUILD INDEX:")
        );
        assert!(
            open(Some(ATLAS_MAIN), &Ok(None), [100, 32])
                .unwrap_err()
                .starts_with("PLAN ROUTE: launch")
        );
    }

    #[test]
    fn floating_window_is_smaller_than_an_ordinary_or_wide_map() {
        assert_eq!(window_size([100, 32]), [75, 24]);
        assert_eq!(window_size([234, 66]), [90, 26]);
        assert_eq!(window_size([30, 12]), [30, 12]);
    }
}
