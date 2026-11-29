//! Exercise the desktop terminal against a real daemon and local test programs.

use std::os::unix::fs::PermissionsExt;
use std::thread::JoinHandle;

use eframe::egui::MouseWheelUnit;
use rustix::process::{Pid, test_kill_process};

use super::*;
use crate::core::models::TodoStatus;

const LINKED_CODEX_ID: &str = "689422be-c4fa-4672-8ce7-60670ab00aa9";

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
                claude.display()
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

    fn argument_log(&self, agent: &str) -> Vec<String> {
        let log = fs::read_to_string(self.repo.join(format!("{agent}.argv")))
            .expect("test program recorded its argv");
        log.lines().map(str::to_owned).collect()
    }

    fn pid(&self, agent: &str) -> Pid {
        let log = fs::read_to_string(self.repo.join(format!("{agent}.pid")))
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
        format!(
            r#"#!/bin/sh
stty -echo
printf '%s\n' "$$" >> "{name}.pid"
for arg do printf '%s\n' "$arg"; done > "{name}.argv"
printf '{name} READY\n'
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
    printf '{name} REPLY=%s\n' "$line"
done
"#
        ),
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

fn contains(app: &App, key: &str, text: &str) -> bool {
    app.terminals
        .test_text(key)
        .is_some_and(|contents| contents.contains(text))
}

#[test]
fn a_new_task_keeps_its_terminal_and_scrollback_when_hidden_and_reindexed() {
    let fixture = Fixture::new();
    let old_task = fixture.task(fixture.project(), "Older task");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    frame(&ctx, &mut app, Vec::new());

    click_at(&ctx, &mut app, Pos2::new(600.0, 472.0));
    click(&ctx, &mut app, "Add task");
    frame(&ctx, &mut app, vec![Event::Text("Survey route".into())]);
    click(&ctx, &mut app, "Create task");
    wait_for(&ctx, &mut app, "saved task on the chosen reserve", |app| {
        app.map
            .world
            .tiles
            .get(&(0, 1))
            .is_some_and(|tile| tile.task == Some(1))
    });
    let key = app
        .map
        .selected_task_id()
        .expect("the new task is selected")
        .to_owned();
    let id = &key;

    click(&ctx, &mut app, "Open Codex");
    wait_for(&ctx, &mut app, "terminal launch", |app| {
        contains(app, &key, "codex READY")
    });
    assert!(app.terminals.shown());
    let pid = fixture.pid("codex");

    input(&ctx, &mut app, "history");
    wait_for(&ctx, &mut app, "history output", |app| {
        contains(app, &key, "codex REPLY=history")
    });
    assert!(
        !contains(&app, &key, "SCROLLBACK START"),
        "earlier output is outside the viewport"
    );

    input(&ctx, &mut app, "deferred");
    wait_for(&ctx, &mut app, "local input", |app| {
        contains(app, &key, "WAITING FOR RELEASE")
    });
    escape(&ctx, &mut app, Modifiers::SHIFT);
    assert!(!app.terminals.shown(), "Shift+Escape hides the pane");
    assert!(
        test_kill_process(pid).is_ok(),
        "the hidden pane still owns the child"
    );
    assert!(matches!(
        fixture.request(Operation::DeleteTodo {
            id: old_task.id,
            expected_revision: old_task.revision
        }),
        ResponseBody::Deleted { .. }
    ));
    wait_for(&ctx, &mut app, "task indices compacted", |app| {
        app.map
            .world
            .tiles
            .get(&(0, 1))
            .is_some_and(|tile| tile.task == Some(0))
    });

    fs::write(fixture.repo.join(".release"), "").expect("allow local output while hidden");
    wait_for(&ctx, &mut app, "hidden output", |app| {
        contains(app, &key, "codex REPLY=deferred")
    });
    click(&ctx, &mut app, "Survey route");
    click(&ctx, &mut app, "Show terminal");
    assert!(app.terminals.shown());
    assert_eq!(fixture.pid("codex"), pid);

    frame(
        &ctx,
        &mut app,
        vec![Event::PointerMoved(Pos2::new(900.0, 560.0))],
    );
    frame(
        &ctx,
        &mut app,
        vec![Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0.0, 2000.0),
            modifiers: Modifiers::NONE,
        }],
    );
    assert!(
        contains(&app, &key, "SCROLLBACK START"),
        "reopen keeps scrollback, not just visible output"
    );
    input(&ctx, &mut app, "after reopen");
    wait_for(&ctx, &mut app, "input after reopening", |app| {
        contains(app, &key, "codex REPLY=after reopen")
    });
    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(
        app.terminals.shown(),
        "focused terminal receives plain Escape"
    );

    let ResponseBody::Todo { todo, .. } = fixture.request(Operation::GetTodo { id: id.clone() })
    else {
        panic!("expected persisted task");
    };
    assert_eq!(
        todo.status,
        TodoStatus::Todo,
        "local terminal does not start a supervised run"
    );
    let ResponseBody::MainSession { session_id, .. } =
        fixture.request(Operation::GetMainSession { id: id.clone() })
    else {
        panic!("expected main session metadata");
    };
    assert_eq!(session_id, None, "launch does not link a session");

    click(&ctx, &mut app, "Close terminal");
    assert!(!app.terminals.shown());
    assert_eq!(
        test_kill_process(pid),
        Err(rustix::io::Errno::SRCH),
        "close reaps the test program"
    );
}

#[test]
fn linked_codex_uses_resume_but_claude_starts_without_resume_and_quit_reaps_it() {
    let fixture = Fixture::new();
    let task = fixture.task(fixture.project(), "Saved session");
    let ResponseBody::MainSession {
        workspace,
        revision,
        ..
    } = fixture.request(Operation::GetMainSession {
        id: task.id.clone(),
    })
    else {
        panic!("expected fixture checkout");
    };
    assert_eq!(workspace.path, fixture.repo);
    assert!(matches!(
        fixture.request(Operation::BindMainSession {
            id: task.id.clone(),
            expected_revision: revision,
            workspace,
            session_id: LINKED_CODEX_ID.into(),
        }),
        ResponseBody::MainSession { .. }
    ));

    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    let key = &task.id;
    click(&ctx, &mut app, "Saved session");
    click(&ctx, &mut app, "Open Codex");
    wait_for(&ctx, &mut app, "linked Codex fixture", |app| {
        contains(app, key, "codex READY")
    });
    assert_eq!(
        fixture.argument_log("codex"),
        [
            "resume",
            LINKED_CODEX_ID,
            "--no-daemon",
            "--sandbox",
            "read-only",
            "--ask-for-approval",
            "never",
            "--disable",
            "hooks",
            "--disable",
            "apps",
            "--disable",
            "plugins",
            "--disable",
            "multi_agent"
        ]
    );
    let codex = fixture.pid("codex");
    click(&ctx, &mut app, "Close terminal");
    assert_eq!(test_kill_process(codex), Err(rustix::io::Errno::SRCH));

    click(&ctx, &mut app, "Open Claude Code");
    wait_for(&ctx, &mut app, "Claude Code fixture", |app| {
        contains(app, key, "claude READY")
    });
    assert!(
        fixture.argument_log("claude").is_empty(),
        "the Codex link does not change the Claude command"
    );
    input(&ctx, &mut app, "test Claude");
    wait_for(&ctx, &mut app, "Claude input", |app| {
        contains(app, key, "claude REPLY=test Claude")
    });
    let claude = fixture.pid("claude");
    click(&ctx, &mut app, "Hide");
    assert!(!app.terminals.shown());
    assert!(test_kill_process(claude).is_ok());
    let ResponseBody::MainSession { session_id, .. } =
        fixture.request(Operation::GetMainSession { id: task.id })
    else {
        panic!("expected persisted link");
    };
    assert_eq!(session_id.as_deref(), Some(LINKED_CODEX_ID));
    drop(app);
    assert_eq!(
        test_kill_process(claude),
        Err(rustix::io::Errno::SRCH),
        "app exit reaps a hidden child"
    );
}
