//! Exercise the desktop terminal against a real daemon and local test programs.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use eframe::egui::{Context as UiContext, Event, Key, Modifiers};
use rustix::process::{Pid, test_kill_process};

use super::support::{
    MONITORING, OUTPUTS, OVERVIEW, SETTINGS, card_text, card_text_matching, click,
    click_before_next_frame, click_tab, find_text_matching, fixture_repository, fixture_service,
    frame, text_position, wait_for,
};
use crate::app::map::Map;
use crate::app::{App, NativeApp, SavedMap, install_icon_font, load, runtime};
use crate::core::settings::Provider;
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;
use crate::service::LocalService;

struct Fixture {
    _directory: tempfile::TempDir,
    repo: PathBuf,
    paths: AppPaths,
    rt: tokio::runtime::Runtime,
    daemon: Option<LocalService>,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("private terminal test directory");
        let repo = directory.path().join("Observatory");
        fixture_repository(&repo);
        let repo = repo.canonicalize().expect("canonical fixture checkout");
        let paths =
            AppPaths::prepare(&directory.path().join("data")).expect("prepare fixture data");
        let codex = program(directory.path(), "codex");
        let claude = program(directory.path(), "claude");
        fs::write(
            paths.root.join("menda.conf"),
            format!(
                "agent codex command \"{}\"\nagent claude command \"{}\"\n",
                codex.display(),
                claude.display(),
            ),
        )
        .expect("fixture agent commands");
        let daemon = fixture_service(paths.clone());
        Self {
            _directory: directory,
            repo,
            paths,
            rt: runtime().expect("test client runtime"),
            daemon: Some(daemon),
        }
    }

    fn request(&self, operation: Operation) -> ResponseBody {
        self.rt
            .block_on(client::request(&self.paths, operation))
            .expect("fixture daemon request")
    }

    fn project(&self) -> String {
        let ResponseBody::Project { project, .. } = self.request(Operation::RegisterProject {
            repo_path: self.repo.to_string_lossy().into_owned(),
            name: None,
            hex: Some((0, 0)),
        }) else {
            panic!("expected registered fixture project");
        };
        project.id
    }

    fn task(&self, project_id: String, title: &str) -> crate::ipc::Task {
        let ResponseBody::Mutation { change, .. } = self.request(Operation::CreateTerritoryTask {
            project_id,
            title: title.into(),
            objective: String::new(),
            hex: Some((0, 0)),
        }) else {
            panic!("expected saved fixture task");
        };
        change.todo
    }

    fn app(&self, ctx: &UiContext) -> App {
        install_icon_font(ctx);
        let world = self
            .rt
            .block_on(load(&self.paths))
            .expect("load fixture map");
        let saved = SavedMap::new(self.paths.clone(), ctx).expect("start fixture feed");
        App::new(Map::from_world(world), saved)
    }

    fn saved(&self, id: &str) -> crate::ipc::Task {
        let ResponseBody::Task { todo } = self.request(Operation::GetTodo { id: id.to_owned() })
        else {
            panic!("saved fixture task");
        };
        *todo
    }

    /// Stop the daemon, change its database directly, and start it again.
    fn restart_with(&mut self, seed: impl FnOnce(&rusqlite::Connection)) {
        if let Some(service) = self.daemon.take() {
            service.stop().expect("stop isolated local service");
        }
        let connection =
            rusqlite::Connection::open(self.paths.root.join("menda.db")).expect("fixture database");
        seed(&connection);
        drop(connection);
        self.daemon = Some(fixture_service(self.paths.clone()));
    }

    fn registered(&self, task_id: &str, execution_id: &str) -> bool {
        matches!(
            self.request(Operation::GetExecution {
                id: task_id.into(),
                execution_id: execution_id.into(),
            }),
            ResponseBody::Execution { execution } if execution.process.is_some()
        )
    }

    fn pid(&self, session: &str) -> Pid {
        let log = fs::read_to_string(self.repo.join(format!("{session}.pid")))
            .expect("test program recorded its PID");
        assert_eq!(
            log.lines().count(),
            1,
            "test program started more than once"
        );
        Pid::from_raw(log.trim().parse().expect("numeric test program PID"))
            .expect("positive test program PID")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(service) = self.daemon.take() {
            let _ = service.stop();
        }
    }
}

fn program(directory: &Path, name: &str) -> PathBuf {
    let file = directory.join(name);
    fs::write(
        &file,
        r#"#!/bin/sh
agent="${0##*/}"
session=
if [ "$1" = --resume ]; then session=$2; fi
if [ "$2" = resume ]; then session=$3; fi
if [ -z "$session" ]; then
    stty -echo
    printf '%s\n' "$$" >> "$agent-manual.pid"
    printf '%s\n' "$PWD" > "$agent-manual.cwd"
    printf 'manual %s READY\n' "$agent"
    while IFS= read -r line; do printf 'manual %s REPLY=%s\n' "$agent" "$line"; done
    exit
fi
stty -echo
printf '%s\n' "$$" >> "$session.pid"
printf '%s\n' "$PWD" > "$session.cwd"
printf '%s\n' "$@" > "$session.args"
printf '%s RESUMED %s\n' "$agent" "$session"
while IFS= read -r line; do printf '%s REPLY=%s\n' "$agent" "$line"; done
"#,
    )
    .expect("write local provider test program");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o700))
        .expect("set local program permissions");
    file
}

fn input(ctx: &UiContext, app: &mut App, message: &str) {
    frame(
        ctx,
        app,
        vec![
            Event::Text(message.into()),
            Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
        ],
    );
}

fn contains(app: &App, task: &str, run: &str, text: &str) -> bool {
    app.terminals
        .test_text(task, run)
        .is_some_and(|contents| contents.contains(text))
}

fn manual_contains(app: &App, task: &str, provider: Provider, text: &str) -> bool {
    app.terminals
        .manual_text(task, provider)
        .is_some_and(|output| output.contains(text))
}

fn wait_card(ctx: &UiContext, app: &mut App, label: &str) {
    wait_card_matching(ctx, app, label, |text| text == label);
}

fn wait_card_matching(ctx: &UiContext, app: &mut App, label: &str, matches: impl Fn(&str) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while find_text_matching(&frame(ctx, app, Vec::new()), &matches).is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "missing card label {label}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn title_only_task_opens_and_reuses_each_manual_provider() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Manual check");
    assert!(task.objective.is_empty());
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Manual check");
    wait_card(&ctx, &mut app, "Open Codex");
    assert!(card_text(&ctx, &mut app, "Open Claude Code"));
    for retired in ["Prompt", "Enter a prompt for Codex", "Run", "Stop"] {
        assert!(!card_text(&ctx, &mut app, retired), "{retired}");
    }
    click_tab(&ctx, &mut app, MONITORING);
    assert!(!card_text(&ctx, &mut app, "Open agent session"));
    assert!(!card_text(&ctx, &mut app, "Open Codex"));
    assert!(!card_text(&ctx, &mut app, "Open Claude Code"));
    click_tab(&ctx, &mut app, OVERVIEW);

    click(&ctx, &mut app, "Open Codex");
    wait_for(&ctx, &mut app, "standalone Codex terminal", |app| {
        app.terminals.shown()
            && manual_contains(app, &task.id, Provider::Codex, "manual codex READY")
    });
    let codex = fixture.pid("codex-manual");
    input(&ctx, &mut app, "codex note");
    wait_for(&ctx, &mut app, "Codex terminal keeps local output", |app| {
        manual_contains(
            app,
            &task.id,
            Provider::Codex,
            "manual codex REPLY=codex note",
        )
    });
    assert_eq!(
        fixture.saved(&task.id).sessions[0].attention,
        crate::core::execution::Attention::Working
    );
    click(&ctx, &mut app, "Hide");

    click(&ctx, &mut app, "Open Claude Code");
    wait_for(&ctx, &mut app, "standalone Claude terminal", |app| {
        app.terminals.shown()
            && manual_contains(app, &task.id, Provider::Claude, "manual claude READY")
    });
    let sessions = fixture.saved(&task.id).sessions;
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0].provider, Provider::Claude);
    assert_eq!(
        sessions[0].attention,
        crate::core::execution::Attention::Idle
    );
    assert_eq!(sessions[1].provider, Provider::Codex);
    assert_eq!(
        sessions[1].attention,
        crate::core::execution::Attention::Working
    );
    let claude = fixture.pid("claude-manual");
    assert_ne!(codex, claude);
    let workspace = fixture.repo.to_str().expect("fixture workspace");
    for provider in ["codex", "claude"] {
        let observed = fs::read_to_string(fixture.repo.join(format!("{provider}-manual.cwd")))
            .expect("manual agent cwd");
        assert_eq!(observed.trim_end(), workspace);
    }
    click(&ctx, &mut app, "Hide");

    click_tab(&ctx, &mut app, SETTINGS);
    click(&ctx, &mut app, "Delete");
    click(&ctx, &mut app, "Delete all data");
    wait_card_matching(&ctx, &mut app, "refused deletion", |text| {
        text.contains("Close this task's terminal first.")
    });
    assert_eq!(fixture.saved(&task.id).id, task.id);
    assert_eq!(app.map.selected_task_id(), Some(task.id.as_str()));
    click_tab(&ctx, &mut app, OVERVIEW);
    assert!(
        card_text_matching(&ctx, &mut app, |text| text
            .contains("Close this task's terminal first.")),
        "the refusal stays visible on Overview"
    );

    click(&ctx, &mut app, "Open Codex");
    assert!(app.terminals.shown());
    assert_eq!(fixture.pid("codex-manual"), codex);
    assert!(manual_contains(
        &app,
        &task.id,
        Provider::Codex,
        "manual codex REPLY=codex note"
    ));
    click(&ctx, &mut app, "Close terminal");
    assert_eq!(test_kill_process(codex), Err(rustix::io::Errno::SRCH));
    wait_for(
        &ctx,
        &mut app,
        "closed Codex session leaves the card",
        |app| {
            app.saved.feed.run_state(&task.id).is_some_and(|state| {
            matches!(state.sessions.as_slice(), [session] if session.provider == Provider::Claude && session.active)
        })
        },
    );
    frame(&ctx, &mut app, Vec::new());

    click(&ctx, &mut app, "Open Claude Code");
    assert!(app.terminals.shown());
    assert_eq!(fixture.pid("claude-manual"), claude);
    click(&ctx, &mut app, "Close terminal");
    assert_eq!(test_kill_process(claude), Err(rustix::io::Errno::SRCH));
    assert!(fixture.saved(&task.id).revision > task.revision);
    let ResponseBody::Executions { executions, .. } = fixture.request(Operation::GetExecutions {
        id: task.id,
        after: None,
    }) else {
        panic!("expected executions")
    };
    assert_eq!(executions.len(), 2);
    assert!(
        executions
            .iter()
            .all(|run| run.interactive() && run.phase.stopped() && run.process.is_some())
    );
}

#[test]
fn desktop_quit_saves_exits_for_a_hidden_terminal_and_pending_launch() {
    use crate::core::task_report::Status;

    let mut fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Save on quit");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Save on quit");
    wait_card(&ctx, &mut app, "Open Codex");

    click(&ctx, &mut app, "Open Codex");
    wait_for(&ctx, &mut app, "opening Codex", |app| {
        manual_contains(app, &task.id, Provider::Codex, "manual codex READY")
    });
    let codex = fixture.pid("codex-manual");
    let execution_id = fixture.saved(&task.id).sessions[0].id.clone();
    wait_for(&ctx, &mut app, "registered Codex process", |_| {
        fixture.registered(&task.id, &execution_id)
    });
    let status = Status::Update("Preserve acknowledged status on quit".into());
    client::send_from_session(
        &fixture.paths.socket(),
        Operation::ReportTask {
            execution_id,
            report: status.clone().into(),
        },
    )
    .expect("send a direct task report while the terminal is open");
    click(&ctx, &mut app, "Hide");
    assert!(test_kill_process(codex).is_ok(), "Hide keeps Codex alive");
    let card = frame(&ctx, &mut app, Vec::new());
    click_before_next_frame(&ctx, &mut app, text_position(&card, "Open Claude Code"));
    // The click queues a launch. Quit before the next frame can start its PTY.
    let mut shut_down = Ok(());
    eframe::App::on_exit(&mut NativeApp {
        app,
        service: &mut fixture.daemon,
        shut_down: &mut shut_down,
    });
    shut_down.expect("drain final terminal reports and stop the service");
    assert!(!fixture.paths.socket().exists(), "Quit removes the socket");
    assert_eq!(test_kill_process(codex), Err(rustix::io::Errno::SRCH));
    assert!(!fixture.repo.join("claude-manual.pid").exists());

    fixture.restart_with(|database| {
        let mut query = database.prepare(
            "SELECT event_type FROM events WHERE workstream_id=?1
             AND event_type IN ('TaskStatusReported','InteractiveInterrupted','InteractiveExited') ORDER BY sequence",
        ).expect("query report and exit order");
        let events = query.query_map([&task.id], |row| row.get::<_, String>(0))
            .expect("read the quit events")
            .collect::<rusqlite::Result<Vec<_>>>().expect("read durable event kinds");
        assert_eq!(events, ["TaskStatusReported", "InteractiveExited", "InteractiveExited"]);
    });
    assert_eq!(
        fixture
            .saved(&task.id)
            .task_report
            .expect("saved task report")
            .status,
        status
    );
    let ResponseBody::Executions { executions, .. } = fixture.request(Operation::GetExecutions {
        id: task.id,
        after: None,
    }) else {
        panic!("expected saved session history");
    };
    assert_eq!(executions.len(), 2);
    assert!(executions.iter().all(|execution| matches!(
        execution.phase,
        crate::core::execution::Phase::Finished { stopped: true, .. }
    )));
}

#[test]
fn a_task_with_retired_runs_keeps_both_launch_buttons_and_hides_an_unconfirmed_resume() {
    let mut fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Legacy runs");
    let workspace =
        crate::core::workspace::Identity::read(&fixture.repo).expect("fixture workspace");
    let repo = fixture.repo.clone();
    fixture.restart_with(|connection| {
        // The retired run engine wrote these records. The latest stop is unconfirmed.
        for (id, phase) in [
            (
                "legacy-stopped",
                serde_json::json!({"phase": "finished", "success": true, "stopped": true,
                    "reason": "Provider finished", "exit_code": 0}),
            ),
            (
                "legacy-unconfirmed",
                serde_json::json!({"phase": "interrupted", "reason": "Daemon stopped",
                    "stopped": false}),
            ),
        ] {
            let record = serde_json::json!({
                "id": id, "workstream_id": task.id, "launch_token": format!("{id}-token"),
                "fixture": false,
                "lead": {"provider": "codex", "workspace": workspace, "session_id": id},
                "spec": {"executable": "/retired/provider", "arguments": ["exec"],
                    "directory": repo, "prompt": "Retired prompt", "timeout_seconds": 1800,
                    "output_limit": 1, "artifacts": "/retired/artifacts", "permission": "retired"},
                "phase": phase, "process": null, "cancellation_requested": false,
                "intended_at": 1, "finished_at": 2,
            });
            connection
                .execute(
                    "INSERT INTO executions(id,workstream_id,record,active,kind)
                     VALUES(?1,?2,?3,0,'autonomous')",
                    rusqlite::params![id, task.id, record.to_string()],
                )
                .expect("legacy run");
        }
    });
    let sessions = fixture.saved(&task.id).sessions;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, "legacy-unconfirmed");
    assert!(!sessions[0].resumable);

    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Legacy runs");
    wait_card(&ctx, &mut app, "Open Codex");
    assert!(card_text(&ctx, &mut app, "Open Claude Code"));
    click_tab(&ctx, &mut app, MONITORING);
    assert!(
        find_text_matching(&frame(&ctx, &mut app, Vec::new()), |text| text
            .starts_with("Resume"))
        .is_none(),
        "the daemon refuses to resume an unconfirmed stop"
    );
    click_tab(&ctx, &mut app, OVERVIEW);
    click(&ctx, &mut app, "Open Codex");
    wait_for(&ctx, &mut app, "new Codex session", |app| {
        manual_contains(app, &task.id, Provider::Codex, "manual codex READY")
    });
    click(&ctx, &mut app, "Close terminal");
}

#[test]
fn closed_claude_session_resumes_from_the_task_card() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Resume check");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Resume check");
    click(&ctx, &mut app, "Open Claude Code");
    wait_for(&ctx, &mut app, "manual Claude ready", |app| {
        manual_contains(app, &task.id, Provider::Claude, "manual claude READY")
    });
    let first = fixture.saved(&task.id).sessions[0].clone();
    assert!(first.active && first.resumable);
    let manual = fixture.pid("claude-manual");
    click(&ctx, &mut app, "Close terminal");
    assert_eq!(test_kill_process(manual), Err(rustix::io::Errno::SRCH));

    let short_id: String = first.id.chars().take(8).collect();
    let resume = format!("Resume Claude Code session {short_id}");
    click_tab(&ctx, &mut app, MONITORING);
    wait_card(&ctx, &mut app, &resume);
    click(&ctx, &mut app, &resume);
    // Menda chose the Claude session ID, so it equals the first execution ID.
    let session_id = first.id.clone();
    wait_for(&ctx, &mut app, "resumed Claude terminal", |app| {
        app.terminals.shown()
            && contains(
                app,
                &task.id,
                &first.id,
                &format!("claude RESUMED {session_id}"),
            )
    });
    let args = fs::read_to_string(fixture.repo.join(format!("{session_id}.args")))
        .expect("resumed provider arguments");
    let args: Vec<_> = args.lines().collect();
    assert_eq!(&args[..2], ["--resume", session_id.as_str()]);
    assert!(args.contains(&"--append-system-prompt"));
    assert!(!args.contains(&"--session-id"));
    let cwd = fs::read_to_string(fixture.repo.join(format!("{session_id}.cwd")))
        .expect("resumed provider directory");
    assert_eq!(
        cwd.trim_end(),
        fixture.repo.to_str().expect("UTF-8 fixture")
    );
    let resumed = fixture.pid(&session_id);
    assert_eq!(
        fixture.pid("claude-manual"),
        manual,
        "resume is not a new session"
    );

    let ResponseBody::Executions { executions, .. } = fixture.request(Operation::GetExecutions {
        id: task.id.clone(),
        after: None,
    }) else {
        panic!("expected executions")
    };
    let child = executions
        .iter()
        .find(|run| run.parent_execution_id.as_deref() == Some(first.id.as_str()))
        .expect("resumed session links its parent");
    assert!(child.interactive());
    assert_eq!(
        child
            .provider_session
            .as_ref()
            .and_then(|lead| lead.session_id.as_deref()),
        Some(session_id.as_str())
    );
    wait_for(&ctx, &mut app, "resumed session is active", |app| {
        app.saved.feed.run_state(&task.id).is_some_and(|state| {
            matches!(state.sessions.as_slice(), [session] if session.id == child.id && session.active)
        })
    });

    input(&ctx, &mut app, "hello again");
    wait_for(&ctx, &mut app, "resumed terminal accepts input", |app| {
        contains(app, &task.id, &first.id, "claude REPLY=hello again")
    });
    click(&ctx, &mut app, "Hide");
    assert!(!app.terminals.shown());
    assert!(
        test_kill_process(resumed).is_ok(),
        "Hide keeps the terminal alive"
    );
    wait_card(&ctx, &mut app, &format!("Session {short_id}"));
    click(&ctx, &mut app, "Show earlier terminal");
    assert!(app.terminals.shown());
    assert_eq!(fixture.pid(&session_id), resumed);
    click(&ctx, &mut app, "Hide");
    wait_card(&ctx, &mut app, "Close earlier terminal");
    click(&ctx, &mut app, "Close earlier terminal");
    assert_eq!(test_kill_process(resumed), Err(rustix::io::Errno::SRCH));
    assert!(!card_text(&ctx, &mut app, "Show earlier terminal"));
}

#[test]
fn codex_resume_requires_a_bound_session_id() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Codex resume");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Codex resume");

    let start = |app: &mut App| {
        wait_card(&ctx, app, "Open Codex");
        click(&ctx, app, "Open Codex");
        wait_for(&ctx, app, "manual Codex ready", |app| {
            manual_contains(app, &task.id, Provider::Codex, "manual codex READY")
        });
        let session = fixture.saved(&task.id).sessions.remove(0);
        assert!(session.active && !session.resumable);
        session.id
    };
    let unbound = start(&mut app);
    click(&ctx, &mut app, "Close terminal");
    wait_for(
        &ctx,
        &mut app,
        "closed Codex session without an identity",
        |app| {
            app.saved.feed.run_state(&task.id).is_some_and(|state| {
            matches!(state.sessions.as_slice(), [session] if session.id == unbound && !session.active)
        })
        },
    );
    click_tab(&ctx, &mut app, MONITORING);
    let unbound_label = format!(
        "Resume Codex session {}",
        unbound.chars().take(8).collect::<String>()
    );
    assert!(!card_text(&ctx, &mut app, &unbound_label));

    click_tab(&ctx, &mut app, OVERVIEW);
    let parent = start(&mut app);
    assert_ne!(parent, unbound);
    wait_for(&ctx, &mut app, "registered Codex process", |_| {
        fixture.registered(&task.id, &parent)
    });
    let session_id = uuid::Uuid::new_v4().to_string();
    let bound = fixture.request(Operation::SessionEvent {
        execution_id: parent.clone(),
        provider_session_id: Some(session_id.clone()),
        observed_at: None,
        state: None,
    });
    assert!(matches!(bound, ResponseBody::Mutation { .. }), "{bound:?}");
    click(&ctx, &mut app, "Close terminal");

    click_tab(&ctx, &mut app, MONITORING);
    let resume = format!(
        "Resume Codex session {}",
        parent.chars().take(8).collect::<String>()
    );
    wait_card(&ctx, &mut app, &resume);
    click(&ctx, &mut app, &resume);
    wait_for(&ctx, &mut app, "resumed Codex terminal", |app| {
        app.terminals.shown()
            && contains(
                app,
                &task.id,
                &parent,
                &format!("codex RESUMED {session_id}"),
            )
    });
    let args = fs::read_to_string(fixture.repo.join(format!("{session_id}.args")))
        .expect("resumed Codex arguments");
    assert_eq!(
        args.lines().take(3).collect::<Vec<_>>(),
        ["--no-daemon", "resume", &session_id]
    );
    let cwd = fs::read_to_string(fixture.repo.join(format!("{session_id}.cwd")))
        .expect("resumed Codex directory");
    assert_eq!(Path::new(cwd.trim_end()), fixture.repo);

    let ResponseBody::Executions { executions, .. } = fixture.request(Operation::GetExecutions {
        id: task.id,
        after: None,
    }) else {
        panic!("expected Codex session history");
    };
    let child = executions
        .iter()
        .find(|run| run.parent_execution_id.as_deref() == Some(parent.as_str()))
        .expect("resumed Codex session links its parent");
    assert!(child.interactive());
    assert_eq!(
        child
            .provider_session
            .as_ref()
            .and_then(|lead| lead.session_id.as_deref()),
        Some(session_id.as_str())
    );
    click(&ctx, &mut app, "Close terminal");
}

#[test]
fn reported_file_opens_and_returns_to_its_own_neovim_terminal() {
    use std::process::Command;

    const PROBE: &str = "MENDA_TEST_REPORTED_FILE_PTY";
    const TEST: &str = concat!(
        module_path!(),
        "::reported_file_opens_and_returns_to_its_own_neovim_terminal"
    );
    if std::env::var_os(PROBE).is_none() {
        let dir = tempfile::tempdir().expect("isolated executable directory");
        let editor = dir.path().join("nvim");
        fs::write(
            &editor,
            r#"#!/bin/sh
printf '%s\n' "$PWD" "$@" > .fixture-editor-argv
printf '%s\n' "$$" >> .fixture-editor-pid
printf 'NEOVIM FIXTURE READY\n'
while IFS= read -r line; do printf '%s\n' "$line"; done
"#,
        )
        .expect("fixture editor");
        fs::set_permissions(editor, fs::Permissions::from_mode(0o700))
            .expect("fixture editor is executable");
        let before = std::env::var_os("PATH").expect("fixture PATH");
        let path = std::env::join_paths(
            std::iter::once(dir.path().to_owned()).chain(std::env::split_paths(&before)),
        )
        .expect("prepend fixture PATH");
        let result = Command::new(std::env::current_exe().expect("current test executable"))
            .env(PROBE, "1")
            .env("PATH", path)
            .args([
                "--exact",
                TEST.split_once("::").expect("crate-qualified test name").1,
            ])
            .output()
            .expect("run isolated terminal fixture");
        let output = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && output.contains("1 passed"),
            "{output}\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }

    for legacy in [false, true] {
        open_reported_file(legacy);
    }
}

fn open_reported_file(legacy: bool) {
    use std::num::NonZeroU32;

    let fixture = Fixture::new();
    let saved_folder = fixture._directory.path().join("Other files");
    let folder = saved_folder.join("notes");
    fs::create_dir_all(&folder).expect("plain folder outside the project");
    let folder = folder.canonicalize().expect("canonical editor directory");
    let file = folder.join("Example report.txt");
    fs::write(&file, "one\ntwo\nthree\nfour\nfive\nsix\nseven\n").expect("file to open");

    let task = fixture.task(fixture.project(), "Find the file");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Find the file");
    click(&ctx, &mut app, "Open Codex");
    wait_for(&ctx, &mut app, "manual Codex ready", |app| {
        manual_contains(app, &task.id, Provider::Codex, "manual codex READY")
    });
    let session = fixture.saved(&task.id).sessions[0].id.clone();
    wait_for(&ctx, &mut app, "registered Codex process", |_| {
        fixture.registered(&task.id, &session)
    });
    click(&ctx, &mut app, "Hide");
    if legacy {
        let directory =
            crate::core::workspace::Identity::read(&saved_folder).expect("old directory");
        let previous = serde_json::json!({
            "kind":"file","worktree":directory,"path":"notes/Example report.txt","line":7,
        });
        rusqlite::Connection::open(fixture.paths.root.join("menda.db"))
            .expect("fixture database")
            .execute(
                "INSERT INTO task_outputs(task_id,run_id,reported_at,output) VALUES(?1,?2,1,?3)",
                rusqlite::params![task.id, session, previous.to_string()],
            )
            .expect("restore an old output from disk");
    } else {
        // The agent in the session reports a file from an unrelated folder.
        let reply = fixture.request(Operation::ReportTask {
            execution_id: session.clone(),
            report: crate::core::task_report::Report::Output(
                crate::core::task_output::Output::File(
                    crate::core::task_output::FileOutput::discover(&file, NonZeroU32::new(7))
                        .expect("file output"),
                ),
            ),
        });
        assert!(matches!(reply, ResponseBody::Mutation { .. }), "{reply:?}");
    }
    let blocker = "Which format should I use?";
    let reply = fixture.request(Operation::ReportTask {
        execution_id: session,
        report: crate::core::task_report::Status::Blocked(blocker.into()).into(),
    });
    assert!(matches!(reply, ResponseBody::Mutation { .. }), "{reply:?}");
    click_tab(&ctx, &mut app, OUTPUTS);
    wait_card(&ctx, &mut app, "Task status · Waiting on you");
    wait_card(&ctx, &mut app, blocker);
    wait_card(&ctx, &mut app, "File · Example report.txt:7");

    click(&ctx, &mut app, "Open in Neovim");
    wait_card(&ctx, &mut app, "Neovim · editor open");
    wait_for(&ctx, &mut app, "editor program started", |_| {
        folder.join(".fixture-editor-pid").exists()
    });
    let argv = fs::read_to_string(folder.join(".fixture-editor-argv")).expect("editor argv");
    assert_eq!(
        argv.lines().collect::<Vec<_>>(),
        [
            folder.to_str().expect("UTF-8 fixture"),
            "+7",
            "--",
            file.to_str().expect("UTF-8 file path")
        ]
    );
    let initial = fs::read_to_string(folder.join(".fixture-editor-pid")).expect("editor PID");
    let pid = Pid::from_raw(initial.trim().parse().expect("numeric PID")).expect("positive PID");
    assert!(test_kill_process(pid).is_ok(), "the fixture editor is open");

    click(&ctx, &mut app, "Hide");
    wait_card(&ctx, &mut app, "Show Neovim");
    click(&ctx, &mut app, "Show Neovim");
    wait_card(&ctx, &mut app, "Neovim · editor open");
    assert_eq!(
        fs::read_to_string(folder.join(".fixture-editor-pid")).expect("saved process"),
        initial,
        "show the existing editor instead of starting a new one"
    );
    click(&ctx, &mut app, "Close terminal");
    assert_eq!(test_kill_process(pid), Err(rustix::io::Errno::SRCH));

    let outside = fixture._directory.path().join("outside.txt");
    fs::write(&outside, "outside").expect("outside fixture");
    fs::remove_file(&file).expect("replace reported file");
    std::os::unix::fs::symlink(outside, &file).expect("retarget the saved path");
    wait_card(&ctx, &mut app, "Open in Neovim");
    click(&ctx, &mut app, "Open in Neovim");
    wait_card_matching(&ctx, &mut app, "visible stale path error", |text| {
        text.starts_with("Cannot open the reported file.")
    });
    assert_eq!(
        fs::read_to_string(folder.join(".fixture-editor-pid")).expect("saved process"),
        initial,
        "the stale path did not start an editor"
    );
}
