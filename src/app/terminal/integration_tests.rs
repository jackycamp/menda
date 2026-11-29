//! Exercise the desktop terminal against a real daemon and local test programs.

use std::os::unix::fs::PermissionsExt;
use std::thread::JoinHandle;

use eframe::egui::MouseWheelUnit;
use rustix::process::{Pid, test_kill_process};

use super::*;
use crate::core::models::TodoStatus;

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
        let codex = program(directory.path());
        fs::write(
            paths.root.join("menda.conf"),
            format!("agent codex command \"{}\"\n", codex.display()),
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

fn program(directory: &Path) -> PathBuf {
    let file = directory.join("codex");
    fs::write(
        &file,
        r#"#!/bin/sh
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

fn card_text(ctx: &UiContext, app: &mut App, label: &str) -> bool {
    find_text(&frame(ctx, app, Vec::new()), label).is_some()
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
    click(ctx, app, "Enter a prompt for Codex");
    frame(ctx, app, vec![Event::Text(prompt.into())]);
    click(ctx, app, "Run");
}

#[test]
fn task_card_reconnects_to_live_output_then_resumes_the_exact_exchange() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Check a patch");
    fs::write(fixture.repo.join(".hold-run"), "").expect("hold the fixture provider");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    click(&ctx, &mut app, "Check a patch");
    wait_card(&ctx, &mut app, "Run");
    submit(&ctx, &mut app, MARKER);
    wait_card(&ctx, &mut app, "Codex · Running");
    wait_card(&ctx, &mut app, "$ fixture waiting\n");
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
    wait_card(&ctx, &mut app, "Task status · Blocked");
    wait_card(&ctx, &mut app, "Which output format do you want?");
    assert!(card_text(&ctx, &mut app, "Codex · Running"));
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
    wait_card(&ctx, &mut reopened, "Codex · Running");
    wait_card_matching(
        &ctx,
        &mut reopened,
        "fixture command in live output",
        |text| text.starts_with("$ fixture waiting\n"),
    );
    assert!(!card_text(&ctx, &mut reopened, "Open agent session"));
    assert_eq!(fixture.execution(&task.id).process.as_ref(), Some(process));

    fs::remove_file(fixture.repo.join(".hold-run")).expect("finish the provider");
    wait_card(&ctx, &mut reopened, "Codex · Finished");
    assert!(card_text(&ctx, &mut reopened, "Task status · Blocked"));
    assert!(card_text(
        &ctx,
        &mut reopened,
        "Which output format do you want?"
    ));
    wait_card(&ctx, &mut reopened, "Open agent session");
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
