//! Parse the Menda command line and dispatch one command.

mod session;
mod task;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "menda",
    about = "Desktop map and interactive agent sessions for coding workstreams",
    after_help = "Run menda without a command to open the saved desktop map."
)]
struct Cli {
    /// Use an absolute path instead of ~/.menda.
    #[arg(long, value_name = "ABSOLUTE_PATH")]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Send a versioned JSON request from stdin to the running desktop.
    Ipc,
    /// Check the desktop configuration without starting the service.
    Config {
        #[command(subcommand)]
        command: Config,
    },
    /// Report task status, outputs or plan changes from an agent session.
    Task {
        #[command(subcommand)]
        command: task::Command,
    },
    /// Deliver a provider hook from an interactive session.
    Session {
        #[command(subcommand)]
        command: session::Command,
    },
}

#[derive(Subcommand)]
enum Config {
    Validate,
}

pub(super) fn run<I, T>(args: I) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let mut args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    escape_literal_separator(&mut args);
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) => {
            let failure = error.use_stderr();
            let _ = error.print();
            return if failure {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
        }
    };
    let Cli { data_dir, command } = cli;
    let (prefix, result) = match command {
        Some(Command::Task { command }) => (
            "menda task",
            report_command(data_dir, || task::run(command)),
        ),
        Some(Command::Session { command }) => (
            "menda session",
            report_command(data_dir, || session::run(command)),
        ),
        Some(Command::Ipc) => (
            "menda",
            data_directory(data_dir).and_then(crate::ipc::command),
        ),
        Some(Command::Config {
            command: Config::Validate,
        }) => ("menda", data_directory(data_dir).and_then(validate_config)),
        None => ("menda", data_directory(data_dir).and_then(crate::app::run)),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{prefix}: {error:#}");
            ExitCode::FAILURE
        }
    }
}

// The report interface already accepted the literal "--" as a positional
// value. Clap uses it as a separator, so escape it for those existing forms.
fn escape_literal_separator(args: &mut Vec<OsString>) {
    let [_, group, command, rest @ ..] = args.as_slice() else {
        return;
    };
    if group != "task" {
        return;
    }
    let index = match rest {
        [value] if (command == "update" || command == "blocked") && value == "--" => 3,
        [value, _] if command == "step" && value == "--" => 3,
        [kind, value]
            if command == "output"
                && (kind == "branch" || kind == "pr" || kind == "file")
                && value == "--" =>
        {
            4
        }
        [kind, value, _] if command == "output" && kind == "file" && value == "--" => 4,
        _ => return,
    };
    args.insert(index, OsString::from("--"));
}

fn report_command(data_dir: Option<PathBuf>, run: impl FnOnce() -> Result<()>) -> Result<()> {
    ensure!(
        data_dir.is_none(),
        "agent reports use the session socket, not --data-dir"
    );
    run()
}

fn data_directory(path: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = path {
        ensure!(path.is_absolute(), "--data-dir requires an absolute path");
        return Ok(path);
    }
    let home = std::env::var_os("HOME").context("HOME is not set; specify --data-dir")?;
    Ok(PathBuf::from(home).join(".menda"))
}

fn validate_config(root: PathBuf) -> Result<()> {
    let path = root.join("menda.conf");
    let config = if path.exists() {
        crate::config::Config::load(&root)?
    } else {
        crate::config::Config::default()
    };
    if !config.retired.is_empty() {
        let keys = config.retired.iter().cloned().collect::<Vec<_>>();
        eprintln!("Menda ignores retired settings {}.", keys.join(", "));
    }
    println!(
        "{}: valid (codex: {} / claude: {})",
        path.display(),
        config.codex.command.display(),
        config.claude.command.display()
    );
    Ok(())
}
