//! Exercise the desktop terminal against a real daemon and local test programs.

use std::os::unix::fs::PermissionsExt;
use std::thread::JoinHandle;

use eframe::egui::MouseWheelUnit;
use rustix::process::{Pid, test_kill_process};

use super::*;
use crate::core::models::TodoStatus;
use crate::core::settings::Provider;

const MARKER: &str = "Keep this $asd-ste marker.";

struct Fixture {
    _directory: tempfile::TempDir,
    repo: PathBuf,
    paths: AppPaths,
    rt: tokio::runtime::Runtime,
    daemon: Option<JoinHandle<Result<()>>>,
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
        let daemon = fixture_daemon(paths.clone());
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

    fn task(&self, project_id: String, title: &str) -> crate::ipc::Todo {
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
        let world = self
            .rt
            .block_on(load(&self.paths))
            .expect("load fixture map");
        let saved = SavedMap::new(self.paths.clone(), ctx).expect("start fixture feed");
        App::new(Map::from_world(world), saved)
    }

    fn saved(&self, id: &str) -> crate::ipc::Todo {
        let ResponseBody::Todo { todo } = self.request(Operation::GetTodo { id: id.to_owned() })
        else {
            panic!("saved fixture task");
        };
        *todo
    }

    fn execution(&self, id: &str) -> crate::core::execution::Execution {
        self.saved(id).execution.expect("saved run")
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
        // On an assertion failure, clean up the daemon without replacing the original failure.
        let reply = self
            .rt
            .block_on(client::request(&self.paths, Operation::Shutdown));
        if reply.is_ok()
            && let Some(daemon) = self.daemon.take()
        {
            let _ = daemon.join();
        }
    }
}

fn program(directory: &Path, name: &str) -> PathBuf {
    let file = directory.join(name);
    fs::write(
        &file,
        r#"#!/bin/sh
if [ "$2" != exec ] && [ "$2" != resume ]; then
    agent="${0##*/}"
    if [ -f .sandbox-probe ]; then
        frontend=$(cat .sandbox-probe)
        codex sandbox -c 'sandbox_mode="workspace-write"' -- /bin/sh -c '
            /usr/bin/python3 -c "import os,socket;socket.socket(socket.AF_UNIX).connect(os.environ[\"MENDA_SOCKET\"])" && exit 12
            exec "$1" task blocked "Sandbox report delivered"
        ' sh "$frontend" || exit 13
    fi
    stty -echo
    printf '%s\n' "$$" >> "$agent-manual.pid"
    printf '%s\n' "$PWD" > "$agent-manual.cwd"
    printf 'manual %s READY\n' "$agent"
    while IFS= read -r line; do printf 'manual %s REPLY=%s\n' "$agent" "$line"; done
    exit
fi
if [ "$2" = exec ]; then
    id="${MENDA_EXECUTION_ID%?}a"
    [ "$id" != "$MENDA_EXECUTION_ID" ] || id="${MENDA_EXECUTION_ID%?}b"
    cat > "exchange.$id"
    printf '\nPrior fixture reply.\n' >> "exchange.$id"
    printf '{"type":"thread.started","thread_id":"%s"}\n' "$id"
    printf '{"type":"turn.started"}\n'
    printf '{"type":"item.started","item":{"type":"command_execution","command":"fixture waiting"}}\n'
    while [ -f .hold-run ]; do
        if [ -f .fixture-report ]; then
            cat .fixture-report
            rm .fixture-report
        fi
        /bin/sleep 0.02
    done
    printf '{"type":"item.completed","item":{"type":"agent_message","text":"Prior fixture reply."}}\n'
    printf '{"type":"turn.completed"}\n'
    exit
fi
[ "$2" = resume ] && [ -f "exchange.$3" ] || exit 2
stty -echo
printf '%s\n' "$$" >> "$3.pid"
printf 'codex READY %s\n' "$3"
cat "exchange.$3"
while IFS= read -r line; do
    case "$line" in
        history)
            printf 'SCROLLBACK START\n'
            n=0
            while [ "$n" -lt 70 ]; do
                printf 'history row %s\n' "$n"
                n=$((n + 1))
            done
            ;;
        deferred)
            printf 'WAITING FOR RELEASE\n'
            while [ ! -f .release ]; do /bin/sleep 0.02; done
            ;;
    esac
    printf 'codex REPLY=%s\n' "$line"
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

fn card_text(ctx: &UiContext, app: &mut App, label: &str) -> bool {
    find_text(&frame(ctx, app, Vec::new()), label).is_some()
}

fn wait_for_run_session(ctx: &UiContext, app: &mut App, fixture: &Fixture, task_id: &str) {
    wait_card(ctx, app, "Stop");
    wait_for(ctx, app, "provider session recorded", |_| {
        fixture
            .execution(task_id)
            .lead
            .is_some_and(|lead| lead.session_id.is_some())
    });
}

fn assert_compact_task_card(ctx: &UiContext, app: &mut App) {
    let output = frame(ctx, app, Vec::new());
    assert!(
        find_text_matching(&output, |text| text.starts_with("Codex · ")
            || text.starts_with("Claude Code · ")
            || matches!(
                text,
                "Waiting for output…" | "No output recorded." | "Codex turn finished."
            )
            || text.contains("fixture waiting")
            || text.contains("Prior fixture reply."))
        .is_none()
    );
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

fn submit(ctx: &UiContext, app: &mut App, prompt: &str) {
    wait_card(ctx, app, "Enter a prompt for Codex");
    frame(ctx, app, Vec::new());
    click(ctx, app, "Enter a prompt for Codex");
    frame(ctx, app, vec![Event::Text(prompt.into())]);
    click(ctx, app, "Run");
}

#[test]
fn title_only_task_opens_and_reuses_each_manual_provider() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Manual check");
    assert!(task.objective.is_empty());
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Manual check");
    assert!(!card_text(&ctx, &mut app, "Open agent session"));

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
fn autonomous_run_hides_manual_launchers_and_keeps_its_session_accessible() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Run check");
    fs::write(fixture.repo.join(".hold-run"), "").expect("hold the fixture provider");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Run check");
    let idle = task_face(&frame(&ctx, &mut app, Vec::new()), &task.title).fill;
    assert!(
        idle.r() < 150 && idle.r() == idle.g() && idle.r() == idle.b() && idle.a() < 255,
        "the unstarted tile has a darker translucent gray face"
    );
    submit(&ctx, &mut app, "Background exchange only");
    let deadline = Instant::now() + Duration::from_secs(8);
    let running = loop {
        let fill = task_face(&frame(&ctx, &mut app, Vec::new()), &task.title).fill;
        if fill.g() > fill.r() && fill.g() > fill.b() {
            break fill;
        }
        assert!(
            Instant::now() < deadline,
            "the live run never painted green"
        );
        std::thread::sleep(Duration::from_millis(15));
    };
    wait_for_run_session(&ctx, &mut app, &fixture, &task.id);
    let run = fixture.execution(&task.id);
    assert_ne!(running, idle);
    assert!(!card_text(&ctx, &mut app, "Open agent session"));

    assert!(!card_text(&ctx, &mut app, "Open Codex"));
    assert!(!card_text(&ctx, &mut app, "Open Claude Code"));

    fs::remove_file(fixture.repo.join(".hold-run")).expect("finish the provider");
    wait_card(&ctx, &mut app, "Open agent session");
    let finished = task_face(&frame(&ctx, &mut app, Vec::new()), &task.title).fill;
    assert_ne!(finished, idle, "a finished run is not an unstarted task");
    assert_ne!(finished, running, "a finished run is no longer running");
    assert_eq!(fixture.saved(&task.id).status, TodoStatus::Todo);
    assert!(!card_text(&ctx, &mut app, "Open Codex"));
    assert!(!card_text(&ctx, &mut app, "Open Claude Code"));
    click(&ctx, &mut app, "Open agent session");
    wait_for(&ctx, &mut app, "exact background exchange", |app| {
        contains(app, &task.id, &run.id, "Background exchange only")
            && contains(app, &task.id, &run.id, "Prior fixture reply.")
    });
    let session = fixture
        .execution(&task.id)
        .lead
        .expect("lead")
        .session_id
        .expect("session ID");
    let resumed = fixture.pid(&session);
    click(&ctx, &mut app, "Close terminal");
    assert_eq!(test_kill_process(resumed), Err(rustix::io::Errno::SRCH));
}

#[test]
fn an_existing_manual_terminal_can_be_shown_after_an_autonomous_run() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Existing terminal");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Existing terminal");
    wait_card(&ctx, &mut app, "Open Codex");
    click(&ctx, &mut app, "Open Codex");
    wait_for(&ctx, &mut app, "manual Codex ready", |app| {
        manual_contains(app, &task.id, Provider::Codex, "manual codex READY")
    });
    let pid = fixture.pid("codex-manual");
    click(&ctx, &mut app, "Hide");
    submit(&ctx, &mut app, "Background exchange");
    wait_card(&ctx, &mut app, "Open agent session");
    assert!(!card_text(&ctx, &mut app, "Open Codex"));
    click(&ctx, &mut app, "Show Codex terminal");
    assert_eq!(fixture.pid("codex-manual"), pid);
    click(&ctx, &mut app, "Close terminal");
    assert_eq!(test_kill_process(pid), Err(rustix::io::Errno::SRCH));
    assert!(!card_text(&ctx, &mut app, "Show Codex terminal"));
    assert!(!card_text(&ctx, &mut app, "Open Codex"));
}

#[test]
fn task_card_reconnects_and_resumes_without_showing_transcript_or_session_status() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Check a patch");
    fs::write(fixture.repo.join(".hold-run"), "").expect("hold the fixture provider");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Check a patch");
    wait_card(&ctx, &mut app, "Run");
    submit(&ctx, &mut app, MARKER);
    wait_for_run_session(&ctx, &mut app, &fixture, &task.id);
    assert!(card_text(&ctx, &mut app, "Stop"));
    assert!(!card_text(&ctx, &mut app, "Open agent session"));

    let run = fixture.execution(&task.id);
    let mut report = Vec::new();
    crate::core::task_report::write_record(
        &mut report,
        uuid::Uuid::parse_str(&run.id).expect("run UUID"),
        crate::core::task_report::Status::Blocked("Which output format do you want?".into()),
    )
    .expect("encode fixture report");
    let report_event = serde_json::json!({
        "type":"item.completed",
        "item":{"type":"command_execution","exit_code":0,"status":"completed",
                "aggregated_output":String::from_utf8(report).expect("encoded report output")},
    });
    let pending_report = fixture.repo.join(".pending-report");
    fs::write(&pending_report, format!("{report_event}\n")).expect("write fixture tool output");
    fs::rename(pending_report, fixture.repo.join(".fixture-report"))
        .expect("publish fixture tool output");
    wait_card(&ctx, &mut app, "Task status · Waiting on you");
    wait_card(&ctx, &mut app, "Which output format do you want?");
    assert_compact_task_card(&ctx, &mut app);
    let process = run.process.as_ref().expect("running provider PID");
    let pid = Pid::from_raw(process.pid as i32).expect("test process ID");
    drop(app);
    assert!(
        test_kill_process(pid).is_ok(),
        "closing the desktop leaves the provider running"
    );

    let ctx = UiContext::default();
    let mut reopened = fixture.app(&ctx);
    click(&ctx, &mut reopened, "Check a patch");
    wait_card(&ctx, &mut reopened, "Stop");
    assert_compact_task_card(&ctx, &mut reopened);
    assert!(!card_text(&ctx, &mut reopened, "Open agent session"));
    assert_eq!(fixture.execution(&task.id).process.as_ref(), Some(process));

    fs::remove_file(fixture.repo.join(".hold-run")).expect("finish the provider");
    wait_card(&ctx, &mut reopened, "Open agent session");
    assert_compact_task_card(&ctx, &mut reopened);
    assert!(card_text(&ctx, &mut reopened, "Task status · Blocked"));
    assert!(card_text(
        &ctx,
        &mut reopened,
        "Which output format do you want?"
    ));
    click(&ctx, &mut reopened, "Open agent session");
    wait_for(&ctx, &mut reopened, "resumed exchange", |app| {
        contains(app, &task.id, &run.id, MARKER)
            && contains(app, &task.id, &run.id, "Prior fixture reply.")
    });
    let finished = fixture.execution(&task.id);
    let session_id = finished
        .lead
        .expect("saved provider")
        .session_id
        .expect("saved session ID");
    let ResponseBody::Executions { executions, .. } = fixture.request(Operation::GetExecutions {
        id: task.id.clone(),
        after: None,
    }) else {
        panic!("expected executions")
    };
    let resumed = executions
        .iter()
        .find(|child| child.parent_execution_id.as_ref() == Some(&run.id))
        .expect("linked resume");
    assert_eq!(
        resumed.lead.as_ref().unwrap().session_id.as_ref(),
        Some(&session_id)
    );
    let terminal_pid = fixture.pid(&session_id);
    assert!(test_kill_process(terminal_pid).is_ok());
    assert_eq!(fixture.saved(&task.id).status, TodoStatus::Todo);

    input(&ctx, &mut reopened, "history");
    wait_for(&ctx, &mut reopened, "scrollback output", |app| {
        contains(app, &task.id, &run.id, "codex REPLY=history")
    });
    frame(
        &ctx,
        &mut reopened,
        vec![Event::PointerMoved(Pos2::new(900.0, 560.0))],
    );
    frame(
        &ctx,
        &mut reopened,
        vec![Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0.0, 2000.0),
            modifiers: Modifiers::NONE,
        }],
    );
    assert!(contains(&reopened, &task.id, &run.id, "SCROLLBACK START"));

    click(&ctx, &mut reopened, "Close terminal");
    assert_eq!(
        test_kill_process(terminal_pid),
        Err(rustix::io::Errno::SRCH)
    );
}

#[test]
fn a_new_run_on_the_same_task_opens_its_own_terminal() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Repeatable check");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Repeatable check");
    submit(&ctx, &mut app, "First exchange");
    wait_card(&ctx, &mut app, "Open agent session");
    let first = fixture.execution(&task.id);
    click(&ctx, &mut app, "Open agent session");
    wait_for(&ctx, &mut app, "first resumed exchange", |app| {
        contains(app, &task.id, &first.id, "First exchange")
    });
    click(&ctx, &mut app, "Hide");

    submit(&ctx, &mut app, "Second exchange");
    wait_card(&ctx, &mut app, "Open agent session");
    let second = fixture.execution(&task.id);
    assert_ne!(first.id, second.id);
    click(&ctx, &mut app, "Open agent session");
    wait_for(&ctx, &mut app, "second resumed exchange", |app| {
        contains(app, &task.id, &second.id, "Second exchange")
    });
    assert!(!contains(&app, &task.id, &second.id, "First exchange"));
    click(&ctx, &mut app, "Hide");
    let old_session = first
        .lead
        .expect("lead provider")
        .session_id
        .expect("old session");
    let old_pid = fixture.pid(&old_session);
    assert!(
        test_kill_process(old_pid).is_ok(),
        "hiding keeps the earlier terminal alive"
    );
    click(&ctx, &mut app, "Show earlier terminal");
    assert!(app.terminals.shown());
    assert!(contains(&app, &task.id, &first.id, "First exchange"));
    assert_eq!(fixture.pid(&old_session), old_pid);
    click(&ctx, &mut app, "Hide");
    click(&ctx, &mut app, "Close earlier terminal");
    assert_eq!(test_kill_process(old_pid), Err(rustix::io::Errno::SRCH));
    assert!(!card_text(&ctx, &mut app, "Show earlier terminal"));
}

#[test]
fn reported_file_opens_and_returns_to_its_own_neovim_terminal() {
    use std::num::NonZeroU32;
    use std::process::Command;

    const PROBE: &str = "MENDA_TEST_REPORTED_FILE_PTY";
    const TEST: &str =
        "app::tests::terminal_tests::reported_file_opens_and_returns_to_its_own_neovim_terminal";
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
            .args(["--exact", TEST])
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

    let fixture = Fixture::new();
    let worktree = fixture._directory.path().join("Linked worktree");
    let linked = Command::new("git")
        .current_dir(&fixture.repo)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "worktree",
            "add",
            "--detach",
        ])
        .arg(&worktree)
        .output()
        .expect("fixture linked worktree");
    assert!(
        linked.status.success(),
        "{}",
        String::from_utf8_lossy(&linked.stderr)
    );
    let worktree = worktree.canonicalize().expect("canonical worktree");
    let relative = "Example report.txt";
    let file = worktree.join(relative);
    fs::write(&file, "one\ntwo\nthree\nfour\nfive\nsix\nseven\n").expect("file to open");

    let task = fixture.task(fixture.project(), "Find the file");
    fs::write(fixture.repo.join(".hold-run"), "").expect("hold the fixture provider");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Find the file");
    submit(&ctx, &mut app, "Find the report");
    wait_for_run_session(&ctx, &mut app, &fixture, &task.id);
    let run = fixture.execution(&task.id);
    let mut report = Vec::new();
    crate::core::task_report::write_record(
        &mut report,
        uuid::Uuid::parse_str(&run.id).expect("run UUID"),
        crate::core::task_report::Report::Output(crate::core::task_output::Output::File(
            crate::core::task_output::FileOutput::discover(&file, NonZeroU32::new(7))
                .expect("file output"),
        )),
    )
    .expect("encode output report");
    let event = serde_json::json!({
        "type":"item.completed",
        "item":{"type":"command_execution","exit_code":0,"status":"completed",
                "aggregated_output":String::from_utf8(report).expect("encoded output report")},
    });
    let pending = fixture.repo.join(".pending-report");
    fs::write(&pending, format!("{event}\n")).expect("write command result");
    fs::rename(pending, fixture.repo.join(".fixture-report")).expect("publish command result");
    wait_card(&ctx, &mut app, "File · Example report.txt:7");

    click(&ctx, &mut app, "Open in Neovim");
    wait_card(&ctx, &mut app, "Neovim · editor open");
    wait_for(&ctx, &mut app, "editor program started", |_| {
        worktree.join(".fixture-editor-pid").exists()
    });
    let argv = fs::read_to_string(worktree.join(".fixture-editor-argv")).expect("editor argv");
    assert_eq!(
        argv.lines().collect::<Vec<_>>(),
        [
            worktree.to_str().expect("UTF-8 fixture"),
            "+7",
            "--",
            relative
        ]
    );
    let initial = fs::read_to_string(worktree.join(".fixture-editor-pid")).expect("editor PID");
    let pid = Pid::from_raw(initial.trim().parse().expect("numeric PID")).expect("positive PID");
    assert!(test_kill_process(pid).is_ok(), "the fixture editor is open");

    click(&ctx, &mut app, "Hide");
    wait_card(&ctx, &mut app, "Show Neovim");
    click(&ctx, &mut app, "Show Neovim");
    wait_card(&ctx, &mut app, "Neovim · editor open");
    assert_eq!(
        fs::read_to_string(worktree.join(".fixture-editor-pid")).expect("saved process"),
        initial,
        "show the existing editor instead of starting a new one"
    );
    click(&ctx, &mut app, "Close terminal");
    assert_eq!(test_kill_process(pid), Err(rustix::io::Errno::SRCH));

    let outside = fixture._directory.path().join("outside.txt");
    fs::write(&outside, "outside").expect("outside fixture");
    fs::remove_file(&file).expect("replace reported file");
    std::os::unix::fs::symlink(outside, &file).expect("point reported path outside the worktree");
    wait_card(&ctx, &mut app, "Open in Neovim");
    click(&ctx, &mut app, "Open in Neovim");
    wait_card_matching(&ctx, &mut app, "visible stale path error", |text| {
        text.starts_with("Cannot open the reported file.")
    });
    assert_eq!(
        fs::read_to_string(worktree.join(".fixture-editor-pid")).expect("saved process"),
        initial,
        "the stale path did not start an editor"
    );
    fs::remove_file(fixture.repo.join(".hold-run")).expect("release the fixture provider");
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires codex sandbox and a built menda binary"]
fn real_workspace_sandbox_delivers_an_interactive_report() {
    let fixture = Fixture::new();
    let exe = std::env::current_exe().unwrap();
    let frontend = exe.parent().unwrap().parent().unwrap().join("menda");
    fs::write(
        fixture.repo.join(".sandbox-probe"),
        frontend.to_str().unwrap(),
    )
    .unwrap();
    let task = fixture.task(fixture.project(), "Probe status");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Probe status");
    click(&ctx, &mut app, "Open Codex");
    wait_for(
        &ctx,
        &mut app,
        "sandboxed provider reported through CLI",
        |app| manual_contains(app, &task.id, Provider::Codex, "manual codex READY"),
    );
    assert_eq!(
        fixture.saved(&task.id).task_report.unwrap().status,
        crate::core::task_report::Status::Blocked("Sandbox report delivered".into())
    );
}

#[test]
fn a_lost_run_shows_retries_and_reset_gives_a_clean_slate() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Lost run");
    let marker = fixture
        .repo
        .join(crate::runner::test_hooks::FAIL_OBSERVATION);
    fs::write(fixture.repo.join(".hold-run"), "").expect("hold the fixture provider");
    // A 200 ms base delay gives up after about 3 seconds.
    fs::write(&marker, "200").expect("fail process observation");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Lost run");
    submit(&ctx, &mut app, "Work until the connection fails");
    wait_card_matching(&ctx, &mut app, "retrying", |text| {
        text.starts_with("Connection to the agent was lost. Retrying (") && text.ends_with("/5)…")
    });
    wait_card(
        &ctx,
        &mut app,
        "Connection to the agent was lost. Stopping the agent…",
    );
    wait_card(
        &ctx,
        &mut app,
        "Connection to the agent was lost. Menda could not confirm that the agent stopped.",
    );
    let run = fixture.execution(&task.id);
    assert_eq!(run.observation_failures, 5);
    assert!(!run.phase.stopped());
    assert!(!card_text(&ctx, &mut app, "Open agent session"));
    assert!(!card_text(&ctx, &mut app, "Open Codex"));

    click(&ctx, &mut app, "Reset");
    let workspace = fixture.repo.display().to_string();
    wait_card_matching(&ctx, &mut app, "confirmation", |text| {
        text.starts_with("Reset stashes all uncommitted changes in ")
            && text.contains(&workspace)
            && text.contains("does not clean Git worktrees")
    });
    click(&ctx, &mut app, "Cancel");
    wait_card(&ctx, &mut app, "Reset");
    assert!(!card_text(&ctx, &mut app, "Confirm reset"));

    click(&ctx, &mut app, "Reset");
    wait_card(&ctx, &mut app, "Confirm reset");
    click(&ctx, &mut app, "Confirm reset");
    wait_card_matching(&ctx, &mut app, "refusal", |text| {
        text.starts_with("Menda could not check the agent's processes")
    });
    assert!(!fixture.execution(&task.id).phase.stopped());

    fs::remove_file(&marker).expect("restore process observation");
    fs::remove_file(fixture.repo.join(".hold-run")).expect("release later runs");
    // Reset also saves the user's own uncommitted changes.
    fs::write(fixture.repo.join("user-notes.txt"), "mine\n").expect("user change");
    click(&ctx, &mut app, "Reset");
    wait_card(&ctx, &mut app, "Confirm reset");
    click(&ctx, &mut app, "Confirm reset");
    let outcome = std::cell::RefCell::new(None);
    wait_card_matching(&ctx, &mut app, "Reset result", |text| {
        let done = text.starts_with("Run reset.")
            || text.starts_with("Reset could not")
            || text.starts_with("Processes in the agent's process group")
            || text.starts_with("Menda could not check");
        if done {
            outcome.replace(Some(text.to_owned()));
        }
        done
    });
    let outcome = outcome.into_inner().expect("Reset result text");
    assert!(
        outcome.starts_with("Run reset. Changes saved in stash \"menda reset "),
        "{outcome}"
    );
    assert!(!fixture.repo.join("user-notes.txt").exists());
    let saved = fixture.execution(&task.id);
    assert!(saved.phase.stopped());
    assert!(saved.reset.is_some());
    assert!(!card_text(&ctx, &mut app, "Reset"));
    assert!(!card_text(&ctx, &mut app, "Open agent session"));
    assert!(card_text(&ctx, &mut app, "Open Codex"));
    let stashes = std::process::Command::new("git")
        .current_dir(&fixture.repo)
        .args(["stash", "list"])
        .output()
        .expect("list stashes");
    assert!(String::from_utf8_lossy(&stashes.stdout).contains(&format!("menda reset {}", run.id)));

    submit(&ctx, &mut app, "Start again");
    wait_for(&ctx, &mut app, "a new run", |_| {
        fixture.execution(&task.id).id != run.id
    });
}
