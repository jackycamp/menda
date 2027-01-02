//! Start or resume a provider agent: command, hook settings, report instructions.

use std::fmt;
use std::io::Write;

use anyhow::{Context, Result, bail};
use serde_json::json;

use super::reporting::{ReportTicket, Reporter};
use super::{ProcessCommand, find_executable};
use crate::app_data::AppData;
use crate::core::agent::Provider;
use crate::ipc::{Operation, ResponseBody, client};

impl InteractiveSession {
    pub(super) fn start(
        id: String,
        provider: Provider,
        app_data: AppData,
        reports: ReportTicket,
    ) -> Result<(ProcessCommand, Self)> {
        Self::interactive(id, provider, None, app_data, reports)
    }
    // Menda uses the provider saved with that session.
    pub(super) fn resume(
        id: String,
        execution_id: String,
        app_data: AppData,
        reports: ReportTicket,
    ) -> Result<(ProcessCommand, Self)> {
        Self::interactive(id, Provider::Codex, Some(execution_id), app_data, reports)
    }
    fn interactive(
        id: String,
        provider: Provider,
        parent_execution_id: Option<String>,
        app_data: AppData,
        reports: ReportTicket,
    ) -> Result<(ProcessCommand, Self)> {
        let reports = Reporter::start(app_data.clone(), reports)?;
        let resume = parent_execution_id.is_some();
        let request = client::new_request(Operation::StartInteractive {
            id,
            provider,
            parent_execution_id,
            owner_pid: std::process::id(),
        });
        let body = crate::ui::runtime()?.block_on(client::exchange_raw(&app_data, &request))?;
        if let ResponseBody::Error { code, message } = body {
            return Err(launch_error(&code, message));
        }
        let ResponseBody::InteractiveLaunch {
            provider,
            execution_id,
            session_id,
            directory,
            command,
            prompt,
        } = body
        else {
            bail!("Expected the interactive launch context.")
        };
        let mut session = InteractiveSession {
            settings: None,
            reports,
            app_data,
            id: execution_id,
            prompted: prompt.is_some(),
            exit_code: None,
        };
        let program = find_executable(&command).with_context(|| {
            format!(
                "Could not find {}. Install the provider or set its command in menda.conf.",
                command.display()
            )
        })?;
        let (args, settings) =
            launch_arguments(provider, session_id, resume, prompt, &session.app_data)?;
        session.settings = settings;
        let command = ProcessCommand {
            program: program
                .to_str()
                .context("Agent executable path is not UTF-8.")?
                .into(),
            args,
            cwd: directory,
        };
        Ok((command, session))
    }
}

// Menda refused the launch for a reason that a retry does not fix.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Refused(pub(super) String);

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

// A permanent refusal read as transient would leave only a retry that fails again, so only
// these daemon faults, which can pass, stay retryable.
const TRANSIENT_FAULTS: [&str; 4] = [
    "storage_error",
    "busy",
    "clock_error",
    "registration_pending",
];

fn launch_error(code: &str, message: String) -> anyhow::Error {
    if TRANSIENT_FAULTS.contains(&code) {
        anyhow::anyhow!("{message}")
    } else {
        Refused(message).into()
    }
}

pub(super) struct InteractiveSession {
    settings: Option<tempfile::NamedTempFile>,
    app_data: AppData,
    id: String,
    reports: Reporter,
    prompted: bool,
    pub(super) exit_code: Option<i32>,
}

pub(super) struct ReplyReader {
    pub(super) execution_id: String,
    pub(super) reports: Reporter,
}

impl InteractiveSession {
    pub(super) fn reader(&self) -> ReplyReader {
        ReplyReader {
            execution_id: self.id.clone(),
            reports: self.reports.clone(),
        }
    }

    pub(super) fn environment(&self) -> Result<[(String, String); 2]> {
        Ok([
            (
                crate::core::task::report::EXECUTION_ID_ENV.into(),
                self.id.clone(),
            ),
            (
                crate::core::task::report::SOCKET_ENV.into(),
                self.app_data
                    .socket()
                    .to_str()
                    .context("Socket path is not UTF-8.")?
                    .into(),
            ),
        ])
    }

    pub(super) fn submitted(&self, observed_at: i64) {
        self.reports.send(Operation::SessionEvent {
            turn_complete: false,
            provider_session_id: None,
            execution_id: self.id.clone(),
            state: Some(crate::core::exec::Attention::Working),
            observed_at: Some(observed_at),
        });
    }
    pub(super) fn started(&self, pid: u32) {
        self.reports.send(Operation::InteractiveStarted {
            execution_id: self.id.clone(),
            pid,
        });
        // Codex has no hook for a submitted prompt, so Menda reports work on the launch prompt.
        if self.prompted {
            self.submitted(crate::core::exec::attention_time());
        }
    }
}
impl Drop for InteractiveSession {
    fn drop(&mut self) {
        self.reports.send(Operation::InteractiveExited {
            execution_id: self.id.clone(),
            exit_code: self.exit_code,
        });
    }
}

fn launch_arguments(
    provider: Provider,
    session_id: Option<String>,
    resume: bool,
    prompt: Option<String>,
    app_data: &AppData,
) -> Result<(Vec<String>, Option<tempfile::NamedTempFile>)> {
    let instructions = report_instructions();
    let mut args = match provider {
        Provider::Codex => {
            let mut args = vec!["--no-daemon".into()];
            if resume {
                args.extend([
                    "resume".into(),
                    session_id.context("Codex session ID missing.")?,
                ]);
            }
            args.extend([
                "--sandbox".into(),
                "danger-full-access".into(),
                "--ask-for-approval".into(),
                "never".into(),
                "-c".into(),
                format!(
                    "developer_instructions={}",
                    serde_json::Value::String(instructions)
                ),
            ]);
            args
        }
        Provider::Claude => vec![
            if resume { "--resume" } else { "--session-id" }.into(),
            session_id.context("Claude session ID missing.")?,
            "--append-system-prompt".into(),
            instructions,
        ],
    };
    let settings = configure(provider, &mut args, app_data)?;
    if let Some(prompt) = prompt {
        args.extend(["--".into(), prompt]);
    }
    Ok((args, settings))
}

fn configure(
    provider: Provider,
    args: &mut Vec<String>,
    app_data: &AppData,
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
                "SessionStart":[{"matcher":"resume","hooks":[{"type":"command","command":command("idle --bind-session")}]}],
                "Stop":hook("idle --unless-background"),"UserPromptSubmit":hook("working")
            }});
            let mut file = tempfile::NamedTempFile::new_in(app_data.root.join("run"))?;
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

fn report_instructions() -> String {
    let menda = std::env::current_exe()
        .ok()
        .and_then(|path| find_executable(&path.with_file_name("menda")))
        .and_then(|path| path.into_os_string().into_string().ok())
        .map_or_else(
            || "menda".into(),
            |path| format!("'{}'", path.replace('\'', "'\\''")),
        );
    let max_instructions = crate::core::task::instructions::MAX_BYTES;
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
         Plans are optional. Mark each step with `{menda} task step ID started|done|failed|blocked`. \
         For a blocked step also report `{menda} task blocked MESSAGE`. \
         Only when the user asks for a new task, create it in this project with \
         `{menda} task create TITLE`; it prints the new task's ID. \
         Add `--instructions TEXT` (at most {max_instructions} bytes) to give the task instructions. \
         Menda shows them in the task menu and sends them as the first prompt when the user starts \
         the task. Write them so that a new agent can start the task without this conversation."
    )
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;
    use crate::ipc::{Request, Response};
    use crate::ui::terminal::pty::Terminal;
    use crate::ui::terminal::reporting::ReportDrain;

    #[test]
    fn only_permanent_daemon_faults_refuse_a_launch() {
        let busy = "The saved session must be stopped before resume.";
        let transient = launch_error("busy", busy.into());
        assert_eq!(transient.downcast_ref::<Refused>(), None);
        assert_eq!(transient.to_string(), busy);

        let moved = "The original workspace no longer matches the saved directory.";
        let permanent = launch_error("workspace", moved.into());
        assert_eq!(
            permanent.downcast_ref::<Refused>(),
            Some(&Refused(moved.into()))
        );
    }

    #[test]
    fn terminal_runs_and_closes_while_daemon_withholds_registration_reply() {
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let app_data = AppData::prepare(&root.path().join("data")).unwrap();
        let listener = UnixListener::bind(app_data.socket()).unwrap();
        let (observed, first) = mpsc::channel();
        let (release, held) = mpsc::channel();
        let server = std::thread::spawn(move || {
            for index in 0..2 {
                let (stream, _) = listener.accept().unwrap();
                let mut stream = BufReader::new(stream);
                for handshake in [true, false] {
                    let mut line = String::new();
                    stream.read_line(&mut line).unwrap();
                    let request: Request = serde_json::from_str(&line).unwrap();
                    let reply = if handshake {
                        ResponseBody::Pong { pid: 1 }
                    } else {
                        if index == 0 {
                            assert!(matches!(
                                request.operation,
                                Operation::InteractiveStarted { .. }
                            ));
                            observed.send(()).unwrap();
                            held.recv_timeout(Duration::from_secs(4))
                                .expect("PTY must close before registration is acknowledged");
                        } else {
                            assert!(matches!(
                                request.operation,
                                Operation::InteractiveExited { .. }
                            ));
                        }
                        ResponseBody::SessionEventIgnored
                    };
                    writeln!(
                        stream.get_mut(),
                        "{}",
                        serde_json::to_string(&Response::new(request.request_id, reply)).unwrap()
                    )
                    .unwrap();
                }
            }
        });
        let reports = Reporter::start(app_data.clone(), ReportDrain::new().ticket()).unwrap();
        let session = InteractiveSession {
            settings: None,
            app_data,
            id: "fixture".into(),
            reports,
            prompted: false,
            exit_code: None,
        };
        let term = Terminal::start_tracked(
            &eframe::egui::Context::default(),
            "/bin/sh".into(),
            vec!["-c".into(), "echo ready > ready; exec /bin/sleep 30".into()],
            root.path(),
            Some(session),
        )
        .unwrap();
        first.recv_timeout(Duration::from_secs(2)).unwrap();
        for _ in 0..100 {
            if root.path().join("ready").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(root.path().join("ready").exists());
        drop(term);
        release.send(()).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn provider_hooks_only_use_the_launch_context() {
        let dir = tempfile::tempdir().unwrap();
        let app_data = AppData::prepare(&dir.path().join("data")).unwrap();
        let mut args = Vec::new();
        assert!(
            configure(Provider::Codex, &mut args, &app_data)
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
        let file = configure(Provider::Claude, &mut args, &app_data)
            .unwrap()
            .unwrap();
        assert_eq!(args, ["--settings", file.path().to_str().unwrap()]);
        let settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(file.path()).unwrap()).unwrap();
        for (event, state) in [
            ("SessionStart", "idle --bind-session"),
            ("Stop", "idle --unless-background"),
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

    #[test]
    fn the_launch_prompt_is_the_last_argument_after_one_separator() {
        let dir = tempfile::tempdir().unwrap();
        let app_data = AppData::prepare(&dir.path().join("data")).unwrap();
        let arguments = |provider, session_id: Option<&str>, resume, prompt: Option<&str>| {
            launch_arguments(
                provider,
                session_id.map(str::to_owned),
                resume,
                prompt.map(str::to_owned),
                &app_data,
            )
            .unwrap()
            .0
        };
        for prompt in ["Fix the bug.\nRun the tests.", "review", "-x"] {
            let codex = arguments(Provider::Codex, None, false, Some(prompt));
            assert_eq!(codex[0], "--no-daemon");
            let claude = arguments(Provider::Claude, Some("session"), false, Some(prompt));
            assert_eq!(claude[..2], ["--session-id", "session"]);
            for args in [codex, claude] {
                assert!(
                    args.ends_with(&["--".to_owned(), prompt.to_owned()]),
                    "{args:?}"
                );
                assert_eq!(args.iter().filter(|arg| *arg == "--").count(), 1);
            }
        }
        for args in [
            arguments(Provider::Codex, None, false, None),
            arguments(Provider::Codex, Some("session"), true, None),
            arguments(Provider::Claude, Some("session"), false, None),
            arguments(Provider::Claude, Some("session"), true, None),
        ] {
            assert!(!args.iter().any(|arg| arg == "--"), "{args:?}");
        }
    }

    #[test]
    fn instructions_name_every_report_command_and_keep_plans_optional() {
        let instructions = report_instructions();
        for command in [
            "task update MESSAGE",
            "task blocked MESSAGE",
            "task output file PATH [LINE]",
            "task set-workflow",
            "task step ID started|done|failed|blocked",
            "task create TITLE",
            "--instructions TEXT",
            "Only when the user asks",
            "Plans are optional.",
        ] {
            assert!(instructions.contains(command), "{command}");
        }
        assert!(!instructions.contains("subagents"));
    }

    #[test]
    fn codex_starts_and_resumes_with_full_access() {
        let dir = tempfile::tempdir().unwrap();
        let data = AppData::prepare(&dir.path().join("data")).unwrap();
        let (start, _) = launch_arguments(Provider::Codex, None, false, None, &data).unwrap();
        let (resume, _) =
            launch_arguments(Provider::Codex, Some("session".into()), true, None, &data).unwrap();

        assert_eq!(start[0], "--no-daemon");
        assert_eq!(resume[..3], ["--no-daemon", "resume", "session"]);
        assert_eq!(resume[3..], start[1..]);
        assert_eq!(
            start[1..5],
            [
                "--sandbox",
                "danger-full-access",
                "--ask-for-approval",
                "never"
            ]
        );
        assert!(
            start
                .iter()
                .any(|arg| arg.starts_with("developer_instructions="))
        );
    }

    #[test]
    fn codex_resume_requires_an_id() {
        let dir = tempfile::tempdir().unwrap();
        let data = AppData::prepare(&dir.path().join("data")).unwrap();
        assert!(launch_arguments(Provider::Codex, None, true, None, &data).is_err());
    }

    #[test]
    fn claude_only_gets_its_session_instructions_and_settings() {
        let dir = tempfile::tempdir().unwrap();
        let data = AppData::prepare(&dir.path().join("data")).unwrap();
        for (resume, flag) in [(false, "--session-id"), (true, "--resume")] {
            let (args, settings) = launch_arguments(
                Provider::Claude,
                Some("session".into()),
                resume,
                None,
                &data,
            )
            .unwrap();
            let settings = settings.unwrap();
            assert_eq!(
                args,
                [
                    flag,
                    "session",
                    "--append-system-prompt",
                    &report_instructions(),
                    "--settings",
                    settings.path().to_str().unwrap()
                ]
            );
        }
    }
}
