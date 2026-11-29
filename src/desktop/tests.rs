//! Exercise the real egui input path and Alacritty PTY with local test agents.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui::{Event, FullOutput, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};

use super::*;

fn frame(ctx: &UiContext, app: &mut App, events: Vec<Event>) -> FullOutput {
    frame_at(ctx, app, events, None)
}

fn frame_at(ctx: &UiContext, app: &mut App, events: Vec<Event>, time: Option<f64>) -> FullOutput {
    ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 810.0))),
            events,
            time,
            ..Default::default()
        },
        |ctx| app.draw(ctx),
    )
}

fn text_position(output: &FullOutput, label: &str) -> Pos2 {
    fn find(shape: &Shape, label: &str) -> Option<Pos2> {
        match shape {
            Shape::Text(text) if text.galley.text() == label => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            Shape::Vec(children) => children.iter().find_map(|shape| find(shape, label)),
            _ => None,
        }
    }

    output
        .shapes
        .iter()
        .find_map(|value| find(&value.shape, label))
        .unwrap_or_else(|| panic!("could not find {label:?} in the displayed frame"))
}

fn click(ctx: &UiContext, app: &mut App, label: &str) {
    let out = frame(ctx, app, Vec::new());
    click_at(ctx, app, text_position(&out, label));
}

fn click_at(ctx: &UiContext, app: &mut App, pos: Pos2) {
    frame(ctx, app, vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        frame(
            ctx,
            app,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }],
        );
    }
    frame(ctx, app, Vec::new());
}

fn wait_for(ctx: &UiContext, app: &mut App, label: &str, done: impl Fn(&App) -> bool) {
    let until = Instant::now() + Duration::from_secs(8);
    while Instant::now() < until {
        frame(ctx, app, Vec::new());
        if done(app) {
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    panic!(
        "timed out waiting for {label}; selected {:?}, shown {:?}, error {:?}, form {:?}",
        app.selected,
        app.shown,
        app.error,
        app.form.as_ref().map(Form::test_save_state)
    );
}

fn fixture(path: &Path, name: &str) -> PathBuf {
    let command = path.join(name);
    fs::write(
        &command,
        format!("#!/bin/sh\nstty -echo\nprintf '{name} READY\\n'\nwhile IFS= read -r line; do\n  printf 'WORKING\\n'\n  if [ \"$line\" = 'first instruction' ]; then\n    while [ ! -f .release-turn ]; do sleep 0.02; done\n  fi\n  printf '{name} REPLY:%s\\n' \"$line\"\ndone\n"),
    ).expect("write local agent fixture");
    fs::set_permissions(&command, fs::Permissions::from_mode(0o700))
        .expect("make local agent executable");
    command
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

fn escape(ctx: &UiContext, app: &mut App, modifiers: Modifiers) {
    frame(
        ctx,
        app,
        vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }],
    );
    frame(ctx, app, Vec::new());
}

fn contains(app: &App, index: usize, want: &str) -> bool {
    app.sessions[index]
        .as_ref()
        .is_some_and(|session| session.terminal.test_text().contains(want))
}

#[test]
fn a_selected_reserve_stays_filled_after_the_pointer_leaves() {
    fn filled_at(output: &FullOutput, point: Pos2) -> bool {
        output.shapes.iter().any(|shape| match &shape.shape {
            Shape::Path(path) if path.points.len() == 6 && path.fill != Color32::TRANSPARENT => {
                Rect::from_points(&path.points).center().distance(point) < 1.0
            }
            _ => false,
        })
    }

    let mut app = App::new(
        World::demo(PathBuf::from(".")),
        Config::defaults(Path::new(".")),
        None,
    );
    let ctx = UiContext::default();
    let reserve = Pos2::new(600.0, 472.0);
    let away = Pos2::new(240.0, 600.0);
    let first = frame(&ctx, &mut app, vec![Event::PointerMoved(away)]);
    let zoom = text_position(&first, "Zoom 100%");
    assert!(
        zoom.x < 120.0 && zoom.y > 750.0,
        "zoom readout is in the bottom left"
    );
    assert!(
        !filled_at(&first, reserve),
        "inactive reserves stay unfilled"
    );

    click_at(&ctx, &mut app, reserve);
    let selected = frame(&ctx, &mut app, vec![Event::PointerMoved(away)]);
    assert_eq!(app.selected, Some((0, 1)), "reserve remains selected");
    assert!(
        filled_at(&selected, reserve),
        "selection retains its territory fill"
    );

    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(
        !filled_at(&frame(&ctx, &mut app, Vec::new()), reserve),
        "dismissal restores the dashed boundary"
    );
}

#[test]
fn hex_click_opens_both_agents_and_hiding_preserves_the_live_terminal() {
    let dir = tempfile::tempdir().expect("private desktop test directory");
    let mut config = Config::defaults(dir.path());
    config.codex.command = fixture(dir.path(), "CODEX");
    config.claude.command = fixture(dir.path(), "CLAUDE");
    let mut app = App::new(World::demo(dir.path().to_owned()), config, None);
    let ctx = UiContext::default();

    click(&ctx, &mut app, "Plan route");
    let codex = app
        .selected_task()
        .expect("click selects the first task hex");
    escape(&ctx, &mut app, Modifiers::NONE);
    assert_eq!(app.selected, None, "Escape dismisses the map card");
    click(&ctx, &mut app, "Plan route");
    click(&ctx, &mut app, "Open Codex");
    wait_for(&ctx, &mut app, "Codex startup", |app| {
        app.shown == Some(codex) && contains(app, codex, "CODEX READY")
    });
    input(&ctx, &mut app, "first instruction");
    wait_for(&ctx, &mut app, "fixture turn start", |app| {
        contains(app, codex, "WORKING")
    });
    escape(&ctx, &mut app, Modifiers::SHIFT);
    assert_eq!(app.shown, None, "Shift+Escape hides the terminal panel");
    assert_eq!(app.selected, None, "no task card remains");
    assert!(
        !app.sessions[codex]
            .as_ref()
            .expect("hidden session stays owned")
            .terminal
            .ended()
    );
    assert!(!contains(&app, codex, "CODEX REPLY:first instruction"));
    fs::write(dir.path().join(".release-turn"), b"").expect("release the turn after hiding");
    wait_for(&ctx, &mut app, "output while hidden", |app| {
        contains(app, codex, "CODEX REPLY:first instruction")
    });
    click(&ctx, &mut app, "Plan route");
    click(&ctx, &mut app, "Show terminal");
    assert_eq!(
        app.shown,
        Some(codex),
        "reopen must select the original terminal"
    );
    input(&ctx, &mut app, "follow-up");
    wait_for(&ctx, &mut app, "Codex follow-up", |app| {
        contains(app, codex, "CODEX REPLY:follow-up")
    });

    click(&ctx, &mut app, "Survey orchard");
    let claude = app.selected_task().expect("click selects another task hex");
    assert_ne!(claude, codex);
    assert_eq!(
        app.shown,
        Some(codex),
        "clicking another hex must not redirect input"
    );
    click(&ctx, &mut app, "Hide");
    click(&ctx, &mut app, "Open Claude Code");
    wait_for(&ctx, &mut app, "Claude startup", |app| {
        app.shown == Some(claude) && contains(app, claude, "CLAUDE READY")
    });
    input(&ctx, &mut app, "second task");
    wait_for(&ctx, &mut app, "Claude reply", |app| {
        contains(app, claude, "CLAUDE REPLY:second task")
    });
    assert!(
        !contains(&app, codex, "second task"),
        "input must only reach the visible terminal"
    );
    escape(&ctx, &mut app, Modifiers::NONE);
    assert_eq!(
        app.shown,
        Some(claude),
        "the focused terminal keeps plain Escape"
    );
}

fn fixture_repository(repo: &Path) {
    fs::create_dir(repo).expect("fixture repository");
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .current_dir(repo)
            .args(args)
            .status()
            .expect("run fixture Git");
        assert!(status.success(), "fixture Git failed: {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "-c",
        "core.hooksPath=/dev/null",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "Initial",
    ]);
}

fn fixture_daemon(paths: AppPaths) -> std::thread::JoinHandle<Result<()>> {
    let socket = paths.socket();
    let daemon = std::thread::spawn(move || {
        runtime()
            .expect("daemon runtime")
            .block_on(crate::daemon::run(paths))
    });
    let until = Instant::now() + Duration::from_secs(5);
    while !socket.exists() {
        assert!(Instant::now() < until, "isolated daemon did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
    daemon
}

#[test]
fn create_project_at_clicked_hex_and_add_tasks_without_removing_a_terminal() {
    let dir = tempfile::tempdir().expect("private desktop creation test directory");
    let repo = dir.path().join("repo");
    fixture_repository(&repo);
    let paths = AppPaths::prepare(&dir.path().join("data")).expect("prepare fixture data");
    let mut config = Config::defaults(&paths.root);
    config.codex.command = fixture(dir.path(), "CODEX");
    let daemon = fixture_daemon(paths.clone());
    let mut app = App::new(
        World::saved(Vec::new(), Vec::new(), &[]),
        config,
        Some(paths.clone()),
    );
    let ctx = UiContext::default();
    frame(&ctx, &mut app, Vec::new());
    click_at(&ctx, &mut app, Pos2::new(600.0, 405.0));
    assert_eq!(app.selected, Some((0, 0)), "empty ground can be selected");
    click(&ctx, &mut app, "New project");
    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(
        app.form.is_none() && app.selected.is_none(),
        "Escape discards the unsaved form and closes the card"
    );
    click_at(&ctx, &mut app, Pos2::new(600.0, 405.0));
    click(&ctx, &mut app, "New project");
    let Draft::Project {
        repo: path, name, ..
    } = &mut app.form.as_mut().expect("project form").draft
    else {
        panic!("expected project draft");
    };
    *path = repo.to_string_lossy().into_owned();
    *name = "Observatory".into();
    click(&ctx, &mut app, "Create project");
    wait_for(&ctx, &mut app, "saved project", |app| {
        app.world.projects.len() == 1
    });
    assert_eq!(app.world.projects[0].anchor, (0, 0));

    fn save_task(ctx: &UiContext, app: &mut App, title_text: &str) {
        click(ctx, app, "Add task");
        let Draft::Task { title, .. } = &mut app.form.as_mut().expect("task form").draft else {
            panic!("expected task draft");
        };
        *title = title_text.into();
        click(ctx, app, "Create task");
    }
    save_task(&ctx, &mut app, "First task");
    wait_for(&ctx, &mut app, "first saved task", |app| {
        app.world.tasks.len() == 1
    });
    assert_eq!(app.selected, Some((0, 0)));
    click(&ctx, &mut app, "Open Codex");
    wait_for(&ctx, &mut app, "first task terminal", |app| {
        app.shown == Some(0) && contains(app, 0, "CODEX READY")
    });
    click(&ctx, &mut app, "Hide");
    assert_eq!(app.world.reserves.get(&(0, 1)), Some(&0));
    click_at(&ctx, &mut app, Pos2::new(600.0, 472.0));
    assert_eq!(
        app.selected,
        Some((0, 1)),
        "click the ground inside the reserved hex"
    );
    save_task(&ctx, &mut app, "Second task");
    wait_for(&ctx, &mut app, "second saved task", |app| {
        app.world.tasks.len() == 2
    });
    let (q, r) = app.selected.expect("new task selected");
    assert_eq!(
        (q, r),
        (0, 1),
        "placed on the selected reserve, not the default expansion"
    );
    assert!(
        app.world.tasks.iter().all(|task| task.objective.is_empty()),
        "title alone is sufficient"
    );
    assert!(
        contains(&app, 0, "CODEX READY"),
        "the existing terminal survived both map updates"
    );

    let runtime = runtime().expect("client runtime");
    let (persisted, _) = runtime
        .block_on(load(&paths))
        .expect("reload saved desktop world");
    assert_eq!(persisted.projects[0].name, "Observatory");
    assert_eq!(persisted.tasks.len(), 2);
    assert_eq!(
        persisted
            .tiles
            .get(&(q, r))
            .and_then(|tile| tile.task)
            .map(|index| persisted.tasks[index].title.as_str()),
        Some("Second task")
    );
    runtime
        .block_on(request(&paths, Operation::Shutdown))
        .expect("stop only the isolated daemon");
    daemon
        .join()
        .expect("join fixture daemon")
        .expect("fixture daemon result");
}

#[test]
fn large_demo_contains_twenty_connected_territories_and_both_count_limits() {
    let world = World::demo_large(PathBuf::from("/fixture"), 42);
    assert_eq!(world.projects.len(), 20);
    for kind in [
        activity::Kind::Idle,
        activity::Kind::Running,
        activity::Kind::Waiting,
        activity::Kind::Blocked,
        activity::Kind::Failed,
        activity::Kind::Completed,
        activity::Kind::Queued,
        activity::Kind::Cancelling,
        activity::Kind::Stopped,
    ] {
        assert!(
            world.tasks.iter().any(|task| task.activity.kind == kind),
            "large demo contains {kind:?}"
        );
    }
    let counts: Vec<_> = (0..world.projects.len())
        .map(|index| {
            world
                .tasks
                .iter()
                .filter(|task| task.project == index)
                .count()
        })
        .collect();
    assert!(counts.contains(&0) && counts.contains(&200));
    assert!(counts.iter().all(|&count| count <= 200));
    assert_eq!(
        world.tiles.len(),
        world.tasks.len() + counts.iter().filter(|&&count| count == 0).count()
    );
    let directions = [(1, 0), (0, 1), (-1, 1), (-1, 0), (0, -1), (1, -1)];
    for (index, project) in world.projects.iter().enumerate() {
        let mut seen = std::collections::HashSet::from([project.anchor]);
        let mut queue = vec![project.anchor];
        while let Some((q, r)) = queue.pop() {
            for (dq, dr) in directions {
                let next = (q + dq, r + dr);
                if world
                    .tiles
                    .get(&next)
                    .is_some_and(|tile| tile.project == index)
                    && seen.insert(next)
                {
                    queue.push(next);
                }
            }
        }
        assert_eq!(
            seen.len(),
            counts[index].max(1),
            "{} must stay connected",
            project.name
        );
    }
}

#[test]
fn running_tile_rises_and_settles_without_moving_other_tasks() {
    let mut app = App::new(
        World::demo(PathBuf::from(".")),
        Config::defaults(Path::new(".")),
        None,
    );
    app.world.tasks[0].activity = activity::Activity::demo(activity::Kind::Running);
    let ctx = UiContext::default();
    let low = frame_at(&ctx, &mut app, Vec::new(), Some(0.0));
    let high = frame_at(&ctx, &mut app, Vec::new(), Some(1.6));
    let low_again = frame_at(&ctx, &mut app, Vec::new(), Some(3.2));
    let height = |frame| text_position(frame, "Plan route").y;
    assert!(
        height(&low) - height(&high) >= 4.0,
        "the running face rises"
    );
    assert!(
        (height(&low) - height(&low_again)).abs() < 1.0,
        "the running face settles again"
    );
    assert_eq!(
        text_position(&low, "Build index"),
        text_position(&high, "Build index")
    );
    click_at(&ctx, &mut app, text_position(&low, "Plan route"));
    assert_eq!(app.selected, Some((0, 0)));
}

#[test]
fn live_map_follows_saved_running_and_clarification_states() {
    let dir = tempfile::tempdir().expect("private desktop activity test directory");
    let repo = dir.path().join("repo");
    fixture_repository(&repo);
    let paths = AppPaths::with_mode(
        &dir.path().join("data"),
        crate::core::models::ExecutionMode::Simulation,
    )
    .expect("prepare simulation data");
    let daemon = fixture_daemon(paths.clone());
    let runtime = runtime().expect("client runtime");
    let ResponseBody::Mutation { change, .. } = runtime
        .block_on(request(
            &paths,
            Operation::CreateTodo {
                draft: crate::ipc::TodoDraft {
                    title: "Fixture task".into(),
                    objective: "Verify status transitions".into(),
                    repo_path: repo.to_string_lossy().into_owned(),
                    base_branch: None,
                    acceptance: String::new(),
                },
            },
        ))
        .expect("save fixture task")
    else {
        panic!("expected created fixture")
    };
    let (world, config) = runtime.block_on(load(&paths)).expect("load saved desktop");
    let ctx = UiContext::default();
    let mut app = App::new(world, config, Some(paths.clone()));
    app.feed = Some(Feed::start(paths.clone(), ctx.clone()).expect("start status feed"));
    assert_eq!(app.world.tasks[0].activity.kind, activity::Kind::Idle);
    runtime
        .block_on(request(
            &paths,
            Operation::Start {
                id: change.todo.id,
                expected_revision: change.todo.revision,
                consent: false,
                scenario: crate::core::workflow::Scenario::Clarification,
                choice: Default::default(),
            },
        ))
        .expect("queue simulated task");
    wait_for(&ctx, &mut app, "live running status", |app| {
        app.world.tasks[0].activity.kind == activity::Kind::Running
    });
    wait_for(&ctx, &mut app, "live request for clarification", |app| {
        app.world.tasks[0].activity.kind == activity::Kind::Waiting
    });
    assert!(
        !app.world.tasks[0]
            .activity
            .detail
            .as_deref()
            .expect("clarification question")
            .is_empty()
    );
    drop(app);
    runtime
        .block_on(request(&paths, Operation::Shutdown))
        .expect("stop only the simulated daemon");
    daemon
        .join()
        .expect("join simulation daemon")
        .expect("simulation daemon result");
}
