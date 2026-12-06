use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use eframe::egui::{Context as UiContext, Event, FullOutput, Key, Modifiers, Pos2, Shape, vec2};
use rustix::process::{Pid, test_kill_process};

use super::support::{
    MONITORING, OVERVIEW, SETTINGS, card_text, card_text_matching, click, click_before_next_frame,
    click_tab, find_text, find_text_matching, fixture_daemon, fixture_repository, frame, frame_at,
    press, text_position, wait_for,
};
use crate::app_data::AppData;
use crate::core::agent::Provider;
use crate::core::exec::{Attention, Phase, SessionStatus};
use crate::daemon::Mendaemon;
use crate::ipc::{Operation, ResponseBody, client};
use crate::ui::map::Map;
use crate::ui::{App, NativeApp, SavedMap, install_icon_font, load, runtime};

struct Fixture {
    _directory: tempfile::TempDir,
    repo: PathBuf,
    app_data: AppData,
    rt: tokio::runtime::Runtime,
    daemon: Option<Mendaemon>,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("private terminal test directory");
        let repo = directory.path().join("Observatory");
        fixture_repository(&repo);
        let repo = repo.canonicalize().expect("canonical fixture checkout");
        let app_data =
            AppData::prepare(&directory.path().join("data")).expect("prepare fixture data");
        let codex = program(directory.path(), "codex");
        let claude = program(directory.path(), "claude");
        fs::write(
            app_data.root.join("menda.conf"),
            format!(
                "agent codex command \"{}\"\nagent claude command \"{}\"\n",
                codex.display(),
                claude.display(),
            ),
        )
        .expect("fixture agent commands");
        let daemon = fixture_daemon(app_data.clone());
        Self {
            _directory: directory,
            repo,
            app_data,
            rt: runtime().expect("test client runtime"),
            daemon: Some(daemon),
        }
    }

    fn request(&self, operation: Operation) -> ResponseBody {
        self.rt
            .block_on(client::request(&self.app_data, operation))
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
        self.task_at(project_id, title, (0, 0))
    }

    fn task_at(&self, project_id: String, title: &str, hex: (i32, i32)) -> crate::ipc::Task {
        let ResponseBody::Mutation { change, .. } = self.request(Operation::CreateTerritoryTask {
            project_id,
            title: title.into(),
            objective: String::new(),
            hex: Some(hex),
        }) else {
            panic!("expected saved fixture task");
        };
        change.todo
    }

    fn app(&self, ctx: &UiContext) -> App {
        install_icon_font(ctx);
        let world = self
            .rt
            .block_on(load(&self.app_data))
            .expect("load fixture map");
        let saved = SavedMap::new(self.app_data.clone(), ctx).expect("start fixture feed");
        App::new(Map::from_world(world), saved)
    }

    fn saved(&self, id: &str) -> crate::ipc::Task {
        let ResponseBody::Task { todo } = self.request(Operation::GetTodo { id: id.to_owned() })
        else {
            panic!("saved fixture task");
        };
        *todo
    }

    fn stop_daemon(&mut self) {
        if let Some(daemon) = self.daemon.take() {
            daemon.stop().expect("stop isolated local service");
        }
    }

    fn start_daemon(&mut self) {
        self.daemon = Some(fixture_daemon(self.app_data.clone()));
    }

    fn restart_with(&mut self, seed: impl FnOnce(&rusqlite::Connection)) {
        self.stop_daemon();
        let connection = rusqlite::Connection::open(self.app_data.root.join("menda.db"))
            .expect("fixture database");
        seed(&connection);
        drop(connection);
        self.start_daemon();
    }

    fn set_program_mode(&self, name: &str, mode: u32) {
        let program = self.repo.with_file_name(name);
        fs::set_permissions(&program, fs::Permissions::from_mode(mode))
            .expect("set local program permissions");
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

    fn executions(&self, task_id: &str) -> Vec<crate::core::exec::Execution> {
        let ResponseBody::Executions { executions, .. } = self.request(Operation::GetExecutions {
            id: task_id.into(),
            after: None,
        }) else {
            panic!("expected saved session history");
        };
        executions
    }

    fn resumed_from(&self, task_id: &str, parent: &str) -> crate::core::exec::Execution {
        let child = self
            .executions(task_id)
            .into_iter()
            .find(|run| run.parent_execution_id.as_deref() == Some(parent))
            .unwrap_or_else(|| panic!("no execution resumed from {parent}"));
        assert!(child.interactive(), "the resumed execution is interactive");
        child
    }

    fn program_cwd(&self, run: &str) -> PathBuf {
        let cwd = fs::read_to_string(self.repo.join(format!("{run}.cwd")))
            .unwrap_or_else(|error| panic!("{run} recorded its directory: {error}"));
        PathBuf::from(cwd.trim_end())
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
        if let Some(daemon) = self.daemon.take() {
            let _ = daemon.stop();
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
if [ -e "$session.missing" ]; then
    printf 'ERROR: No saved session found with ID %s.\n' "$session"
    exit 1
fi
stty -echo
printf '%s\n' "$$" >> "$session.pid"
printf '%s\n' "$PWD" > "$session.cwd"
printf '%s\n' "$@" > "$session.args"
printf '%s RESUMED %s\n' "$agent" "$session"
while IFS= read -r line; do
    [ "$line" = fail ] && exit 1
    printf '%s REPLY=%s\n' "$agent" "$line"
done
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

const RESUME: &str = "Resume agent session";
const UNRESUMABLE: &str = "Session can't be auto resumed.";

fn agent_contains(app: &App, task: &str, text: &str) -> bool {
    app.terminals
        .agent_text(task)
        .is_some_and(|contents| contents.contains(text))
}

fn wait_card(ctx: &UiContext, app: &mut App, label: &str) {
    wait_card_matching(ctx, app, label, |text| text == label);
}

fn wait_card_matching(ctx: &UiContext, app: &mut App, label: &str, matches: impl Fn(&str) -> bool) {
    let deadline = std::time::Instant::now() + crate::ui::TEST_DEADLINE;
    while find_text_matching(&frame(ctx, app, Vec::new()), &matches).is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "missing card label {label}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn wait_newest(
    ctx: &UiContext,
    app: &mut App,
    task: &str,
    label: &str,
    done: impl Fn(&SessionStatus) -> bool,
) {
    wait_for(ctx, app, label, |app| {
        app.saved
            .feed
            .run_state(task)
            .is_some_and(|state| state.sessions.first().is_some_and(&done))
    });
}

fn assert_card(ctx: &UiContext, app: &mut App, shown: &[&str], hidden: &[&str]) {
    let card = frame(ctx, app, Vec::new());
    for label in shown {
        assert!(
            find_text(&card, label).is_some(),
            "the card shows {label:?}"
        );
    }
    for label in hidden {
        assert!(
            find_text(&card, label).is_none(),
            "the card hides {label:?}"
        );
    }
}

fn button_enabled(ctx: &UiContext, app: &mut App, label: &str) -> bool {
    let position = text_position(&frame(ctx, app, Vec::new()), label);
    ctx.viewport(|viewport| {
        viewport
            .prev_pass
            .widgets
            .layers()
            .flat_map(|(_, widgets)| widgets.iter())
            .filter(|widget| widget.sense.senses_click() && widget.rect.contains(position))
            .min_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
            .map(|widget| widget.enabled)
    })
    .unwrap_or_else(|| panic!("no button under {label:?}"))
}

fn text_count(output: &FullOutput, text: &str) -> usize {
    fn count(shape: &Shape, text: &str) -> usize {
        match shape {
            Shape::Text(shape) => usize::from(shape.galley.text() == text),
            Shape::Vec(children) => children.iter().map(|shape| count(shape, text)).sum(),
            _ => 0,
        }
    }
    output
        .shapes
        .iter()
        .map(|value| count(&value.shape, text))
        .sum()
}

// The card can show `tip` as a label too, so the hover must add one more copy.
fn hover_shows(ctx: &UiContext, app: &mut App, label: &str, tip: &str) -> bool {
    // Tooltips depend on input time, so these frames give an explicit, increasing time.
    let mut time = ctx.input(|input| input.time);
    let mut later = |app: &mut App, seconds: f64, events: Vec<Event>| {
        time += seconds;
        frame_at(ctx, app, events, Some(time))
    };
    let away = later(app, 1.0, vec![Event::PointerMoved(Pos2::new(10.0, 10.0))]);
    let before = text_count(&away, tip);
    let target = text_position(&away, label);
    for step in [30.0, 20.0, 10.0, 0.0] {
        later(
            app,
            0.02,
            vec![Event::PointerMoved(target - vec2(0.0, step))],
        );
    }
    // A new tooltip area measures itself in its first frame and shows in the next frame.
    later(app, 1.0, Vec::new());
    text_count(&later(app, 0.1, Vec::new()), tip) == before + 1
}

fn assert_monitoring_shows_only_the_plan(ctx: &UiContext, app: &mut App) {
    click_tab(ctx, app, MONITORING);
    assert_card(
        ctx,
        app,
        &["No plan yet."],
        &[RESUME, "Earlier terminals", "Show earlier terminal"],
    );
    assert!(
        find_text_matching(&frame(ctx, app, Vec::new()), |text| text
            .starts_with("Resume Claude Code session"))
        .is_none(),
        "Monitoring has no Resume button"
    );
    click_tab(ctx, app, OVERVIEW);
}

#[test]
fn a_task_shows_its_hidden_agent_terminal_again_instead_of_a_second_session() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Manual check");
    assert!(task.objective.is_empty());
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Manual check");
    wait_card(&ctx, &mut app, "Open Codex");
    assert_card(
        &ctx,
        &mut app,
        &["Open Claude Code"],
        &[
            RESUME,
            UNRESUMABLE,
            "Prompt",
            "Enter a prompt for Codex",
            "Run",
            "Stop",
        ],
    );
    click_tab(&ctx, &mut app, MONITORING);
    assert_card(
        &ctx,
        &mut app,
        &["No plan yet."],
        &[
            "Open agent session",
            "Open Codex",
            "Open Claude Code",
            RESUME,
        ],
    );
    click_tab(&ctx, &mut app, OVERVIEW);

    click(&ctx, &mut app, "Open Codex");
    wait_for(&ctx, &mut app, "Codex terminal", |app| {
        app.terminals.shown() && agent_contains(app, &task.id, "manual codex READY")
    });
    let codex = fixture.pid("codex-manual");
    assert_eq!(fixture.program_cwd("codex-manual"), fixture.repo);
    assert!(card_text(&ctx, &mut app, "Codex · session open"));
    input(&ctx, &mut app, "codex note");
    wait_for(&ctx, &mut app, "Codex terminal keeps local output", |app| {
        agent_contains(app, &task.id, "manual codex REPLY=codex note")
    });
    assert_eq!(
        fixture.saved(&task.id).sessions[0].attention,
        Attention::Working
    );
    click(&ctx, &mut app, "Hide");
    assert!(test_kill_process(codex).is_ok(), "Hide keeps Codex alive");
    assert_card(
        &ctx,
        &mut app,
        &[RESUME],
        &["Open Codex", "Open Claude Code", UNRESUMABLE],
    );
    assert!(button_enabled(&ctx, &mut app, RESUME));
    assert!(hover_shows(
        &ctx,
        &mut app,
        RESUME,
        "Show the hidden Codex terminal."
    ));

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

    click(&ctx, &mut app, RESUME);
    assert!(app.terminals.shown());
    assert_eq!(fixture.pid("codex-manual"), codex);
    assert!(agent_contains(
        &app,
        &task.id,
        "manual codex REPLY=codex note"
    ));
    click(&ctx, &mut app, "Close terminal");
    assert_eq!(test_kill_process(codex), Err(rustix::io::Errno::SRCH));
    assert!(fixture.saved(&task.id).revision > task.revision);
    let executions = fixture.executions(&task.id);
    assert_eq!(executions.len(), 1);
    assert!(
        executions
            .iter()
            .all(|run| run.interactive() && run.phase.stopped() && run.process.is_some())
    );
}

#[test]
fn map_keys_do_nothing_while_a_terminal_is_shown() {
    let fixture = Fixture::new();
    fixture.task(fixture.project(), "Manual check");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Manual check");
    wait_card(&ctx, &mut app, "Open Codex");
    click(&ctx, &mut app, "Open Codex");
    wait_for(&ctx, &mut app, "standalone Codex terminal", |app| {
        app.terminals.shown()
    });
    ctx.memory_mut(|memory| {
        if let Some(id) = memory.focused() {
            memory.surrender_focus(id);
        }
    });
    frame(&ctx, &mut app, Vec::new());
    assert!(
        !ctx.wants_keyboard_input(),
        "the terminal is shown without focus"
    );

    press(&ctx, &mut app, Key::J, Modifiers::NONE);
    assert!(app.terminals.shown());
    assert_eq!(app.map.selected, Some((0, 0)), "the selection stays");
    click(&ctx, &mut app, "Close terminal");
}

#[test]
fn desktop_quit_saves_exits_for_a_hidden_terminal_and_pending_launch() {
    use crate::core::task::report::Status;

    let mut fixture = Fixture::new();
    let project = fixture.project();
    let hidden = fixture.task(project.clone(), "Save on quit");
    let pending = fixture.task_at(project, "Launch on quit", (1, 0));
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Save on quit");
    wait_card(&ctx, &mut app, "Open Codex");

    click(&ctx, &mut app, "Open Codex");
    wait_for(&ctx, &mut app, "opening Codex", |app| {
        agent_contains(app, &hidden.id, "manual codex READY")
    });
    let codex = fixture.pid("codex-manual");
    let execution_id = fixture.saved(&hidden.id).sessions[0].id.clone();
    wait_for(&ctx, &mut app, "registered Codex process", |_| {
        fixture.registered(&hidden.id, &execution_id)
    });
    let status = Status::Update("Preserve acknowledged status on quit".into());
    client::send_from_session(
        &fixture.app_data.socket(),
        Operation::ReportTask {
            execution_id,
            report: status.clone().into(),
        },
    )
    .expect("send a direct task report while the terminal is open");
    click(&ctx, &mut app, "Hide");
    assert!(test_kill_process(codex).is_ok(), "Hide keeps Codex alive");

    click(&ctx, &mut app, "Launch on quit");
    wait_card(&ctx, &mut app, "Open Claude Code");
    let card = frame(&ctx, &mut app, Vec::new());
    click_before_next_frame(&ctx, &mut app, text_position(&card, "Open Claude Code"));
    // The click queues a launch. Quit before the next frame can start its PTY.
    let mut shut_down = Ok(());
    eframe::App::on_exit(&mut NativeApp {
        app,
        daemon: &mut fixture.daemon,
        shut_down: &mut shut_down,
    });
    shut_down.expect("drain final terminal reports and stop the service");
    assert!(
        !fixture.app_data.socket().exists(),
        "Quit removes the socket"
    );
    assert_eq!(test_kill_process(codex), Err(rustix::io::Errno::SRCH));
    assert!(!fixture.repo.join("claude-manual.pid").exists());

    fixture.restart_with(|database| {
        let mut query = database.prepare(
            "SELECT event_type FROM events WHERE workstream_id=?1
             AND event_type IN ('TaskStatusReported','InteractiveInterrupted','InteractiveExited') ORDER BY sequence",
        ).expect("query report and exit order");
        for (task, expected) in [
            (&hidden.id, &["TaskStatusReported", "InteractiveExited"][..]),
            (&pending.id, &["InteractiveExited"][..]),
        ] {
            let events = query
                .query_map([task], |row| row.get::<_, String>(0))
                .expect("read the quit events")
                .collect::<rusqlite::Result<Vec<_>>>()
                .expect("read durable event kinds");
            assert_eq!(events, expected);
        }
    });
    assert_eq!(
        fixture
            .saved(&hidden.id)
            .task_report
            .expect("saved task report")
            .status,
        status
    );
    for task in [&hidden.id, &pending.id] {
        let executions = fixture.executions(task);
        assert_eq!(executions.len(), 1);
        assert!(matches!(
            executions[0].phase,
            Phase::Finished { stopped: true, .. }
        ));
    }
}

#[test]
fn a_legacy_run_with_an_unconfirmed_stop_warns_and_offers_both_providers() {
    let mut fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Legacy runs");
    let workspace =
        crate::core::exec::WorkspaceIdentity::read(&fixture.repo).expect("fixture workspace");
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
    wait_card(&ctx, &mut app, UNRESUMABLE);
    assert_card(
        &ctx,
        &mut app,
        &["Open Codex", "Open Claude Code"],
        &[RESUME],
    );
    click_tab(&ctx, &mut app, MONITORING);
    assert!(
        find_text_matching(&frame(&ctx, &mut app, Vec::new()), |text| text
            .starts_with("Resume"))
        .is_none(),
        "Monitoring has no Resume button"
    );
    click_tab(&ctx, &mut app, OVERVIEW);
    click(&ctx, &mut app, "Open Codex");
    wait_for(&ctx, &mut app, "new Codex session", |app| {
        agent_contains(app, &task.id, "manual codex READY")
    });
    let newest = fixture.saved(&task.id).sessions.remove(0);
    assert!(newest.active, "the new session is active");
    assert_ne!(
        newest.id, "legacy-unconfirmed",
        "Open Codex starts a new session"
    );
    click(&ctx, &mut app, "Close terminal");
}

#[test]
fn a_closed_claude_session_resumes_from_overview_with_the_same_session_id() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Resume check");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Resume check");
    click(&ctx, &mut app, "Open Claude Code");
    wait_for(&ctx, &mut app, "manual Claude ready", |app| {
        agent_contains(app, &task.id, "manual claude READY")
    });
    let first = fixture.saved(&task.id).sessions[0].clone();
    assert!(first.active, "the first session is active");
    assert!(first.resumable, "Menda chose the Claude session ID");
    let manual = fixture.pid("claude-manual");
    click(&ctx, &mut app, "Close terminal");
    assert_eq!(test_kill_process(manual), Err(rustix::io::Errno::SRCH));

    wait_newest(
        &ctx,
        &mut app,
        &task.id,
        "closed Claude session",
        |newest| newest.id == first.id && !newest.active && newest.resumable,
    );
    assert_card(
        &ctx,
        &mut app,
        &[RESUME],
        &["Open Codex", "Open Claude Code", UNRESUMABLE],
    );
    assert!(hover_shows(
        &ctx,
        &mut app,
        RESUME,
        "Resume the Claude Code conversation."
    ));
    click(&ctx, &mut app, RESUME);
    // Menda chose the Claude session ID, so it equals the first execution ID.
    let session_id = first.id.clone();
    wait_for(&ctx, &mut app, "resumed Claude terminal", |app| {
        app.terminals.shown()
            && agent_contains(app, &task.id, &format!("claude RESUMED {session_id}"))
    });
    assert!(card_text(&ctx, &mut app, "Claude Code · session open"));
    let args = fs::read_to_string(fixture.repo.join(format!("{session_id}.args")))
        .expect("resumed provider arguments");
    let args: Vec<_> = args.lines().collect();
    assert_eq!(&args[..2], ["--resume", session_id.as_str()]);
    assert!(args.contains(&"--append-system-prompt"));
    assert!(!args.contains(&"--session-id"));
    assert_eq!(fixture.program_cwd(&session_id), fixture.repo);
    let resumed = fixture.pid(&session_id);
    assert_eq!(
        fixture.pid("claude-manual"),
        manual,
        "resume is not a new session"
    );

    let child = fixture.resumed_from(&task.id, &first.id);
    assert_eq!(
        child
            .provider_session
            .as_ref()
            .and_then(|lead| lead.session_id.as_deref()),
        Some(session_id.as_str())
    );
    wait_newest(
        &ctx,
        &mut app,
        &task.id,
        "resumed session is active",
        |newest| newest.id == child.id && newest.active,
    );

    input(&ctx, &mut app, "hello again");
    wait_for(&ctx, &mut app, "resumed terminal accepts input", |app| {
        agent_contains(app, &task.id, "claude REPLY=hello again")
    });
    click(&ctx, &mut app, "Hide");
    assert!(!app.terminals.shown());
    assert!(
        test_kill_process(resumed).is_ok(),
        "Hide keeps the terminal alive"
    );
    assert_monitoring_shows_only_the_plan(&ctx, &mut app);
    click(&ctx, &mut app, RESUME);
    assert!(app.terminals.shown());
    assert_eq!(fixture.pid(&session_id), resumed);
    click(&ctx, &mut app, "Close terminal");
    assert_eq!(test_kill_process(resumed), Err(rustix::io::Errno::SRCH));

    wait_newest(
        &ctx,
        &mut app,
        &task.id,
        "closed resumed session",
        |newest| newest.id == child.id && !newest.active && newest.resumable,
    );
    assert_monitoring_shows_only_the_plan(&ctx, &mut app);
    click(&ctx, &mut app, RESUME);
    wait_for(&ctx, &mut app, "second resumed Claude terminal", |app| {
        app.terminals.shown()
            && agent_contains(app, &task.id, &format!("claude RESUMED {session_id}"))
    });
    let pids = fs::read_to_string(fixture.repo.join(format!("{session_id}.pid")))
        .expect("resumed provider PIDs");
    assert_eq!(
        pids.lines().count(),
        2,
        "the second resume starts the agent"
    );
    let grandchild = fixture.resumed_from(&task.id, &child.id);
    assert_eq!(
        grandchild
            .provider_session
            .as_ref()
            .and_then(|lead| lead.session_id.as_deref()),
        Some(session_id.as_str())
    );

    input(&ctx, &mut app, "fail");
    wait_card(&ctx, &mut app, "Agent exited (1)");
    click(&ctx, &mut app, "Hide");
    wait_newest(&ctx, &mut app, &task.id, "closed second resume", |newest| {
        newest.id == grandchild.id && !newest.active && newest.resumable
    });
    assert_card(
        &ctx,
        &mut app,
        &[RESUME],
        &[UNRESUMABLE, "Open Codex", "Open Claude Code"],
    );
    assert!(button_enabled(&ctx, &mut app, RESUME));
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
            agent_contains(app, &task.id, "manual codex READY")
        });
        let session = fixture.saved(&task.id).sessions.remove(0);
        assert!(session.active, "the new Codex session is active");
        assert!(
            !session.resumable,
            "Codex has not reported its session ID yet"
        );
        session.id
    };
    let unbound = start(&mut app);
    click(&ctx, &mut app, "Close terminal");
    wait_newest(
        &ctx,
        &mut app,
        &task.id,
        "closed Codex session without an identity",
        |newest| newest.id == unbound && !newest.active,
    );
    assert_card(
        &ctx,
        &mut app,
        &[UNRESUMABLE, "Open Codex", "Open Claude Code"],
        &[RESUME],
    );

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
    wait_newest(
        &ctx,
        &mut app,
        &task.id,
        "closed bound Codex session",
        |newest| newest.id == parent && !newest.active && newest.resumable,
    );
    assert_card(
        &ctx,
        &mut app,
        &[RESUME],
        &[UNRESUMABLE, "Open Codex", "Open Claude Code"],
    );

    click(&ctx, &mut app, RESUME);
    wait_for(&ctx, &mut app, "resumed Codex terminal", |app| {
        app.terminals.shown()
            && agent_contains(app, &task.id, &format!("codex RESUMED {session_id}"))
    });
    let args = fs::read_to_string(fixture.repo.join(format!("{session_id}.args")))
        .expect("resumed Codex arguments");
    assert_eq!(
        args.lines().take(3).collect::<Vec<_>>(),
        ["--no-daemon", "resume", &session_id]
    );
    assert_eq!(fixture.program_cwd(&session_id), fixture.repo);

    let child = fixture.resumed_from(&task.id, &parent);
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
fn a_session_running_outside_this_window_disables_the_resume_button() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Elsewhere");
    let ResponseBody::InteractiveLaunch { execution_id, .. } =
        fixture.request(Operation::StartInteractive {
            id: task.id.clone(),
            provider: Provider::Claude,
            parent_execution_id: None,
            owner_pid: std::process::id(),
        })
    else {
        panic!("expected an interactive launch");
    };
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Elsewhere");
    wait_newest(
        &ctx,
        &mut app,
        &task.id,
        "active outside session",
        |newest| newest.id == execution_id && newest.active,
    );
    wait_card(&ctx, &mut app, RESUME);
    assert_card(
        &ctx,
        &mut app,
        &[RESUME],
        &["Open Codex", "Open Claude Code", UNRESUMABLE],
    );
    assert!(!button_enabled(&ctx, &mut app, RESUME));
    assert!(hover_shows(
        &ctx,
        &mut app,
        RESUME,
        "The session is running outside this window."
    ));
    click(&ctx, &mut app, RESUME);
    frame(&ctx, &mut app, Vec::new());
    assert!(!app.terminals.shown());
    assert!(!card_text(&ctx, &mut app, "Resuming session…"));
    assert_eq!(fixture.executions(&task.id).len(), 1);

    let exited = fixture.request(Operation::InteractiveExited {
        execution_id: execution_id.clone(),
        exit_code: Some(0),
    });
    assert!(
        matches!(exited, ResponseBody::Mutation { .. }),
        "{exited:?}"
    );
    wait_newest(
        &ctx,
        &mut app,
        &task.id,
        "closed outside session",
        |newest| newest.id == execution_id && !newest.active && newest.resumable,
    );
    assert!(button_enabled(&ctx, &mut app, RESUME));
}

#[test]
fn a_refused_resume_warns_with_the_reason_until_a_new_session_starts() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Moved folder");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Moved folder");
    click(&ctx, &mut app, "Open Claude Code");
    wait_for(&ctx, &mut app, "first Claude session", |app| {
        agent_contains(app, &task.id, "manual claude READY")
    });
    let first = fixture.saved(&task.id).sessions.remove(0);
    let manual = fixture.pid("claude-manual");
    click(&ctx, &mut app, "Close terminal");
    assert_eq!(test_kill_process(manual), Err(rustix::io::Errno::SRCH));
    wait_newest(
        &ctx,
        &mut app,
        &task.id,
        "closed Claude session",
        |newest| newest.id == first.id && !newest.active && newest.resumable,
    );

    // A new folder at the same path has a new identity, so Menda refuses the resume.
    fs::rename(
        &fixture.repo,
        fixture.repo.with_file_name("Observatory moved"),
    )
    .expect("move the session folder away");
    fixture_repository(&fixture.repo);
    click(&ctx, &mut app, RESUME);
    wait_card(&ctx, &mut app, UNRESUMABLE);
    assert_card(
        &ctx,
        &mut app,
        &["Open Codex", "Open Claude Code"],
        &[RESUME, "Resuming session…"],
    );
    assert!(hover_shows(
        &ctx,
        &mut app,
        UNRESUMABLE,
        "The original workspace no longer matches the saved directory."
    ));
    assert_eq!(fixture.executions(&task.id).len(), 1);

    click(&ctx, &mut app, "Open Claude Code");
    wait_for(&ctx, &mut app, "new Claude session", |app| {
        app.terminals.shown() && agent_contains(app, &task.id, "manual claude READY")
    });
    let newest = fixture.saved(&task.id).sessions.remove(0);
    assert!(newest.active, "the new session is active");
    assert_ne!(newest.id, first.id, "Open Claude Code starts a new session");
    assert_ne!(fixture.pid("claude-manual"), manual);
    assert_eq!(fixture.program_cwd("claude-manual"), fixture.repo);
    click(&ctx, &mut app, "Hide");
    assert_card(
        &ctx,
        &mut app,
        &[RESUME],
        &[UNRESUMABLE, "Open Codex", "Open Claude Code"],
    );
    click(&ctx, &mut app, RESUME);
    assert!(app.terminals.shown());
    click(&ctx, &mut app, "Close terminal");
}

#[test]
fn a_resume_that_exits_with_an_error_before_any_input_warns_until_a_new_session_starts() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Lost conversation");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Lost conversation");
    let fail_next_resume = |app: &mut App| {
        click(&ctx, app, "Open Claude Code");
        wait_for(&ctx, app, "new agent session", |app| {
            app.terminals.shown() && agent_contains(app, &task.id, "READY")
        });
        let session = fixture.saved(&task.id).sessions.remove(0);
        click(&ctx, app, "Close terminal");
        wait_newest(&ctx, app, &task.id, "closed resumable session", |newest| {
            newest.id == session.id && !newest.active && newest.resumable
        });
        fs::write(fixture.repo.join(format!("{}.missing", session.id)), "")
            .expect("mark the provider conversation as lost");
        click(&ctx, app, RESUME);
        wait_for(&ctx, app, "failed resume", |app| {
            app.terminals.shown() && agent_contains(app, &task.id, "ERROR: No saved session")
        });
        wait_card(&ctx, app, "Agent exited (1)");
        session
    };

    let first = fail_next_resume(&mut app);
    click(&ctx, &mut app, "Close terminal");
    wait_newest(&ctx, &mut app, &task.id, "closed failed resume", |newest| {
        newest.id != first.id && !newest.active && newest.resumable
    });
    wait_card(&ctx, &mut app, UNRESUMABLE);
    assert_card(
        &ctx,
        &mut app,
        &["Open Codex", "Open Claude Code"],
        &[RESUME],
    );
    assert!(hover_shows(&ctx, &mut app, UNRESUMABLE, "Agent exited (1)"));

    let second = fail_next_resume(&mut app);
    assert_ne!(second.id, first.id);
    click(&ctx, &mut app, "Hide");
    assert_card(
        &ctx,
        &mut app,
        &[UNRESUMABLE, "Open Codex", "Open Claude Code"],
        &[RESUME],
    );
    click(&ctx, &mut app, "Open Codex");
    wait_for(&ctx, &mut app, "new Codex session", |app| {
        app.terminals.shown() && agent_contains(app, &task.id, "manual codex READY")
    });
    click(&ctx, &mut app, "Hide");
    assert_card(
        &ctx,
        &mut app,
        &[RESUME],
        &[UNRESUMABLE, "Open Codex", "Open Claude Code"],
    );
    click(&ctx, &mut app, RESUME);
    click(&ctx, &mut app, "Close terminal");
}

#[test]
fn a_resume_waits_for_saved_task_data_while_menda_is_unreachable() {
    let mut fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Offline resume");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Offline resume");
    click(&ctx, &mut app, "Open Claude Code");
    wait_for(&ctx, &mut app, "manual Claude ready", |app| {
        agent_contains(app, &task.id, "manual claude READY")
    });
    let first = fixture.saved(&task.id).sessions.remove(0);
    click(&ctx, &mut app, "Close terminal");
    wait_newest(
        &ctx,
        &mut app,
        &task.id,
        "closed Claude session",
        |newest| newest.id == first.id && !newest.active && newest.resumable,
    );
    assert!(button_enabled(&ctx, &mut app, RESUME));

    fixture.stop_daemon();
    wait_card(&ctx, &mut app, "Waiting for saved task data.");
    assert_card(
        &ctx,
        &mut app,
        &[RESUME],
        &[UNRESUMABLE, "Open Codex", "Open Claude Code"],
    );
    assert!(!button_enabled(&ctx, &mut app, RESUME));
    assert!(hover_shows(
        &ctx,
        &mut app,
        RESUME,
        "Waiting for saved task data."
    ));
    click(&ctx, &mut app, RESUME);
    frame(&ctx, &mut app, Vec::new());
    assert!(!app.terminals.shown());
    assert!(!card_text(&ctx, &mut app, "Resuming session…"));

    fixture.start_daemon();
    wait_newest(&ctx, &mut app, &task.id, "reconnected feed", |newest| {
        newest.id == first.id && !newest.active && newest.resumable
    });
    assert!(!card_text(&ctx, &mut app, "Waiting for saved task data."));
    assert!(button_enabled(&ctx, &mut app, RESUME));
    assert!(
        !card_text_matching(&ctx, &mut app, |text| text
            .starts_with("Menda is not listening")),
        "the click while waiting started no launch"
    );
}

#[test]
fn a_resume_that_fails_before_the_agent_starts_shows_the_error_and_can_be_retried() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Retry resume");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Retry resume");
    click(&ctx, &mut app, "Open Claude Code");
    wait_for(&ctx, &mut app, "manual Claude ready", |app| {
        agent_contains(app, &task.id, "manual claude READY")
    });
    let first = fixture.saved(&task.id).sessions.remove(0);
    click(&ctx, &mut app, "Close terminal");
    wait_newest(
        &ctx,
        &mut app,
        &task.id,
        "closed Claude session",
        |newest| newest.id == first.id && !newest.active && newest.resumable,
    );

    fixture.set_program_mode("claude", 0o600);
    click(&ctx, &mut app, RESUME);
    let missing = |text: &str| text.starts_with("Could not find");
    wait_card_matching(&ctx, &mut app, "missing Claude program", missing);
    // Menda saves the resumed execution before the program lookup fails.
    wait_newest(&ctx, &mut app, &task.id, "closed failed resume", |newest| {
        newest.id != first.id && !newest.active && newest.resumable
    });
    assert_card(
        &ctx,
        &mut app,
        &[RESUME],
        &[UNRESUMABLE, "Open Codex", "Open Claude Code"],
    );
    assert!(card_text_matching(&ctx, &mut app, missing));
    assert!(button_enabled(&ctx, &mut app, RESUME));
    assert!(!app.terminals.shown());

    fixture.set_program_mode("claude", 0o700);
    click(&ctx, &mut app, RESUME);
    // Menda chose the Claude session ID, so it equals the first execution ID.
    let session_id = first.id.clone();
    wait_for(&ctx, &mut app, "retried Claude resume", |app| {
        app.terminals.shown()
            && agent_contains(app, &task.id, &format!("claude RESUMED {session_id}"))
    });
    assert!(!card_text_matching(&ctx, &mut app, missing));
    click(&ctx, &mut app, "Close terminal");
}
