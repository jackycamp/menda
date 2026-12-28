//! All cli commands: clap types and handlers. Purely handlers. They call functions defined
//! elsewhere (ipc client, ui, daemon, config).

use std::ffi::OsString;
use std::io::{Read, Write};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail, ensure};
use clap::{CommandFactory, Parser, Subcommand, error::ErrorKind};

use crate::core::exec::Attention;
use crate::core::task::output::{FileOutput, Output};
use crate::core::task::plan::{Plan, StepState};
use crate::core::task::report::{
    EXECUTION_ID_ENV, MAX_RECORD_BYTES, Report, SOCKET_ENV, Status, StepReport, WorkflowReport,
};
use crate::ipc::{Operation, client};

const MAX_HOOK_PAYLOAD: u64 = 64 * 1024;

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
    /// Create tasks, or report task status, outputs or plan changes, from an agent session.
    Task {
        #[command(subcommand)]
        command: TaskCommand,
    },
    /// Deliver a provider hook from an interactive session.
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },
}

#[derive(Subcommand)]
enum Config {
    Validate,
}

/// Runs the desktop, or the command that `args` names.
///
/// The first item of `args` is the program name, as in [`std::env::args_os`].
pub fn run<I, T>(args: I) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let mut args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    let cli = match preserve_literal_separator(&mut args).and_then(|()| Cli::try_parse_from(args)) {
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
            report_command(data_dir, || task_command(command)),
        ),
        Some(Command::Session { command }) => (
            "menda session",
            report_command(data_dir, || send_session_event(command)),
        ),
        Some(Command::Ipc) => (
            "menda",
            data_directory(data_dir).and_then(crate::ipc::command),
        ),
        Some(Command::Config {
            command: Config::Validate,
        }) => ("menda", data_directory(data_dir).and_then(validate_config)),
        None => ("menda", data_directory(data_dir).and_then(crate::ui::run)),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{prefix}: {error:#}");
            ExitCode::FAILURE
        }
    }
}

// Clap normally treats a bare "--" as a separator. Our report commands accept
// it as a literal in specific positions and no command accepts a separator.
fn preserve_literal_separator(args: &mut Vec<OsString>) -> Result<(), clap::Error> {
    let Some(index) = args
        .iter()
        .enumerate()
        .skip(1)
        .find_map(|(index, arg)| (arg == "--").then_some(index))
    else {
        return Ok(());
    };
    if literal_separator(args, index) && !args[index + 1..].iter().any(|arg| arg == "--") {
        args.insert(index, OsString::from("--"));
        return Ok(());
    }
    Err(Cli::command().error(ErrorKind::UnknownArgument, "unexpected argument '--'"))
}

fn literal_separator(args: &[OsString], index: usize) -> bool {
    let [_, group, command, rest @ ..] = args else {
        return false;
    };
    if group != "task" {
        return false;
    }
    match rest {
        [_] if command == "update" || command == "blocked" => index == 3,
        [_, _] if command == "step" => index == 3,
        [kind, _]
            if command == "output" && (kind == "branch" || kind == "pr" || kind == "file") =>
        {
            index == 4
        }
        [kind, _, _] if command == "output" && kind == "file" => index == 4,
        _ => false,
    }
}

fn report_command(data_dir: Option<PathBuf>, run: impl FnOnce() -> Result<()>) -> Result<()> {
    ensure!(
        data_dir.is_none(),
        "agent session commands use the session socket, not --data-dir"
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
        let keys = config
            .retired
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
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

#[derive(Subcommand)]
enum TaskCommand {
    /// Create a task in the current task's project and print its ID.
    Create {
        #[arg(allow_hyphen_values = true)]
        title: String,
        /// Instructions that Menda sends as the first prompt when the user starts the task.
        #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
        instructions: Option<String>,
    },
    /// Report an update for the current task.
    #[command(disable_help_flag = true)]
    Update {
        #[arg(allow_hyphen_values = true)]
        message: String,
    },
    /// Report why work on the current task cannot proceed.
    #[command(disable_help_flag = true)]
    Blocked {
        #[arg(allow_hyphen_values = true)]
        message: String,
    },
    /// Report a branch, pull request or file.
    Output {
        #[command(subcommand)]
        output: OutputCommand,
    },
    /// Read one plan document from stdin.
    SetWorkflow,
    /// Report the state of a plan step.
    #[command(disable_help_flag = true)]
    Step {
        #[arg(allow_hyphen_values = true)]
        id: String,
        #[arg(value_parser = parse_step_state)]
        state: StepState,
    },
}

#[derive(Subcommand)]
enum OutputCommand {
    #[command(disable_help_flag = true)]
    Branch {
        #[arg(allow_hyphen_values = true)]
        name: String,
    },
    #[command(disable_help_flag = true)]
    Pr {
        #[arg(allow_hyphen_values = true)]
        url: String,
    },
    #[command(disable_help_flag = true)]
    File {
        #[arg(allow_hyphen_values = true)]
        path: PathBuf,
        #[arg(value_parser = parse_line)]
        line: Option<NonZeroU32>,
    },
}

fn task_command(command: TaskCommand) -> Result<()> {
    let report = match command {
        TaskCommand::Create {
            title,
            instructions,
        } => return create_task(title, instructions.as_deref()),
        TaskCommand::Step { id, state } => Report::Step(StepReport::Step { id, state }),
        TaskCommand::Update { message } => Report::Status(Status::Update(message)),
        TaskCommand::Blocked { message } => Report::Status(Status::Blocked(message)),
        TaskCommand::Output { output } => Report::Output(match output {
            OutputCommand::Branch { name } => Output::Branch { name },
            OutputCommand::Pr { url } => Output::Pr { url },
            OutputCommand::File { path, line } => Output::File(FileOutput::discover(&path, line)?),
        }),
        TaskCommand::SetWorkflow => {
            Report::Workflow(WorkflowReport::SetWorkflow(plan(std::io::stdin().lock())?))
        }
    };
    let session = AgentSession::from_env()?;
    report.validate()?;
    let operation = Operation::ReportTask {
        execution_id: session.execution_id,
        report,
    };
    client::send_from_session(&session.socket, operation).map(drop)
}

fn create_task(title: String, instructions: Option<&str>) -> Result<()> {
    let objective = instructions
        .map(crate::core::task::instructions::checked)
        .transpose()
        .map_err(anyhow::Error::msg)?
        .unwrap_or_default()
        .to_owned();
    let session = AgentSession::from_env()?;
    let operation = Operation::CreateTaskFromSession {
        execution_id: session.execution_id,
        title,
        objective,
    };
    let change = client::send_from_session(&session.socket, operation)?
        .context("Menda did not return the new task")?;
    writeln!(std::io::stdout(), "{}", change.todo.id)?;
    Ok(())
}

struct AgentSession {
    execution_id: String,
    socket: PathBuf,
}

impl AgentSession {
    fn from_env() -> Result<Self> {
        let execution_id = std::env::var(EXECUTION_ID_ENV)
            .ok()
            .and_then(|id| uuid::Uuid::parse_str(&id).ok())
            .context("run this command from a Menda agent session")?;
        let socket = std::env::var_os(SOCKET_ENV)
            .context("run this command from a Menda agent session; MENDA_SOCKET is not set")?;
        Ok(Self {
            execution_id: execution_id.to_string(),
            socket: socket.into(),
        })
    }
}

fn plan(input: impl Read) -> Result<Plan> {
    let mut bytes = Vec::new();
    input
        .take(MAX_RECORD_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .context("could not read the plan from stdin")?;
    if bytes.len() > MAX_RECORD_BYTES {
        bail!("the plan document must be at most {MAX_RECORD_BYTES} bytes");
    }
    serde_json::from_slice(&bytes).context("expected one JSON plan document on stdin")
}

fn parse_step_state(value: &str) -> Result<StepState, String> {
    match value {
        "started" => Ok(StepState::Started),
        "done" => Ok(StepState::Done),
        "failed" => Ok(StepState::Failed),
        "blocked" => Ok(StepState::Blocked),
        _ => Err("expected started, done, failed, or blocked".into()),
    }
}

fn parse_line(value: &str) -> Result<NonZeroU32, String> {
    let invalid = "line must be a positive decimal number";
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid.into());
    }
    value.parse().map_err(|_| invalid.into())
}

#[derive(Subcommand)]
enum SessionCommand {
    /// Report a provider attention event.
    Event {
        #[arg(value_parser = parse_attention)]
        state: Attention,
        /// Bind the provider session using the hook payload on stdin.
        #[arg(long, conflicts_with = "payload")]
        bind_session: bool,
        /// Report working instead if the Claude Stop payload on stdin lists a running background task.
        #[arg(long, conflicts_with_all = ["bind_session", "payload"])]
        unless_background: bool,
        // Only new launch commands opt in. A running desktop may still use the old protocol.
        #[arg(long, hide = true, conflicts_with = "bind_session")]
        turn_complete: bool,
        /// Optional completion event appended by Codex.
        payload: Option<String>,
    },
}

fn send_session_event(
    SessionCommand::Event {
        state,
        bind_session,
        unless_background,
        turn_complete,
        payload,
    }: SessionCommand,
) -> Result<()> {
    let observed_at = crate::core::exec::attention_time();
    let mut state = Some(state);
    ensure!(
        !turn_complete || unless_background || payload.is_some(),
        "--turn-complete needs a provider completion event"
    );
    let mut provider_session_id = None;
    if unless_background {
        ensure!(
            state == Some(Attention::Idle),
            "--unless-background needs the idle state"
        );
        if background_task_running(&hook_payload()?) {
            state = Some(Attention::Working);
        }
    } else if bind_session {
        state = None;
        let payload = hook_payload()?;
        provider_session_id = Some(
            payload["session_id"]
                .as_str()
                .context("hook omitted session_id")?
                .into(),
        );
    } else if let Some(payload) = payload {
        // Codex appends a JSON argument to its notify command.
        ensure!(
            state == Some(Attention::Idle),
            "unexpected session event arguments"
        );
        let event: serde_json::Value = serde_json::from_str(&payload)?;
        if event["type"] != "agent-turn-complete" {
            return Ok(());
        }
        provider_session_id = Some(
            event["thread-id"]
                .as_str()
                .context("completion omitted thread-id")?
                .into(),
        );
    }
    let execution_id =
        std::env::var(EXECUTION_ID_ENV).context("run this command inside a Menda terminal")?;
    let socket = std::env::var_os(SOCKET_ENV).context("missing Menda socket")?;
    let operation = Operation::SessionEvent {
        turn_complete,
        observed_at: Some(observed_at),
        execution_id,
        state,
        provider_session_id,
    };
    client::send_from_session(Path::new(&socket), operation).map(drop)
}

fn hook_payload() -> Result<serde_json::Value> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX_HOOK_PAYLOAD + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_HOOK_PAYLOAD,
        "hook payload is too large"
    );
    Ok(serde_json::from_slice(&bytes)?)
}

// Claude Code fires Stop when the main turn ends, even while background
// subagents or shells still run. Versions before background_tasks omit it.
fn background_task_running(payload: &serde_json::Value) -> bool {
    payload["background_tasks"]
        .as_array()
        .is_some_and(|tasks| tasks.iter().any(|task| task["status"] == "running"))
}

fn parse_attention(value: &str) -> Result<Attention, String> {
    match value {
        "working" => Ok(Attention::Working),
        "waiting" => Ok(Attention::Waiting),
        "idle" => Ok(Attention::Idle),
        _ => Err("expected working, waiting, or idle".into()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::background_task_running;

    #[test]
    fn only_a_running_background_task_keeps_the_session_working() {
        for (payload, running) in [
            (json!({}), false),
            (json!({"background_tasks": []}), false),
            (
                json!({"background_tasks": [{"type": "shell", "status": "completed"}]}),
                false,
            ),
            (
                json!({"background_tasks": [
                    {"type": "shell", "status": "completed"},
                    {"type": "subagent", "status": "running"}
                ]}),
                true,
            ),
        ] {
            assert_eq!(background_task_running(&payload), running, "{payload}");
        }
    }
}
