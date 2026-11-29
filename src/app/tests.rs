//! Exercise map geometry and the egui input path.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{
    Event, FullOutput, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2,
};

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

fn find_text(output: &FullOutput, label: &str) -> Option<Pos2> {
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
}

fn text_position(output: &FullOutput, label: &str) -> Pos2 {
    find_text(output, label)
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

    let mut app = App::new(World::demo(PathBuf::from(".")), None);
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
    let mut app = App::new(World::demo(PathBuf::from(".")), None);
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

fn wait_for(ctx: &UiContext, app: &mut App, label: &str, done: impl Fn(&App) -> bool) {
    let until = Instant::now() + Duration::from_secs(8);
    while Instant::now() < until {
        frame(ctx, app, Vec::new());
        if done(app) {
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let form = app.saved.as_ref().and_then(|saved| saved.form.as_ref());
    panic!(
        "timed out waiting for {label}; selected {:?}, form {:?}",
        app.selected,
        form.map(Form::test_save_state)
    );
}

#[test]
fn create_project_and_title_only_task_at_clicked_hexes() {
    let dir = tempfile::tempdir().expect("private desktop creation test directory");
    let repo = dir.path().join("Observatory");
    fixture_repository(&repo);
    let paths = AppPaths::prepare(&dir.path().join("data")).expect("prepare fixture data");
    let daemon = fixture_daemon(paths.clone());
    let runtime = runtime().expect("client runtime");
    let world = runtime.block_on(load(&paths)).expect("load empty map");
    let ctx = UiContext::default();
    let saved = SavedMap::new(paths.clone(), &ctx).expect("start the status feed");
    let mut app = App::new(world, Some(saved));

    frame(&ctx, &mut app, Vec::new());
    let anchor = Pos2::new(600.0, 405.0);
    click_at(&ctx, &mut app, anchor);
    assert_eq!(app.selected, Some((0, 0)), "empty ground can be selected");
    click(&ctx, &mut app, "New project");
    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(app.saved.as_ref().expect("saved mode").form.is_none());
    assert_eq!(app.selected, None, "Escape closes an unsaved form");

    click_at(&ctx, &mut app, anchor);
    click(&ctx, &mut app, "New project");
    frame(
        &ctx,
        &mut app,
        vec![Event::Text(repo.to_string_lossy().into_owned())],
    );
    click(&ctx, &mut app, "Create project");
    wait_for(&ctx, &mut app, "saved project", |app| {
        app.world.projects.len() == 1
    });
    assert_eq!(app.world.projects[0].anchor, (0, 0));
    assert_eq!(app.world.reserves.get(&(0, 1)), Some(&0));

    click_at(&ctx, &mut app, Pos2::new(600.0, 472.0));
    assert_eq!(app.selected, Some((0, 1)), "selected the reserve");
    click(&ctx, &mut app, "Add task");
    frame(&ctx, &mut app, vec![Event::Text("Review the route".into())]);
    click(&ctx, &mut app, "Create task");
    wait_for(&ctx, &mut app, "saved task", |app| {
        app.world.tasks.len() == 1
    });
    assert_eq!(app.selected, Some((0, 1)));

    let occupied = frame(&ctx, &mut app, Vec::new());
    assert!(find_text(&occupied, "Review the route").is_some());
    assert!(
        find_text(&occupied, "Add task").is_none(),
        "the occupied hex must not offer automatic placement"
    );

    let persisted = runtime.block_on(load(&paths)).expect("reload saved map");
    assert_eq!(persisted.projects[0].name, "Observatory");
    assert_eq!(persisted.tiles[&(0, 0)].task, None, "anchor is still empty");
    let task = &persisted.tasks[persisted.tiles[&(0, 1)].task.expect("task on reserve")];
    assert_eq!(task.title, "Review the route");
    assert!(task.objective.is_empty(), "title alone is sufficient");

    drop(app);
    runtime
        .block_on(client::request(&paths, Operation::Shutdown))
        .expect("stop only the fixture daemon");
    daemon
        .join()
        .expect("join fixture daemon")
        .expect("fixture daemon result");
}

#[test]
fn dragging_the_canvas_moves_the_scene_without_selecting_a_hex() {
    for coalesced_release in [false, true] {
        let ctx = UiContext::default();
        let mut app = App::new(World::demo(PathBuf::from(".")), None);
        let initial = text_position(&frame(&ctx, &mut app, Vec::new()), "Plan route");
        let from = Pos2::new(580.0, 390.0);
        let middle = from + vec2(65.0, 25.0);
        let to = from + vec2(130.0, 50.0);
        frame(&ctx, &mut app, vec![Event::PointerMoved(from)]);
        frame(
            &ctx,
            &mut app,
            vec![Event::PointerButton {
                pos: from,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
        );
        let mut end = Vec::new();
        if coalesced_release {
            end.push(Event::PointerMoved(to));
        } else {
            let partway = frame(&ctx, &mut app, vec![Event::PointerMoved(middle)]);
            assert!(
                text_position(&partway, "Plan route").distance(initial + (middle - from)) < 1.0,
                "the scene follows an intermediate motion frame"
            );
            frame(&ctx, &mut app, vec![Event::PointerMoved(to)]);
        }
        end.push(Event::PointerButton {
            pos: to,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        });
        let settled = frame(&ctx, &mut app, end);
        let panned = text_position(&settled, "Plan route");
        assert!(
            panned.distance(initial + (to - from)) < 1.0,
            "the task follows the whole drag, including a coalesced release ({coalesced_release})"
        );
        assert_eq!(app.selected, None, "dragging does not select a hex");
        let hover = frame(&ctx, &mut app, vec![Event::PointerMoved(from)]);
        assert_eq!(text_position(&hover, "Plan route"), panned);
    }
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
        .block_on(client::request(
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
    let world = runtime.block_on(load(&paths)).expect("load saved desktop");
    let ctx = UiContext::default();
    let mut saved = SavedMap::new(paths.clone(), &ctx).expect("start status feed");
    let mut world = world;
    let until = Instant::now() + Duration::from_secs(8);
    while !saved.feed.sync(&mut world) {
        assert!(
            Instant::now() < until,
            "status feed did not receive its snapshot"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
    let mut app = App::new(world, Some(saved));
    assert_eq!(app.world.tasks[0].activity.kind, activity::Kind::Idle);
    runtime
        .block_on(client::request(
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
        .block_on(client::request(&paths, Operation::Shutdown))
        .expect("stop only the simulated daemon");
    daemon
        .join()
        .expect("join simulation daemon")
        .expect("simulation daemon result");
}

#[test]
fn deleted_tasks_leave_the_map_during_a_subscription_and_after_reconnect() {
    let dir = tempfile::tempdir().expect("private desktop deletion test directory");
    let repo = dir.path().join("Observatory");
    fixture_repository(&repo);
    let paths = AppPaths::prepare(&dir.path().join("data")).expect("prepare fixture data");
    let daemon = fixture_daemon(paths.clone());
    let runtime = runtime().expect("client runtime");
    let request = |operation| {
        runtime
            .block_on(client::request(&paths, operation))
            .expect("fixture daemon response")
    };
    let ResponseBody::Project { project, .. } = request(Operation::RegisterProject {
        repo_path: repo.to_string_lossy().into_owned(),
        name: None,
        hex: Some((0, 0)),
    }) else {
        panic!("expected a saved project");
    };
    let create = |title: &str, cell| {
        let ResponseBody::Mutation { change, .. } = request(Operation::CreateTerritoryTask {
            project_id: project.id.clone(),
            title: title.into(),
            objective: String::new(),
            hex: Some(cell),
        }) else {
            panic!("expected a saved task");
        };
        change.todo
    };
    let anchor = create("Remove while offline", (0, 0));
    let live = create("Remove while connected", (0, 1));
    let survivor = create("Keep this task", (1, 0));

    let ctx = UiContext::default();
    let saved = SavedMap::new(paths.clone(), &ctx).expect("start the status feed");
    let world = runtime.block_on(load(&paths)).expect("load saved map");
    let mut app = App::new(world, Some(saved));
    let wait_for_link = |app: &mut App, connected| {
        let until = Instant::now() + Duration::from_secs(8);
        let saved = app.saved.as_mut().expect("saved mode");
        while saved.feed.sync(&mut app.world) != connected {
            assert!(
                Instant::now() < until,
                "feed did not change connection state"
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    };
    let task_at = |app: &App, cell| {
        app.world.tiles[&cell]
            .task
            .map(|index| app.world.tasks[index].id.clone().expect("saved task ID"))
    };

    wait_for_link(&mut app, true);
    assert_eq!(app.world.reserves.get(&(0, 2)), Some(&0));
    assert_eq!(task_at(&app, (0, 1)).as_deref(), Some(live.id.as_str()));
    assert!(matches!(
        request(Operation::DeleteTodo {
            id: live.id,
            expected_revision: live.revision,
        }),
        ResponseBody::Deleted { .. }
    ));
    wait_for(&ctx, &mut app, "connected deletion", |app| {
        !app.world.tiles.contains_key(&(0, 1))
    });
    assert_eq!(app.world.tasks.len(), 2);
    assert!(!app.world.reserves.contains_key(&(0, 2)));
    assert_eq!(app.world.reserves.get(&(0, 1)), Some(&0));
    assert_eq!(task_at(&app, (1, 0)).as_deref(), Some(survivor.id.as_str()));

    request(Operation::Shutdown);
    daemon
        .join()
        .expect("join fixture daemon")
        .expect("fixture daemon result");
    wait_for_link(&mut app, false);
    assert_eq!(
        app.world.tasks.len(),
        2,
        "disconnect keeps last known tasks"
    );

    // Delete through the real store while the feed has no connection. The next
    // snapshot, not a live deletion event, must remove this task from the map.
    runtime.block_on(async {
        let (database, worker) =
            crate::storage::Database::start(paths.root.join("menda.db"), paths.mode)
                .await
                .expect("open the isolated store offline");
        let reply = database
            .request(client::new_request(Operation::DeleteTodo {
                id: anchor.id,
                expected_revision: anchor.revision,
            }))
            .await
            .expect("offline store response");
        assert!(matches!(reply.body, ResponseBody::Deleted { .. }));
        drop(database);
        worker.await.expect("close isolated store");
    });
    let daemon = fixture_daemon(paths.clone());
    wait_for(&ctx, &mut app, "deletion in reconnect snapshot", |app| {
        app.world.tiles[&(0, 0)].task.is_none()
    });
    assert_eq!(app.world.tasks.len(), 1);
    assert_eq!(app.world.projects[0].anchor, (0, 0));
    assert_eq!(app.world.tiles[&(0, 0)].project, 0);
    assert_eq!(task_at(&app, (1, 0)).as_deref(), Some(survivor.id.as_str()));

    drop(app);
    request(Operation::Shutdown);
    daemon
        .join()
        .expect("join fixture daemon")
        .expect("fixture daemon result");
}

#[path = "terminal/integration_tests.rs"]
mod terminal_tests;
