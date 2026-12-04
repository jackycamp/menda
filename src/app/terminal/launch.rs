//! Resolve saved desktop terminal targets.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::reporting::{ReportTicket, Reporter};
use crate::core::settings::Provider;
use crate::core::task_output::Output;
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;

pub(super) struct Launch {
    pub(super) program: String,
    pub(super) args: Vec<String>,
    pub(super) session: Option<InteractiveSession>,
    pub(super) cwd: PathBuf,
}

impl Launch {
    pub(super) fn manual(
        id: String,
        provider: Provider,
        paths: AppPaths,
        reports: ReportTicket,
    ) -> Result<Self> {
        Self::interactive(id, provider, None, paths, reports)
    }
    /// Resume a closed session. Menda uses the provider saved with that session.
    pub(super) fn resume(
        id: String,
        execution_id: String,
        paths: AppPaths,
        reports: ReportTicket,
    ) -> Result<Self> {
        Self::interactive(id, Provider::Codex, Some(execution_id), paths, reports)
    }
    fn interactive(
        id: String,
        provider: Provider,
        parent_execution_id: Option<String>,
        paths: AppPaths,
        reports: ReportTicket,
    ) -> Result<Self> {
        let reports = Reporter::start(paths.clone(), reports)?;
        let resume = parent_execution_id.is_some();
        let ResponseBody::InteractiveLaunch {
            provider,
            execution_id,
            session_id,
            directory,
            command,
        } = crate::app::runtime()?.block_on(client::request(
            &paths,
            Operation::StartInteractive {
                id,
                provider,
                parent_execution_id,
                owner_pid: std::process::id(),
            },
        ))?
        else {
            bail!("Expected the interactive launch context.")
        };
        let mut session = InteractiveSession {
            settings: None,
            reports,
            mailbox: None,
            provider,
            paths,
            id: execution_id,
            exit_code: None,
        };
        session.mailbox = Some(crate::ipc::mailbox::Mailbox::start(
            session.paths.socket(),
            session.id.clone(),
        )?);
        let program = crate::paths::find_executable(&command).with_context(|| {
            format!(
                "Could not find {}. Install the provider or set its command in menda.conf.",
                command.display()
            )
        })?;
        let instructions = super::instructions::report_instructions();
        let mut args = match provider {
            Provider::Codex => {
                let mut args = session_id
                    .map(super::instructions::codex_resume_arguments)
                    .unwrap_or_else(|| vec!["--no-daemon".into()]);
                args.extend([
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
        session.settings = super::hooks::configure(provider, &mut args, &session.paths)?;
        Ok(Self {
            program: program
                .to_str()
                .context("Agent executable path is not UTF-8.")?
                .into(),
            args,
            cwd: directory,
            session: Some(session),
        })
    }

    pub(super) fn file(id: String, output_id: i64, paths: AppPaths) -> Result<Self> {
        let ResponseBody::TaskOutput { output } = crate::app::runtime()?.block_on(
            client::request(&paths, Operation::GetTaskOutput { id, output_id }),
        )?
        else {
            bail!("Expected the saved task output.");
        };
        let Output::File(file) = output.output else {
            bail!("This task output is not a file.");
        };
        file.verify().context("Cannot open the reported file.")?;
        let program = crate::paths::find_executable(Path::new("nvim"))
            .context("Could not find nvim on PATH.")?;
        let mut args = Vec::new();
        if let Some(line) = file.line {
            args.push(format!("+{line}"));
        }
        args.push("--".into());
        args.push(
            file.path
                .into_os_string()
                .into_string()
                .ok()
                .context("Reported file path is not UTF-8.")?,
        );
        Ok(Self {
            program: program
                .into_os_string()
                .into_string()
                .ok()
                .context("Neovim executable path is not UTF-8.")?,
            args,
            session: None,
            cwd: file.worktree.path,
        })
    }
}

pub(super) struct InteractiveSession {
    settings: Option<tempfile::NamedTempFile>,
    pub(super) paths: AppPaths,
    pub(super) id: String,
    pub(super) provider: Provider,
    pub(super) mailbox: Option<crate::ipc::mailbox::Mailbox>,
    reports: Reporter,
    pub(super) exit_code: Option<i32>,
}
impl InteractiveSession {
    pub(super) fn submitted(&self, observed_at: i64) {
        self.reports.send(Operation::SessionEvent {
            provider_session_id: None,
            execution_id: self.id.clone(),
            state: Some(crate::core::execution::Attention::Working),
            observed_at: Some(observed_at),
        });
    }
    pub(super) fn started(&self, pid: u32) {
        self.reports.send(Operation::InteractiveStarted {
            execution_id: self.id.clone(),
            pid,
        });
    }
}
impl Drop for InteractiveSession {
    fn drop(&mut self) {
        self.reports.send_with_mailbox(
            Operation::InteractiveExited {
                execution_id: self.id.clone(),
                exit_code: self.exit_code,
            },
            self.mailbox.take(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::pty::Terminal;
    use super::*;
    use crate::ipc::{Request, Response};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn quit_saves_a_queued_mailbox_report_before_the_terminal_exit() {
        use crate::core::task_report::{SavedStatus, Status};
        use crate::ipc::mailbox::Mailbox;
        use crate::service::tests::support::{Daemon, create};
        use std::process::{Command, Stdio};

        let fixture = Daemon::new();
        let paths = fixture.paths();
        let mut service = Some(
            crate::service::LocalService::start(paths.clone()).expect("start the fixture service"),
        );
        let mut client = fixture.client();
        let task = client.call(&create(&fixture, "pending-mailbox-task"));
        let id = task["change"]["todo"]["id"]
            .as_str()
            .expect("saved task ID");
        let call = |client: &mut crate::service::tests::support::Client, operation| {
            client.call(
                &serde_json::to_value(client::new_request(operation)).expect("encode request"),
            )
        };
        let launch = call(
            &mut client,
            Operation::StartInteractive {
                id: id.into(),
                provider: Provider::Codex,
                parent_execution_id: None,
                owner_pid: std::process::id(),
            },
        );
        let execution_id = launch["execution_id"]
            .as_str()
            .expect("fixture execution ID")
            .to_owned();
        let mut child = Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .expect("start test-owned terminal process");
        let started = call(
            &mut client,
            Operation::InteractiveStarted {
                execution_id: execution_id.clone(),
                pid: child.id(),
            },
        );
        assert_eq!(started["kind"], "mutation", "{started}");

        let mailbox = Mailbox::finish_only_for_test(paths.socket(), execution_id.clone())
            .expect("hold the signed report until the terminal finishes");
        let status = Status::Blocked("Save the queued report on quit".into());
        mailbox
            .queue_for_test(&client::new_request(Operation::ReportTask {
                execution_id: execution_id.clone(),
                report: status.clone().into(),
            }))
            .expect("publish the signed report before quit");
        let drain = super::super::reporting::ReportDrain::new();
        let session = InteractiveSession {
            settings: None,
            reports: Reporter::start(paths.clone(), drain.ticket()).expect("start terminal writer"),
            mailbox: Some(mailbox),
            provider: Provider::Codex,
            paths,
            id: execution_id.clone(),
            exit_code: Some(0),
        };

        crate::app::shut_down_window(&mut service, || {
            drop(child.stdin.take());
            assert!(
                child
                    .wait()
                    .expect("reap test-owned terminal process")
                    .success()
            );
            std::thread::sleep(crate::service::LIVENESS_INTERVAL + Duration::from_millis(100));
            let before_exit = call(
                &mut client,
                Operation::GetExecution {
                    id: id.into(),
                    execution_id,
                },
            );
            assert_eq!(
                before_exit["execution"]["phase"]["phase"], "running",
                "the liveness check must not interrupt a closing terminal"
            );
            drop(session);
            drain.finish()
        })
        .expect("save the mailbox and terminal exit before stopping IPC");
        assert!(!fixture.socket().exists(), "clean quit removes the socket");

        let database = rusqlite::Connection::open(fixture.directory.path().join("menda.db"))
            .expect("open the saved fixture database");
        let report: String = database
            .query_row("SELECT task_report FROM tasks WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .expect("the queued mailbox report is saved");
        let report: SavedStatus =
            serde_json::from_str(&report).expect("decode the saved mailbox report");
        assert_eq!(report.status, status);
        let mut query = database.prepare(
            "SELECT event_type FROM events WHERE workstream_id=?1
             AND event_type IN ('TaskStatusReported','InteractiveInterrupted','InteractiveExited') ORDER BY sequence",
        ).expect("query durable report and exit order");
        let events = query
            .query_map([id], |row| row.get::<_, String>(0))
            .expect("read quit events")
            .collect::<rusqlite::Result<Vec<_>>>()
            .expect("read durable event kinds");
        assert_eq!(events, ["TaskStatusReported", "InteractiveExited"]);
    }

    #[test]
    fn terminal_runs_and_closes_while_daemon_withholds_registration_reply() {
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let paths = AppPaths::prepare(&root.path().join("data")).unwrap();
        let listener = UnixListener::bind(paths.socket()).unwrap();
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
        let reports = Reporter::start(
            paths.clone(),
            super::super::reporting::ReportDrain::new().ticket(),
        )
        .unwrap();
        let session = InteractiveSession {
            settings: None,
            paths,
            id: "fixture".into(),
            mailbox: None,
            reports,
            provider: Provider::Codex,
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
}
