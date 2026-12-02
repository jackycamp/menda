//! Exercise map geometry and the egui input path.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui::{
    Color32, Event, FullOutput, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2,
};

use super::activity::Activity;
use super::*;

fn map_fixture(directory: &tempfile::TempDir) -> App {
    let tasks = [((0, 0), "First task"), ((1, -1), "Neighbor task")]
        .into_iter()
        .map(|(cell, title)| map::SceneTask {
            cell,
            title: title.into(),
            objective: String::new(),
            status: map::Status::Idle,
            detail: None,
        })
        .collect();
    let map = Map::new(vec![map::SceneTerritory {
        name: "Fixture territory".into(),
        anchor: (0, 0),
        workspace: directory.path().to_owned(),
        tasks,
    }])
    .expect("fixture scene");
    let saved = SavedMap {
        paths: AppPaths::prepare(&directory.path().join("data")).expect("fixture paths"),
        feed: Feed::confirmed_for_test(),
        form: None,
    };
    App::new(map, saved)
}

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
    find_text_matching(output, |text| text == label)
}

fn find_text_matching(output: &FullOutput, matches: impl Fn(&str) -> bool) -> Option<Pos2> {
    fn find(shape: &Shape, matches: &impl Fn(&str) -> bool) -> Option<Pos2> {
        match shape {
            Shape::Text(text) if matches(text.galley.text()) => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            Shape::Vec(children) => children.iter().find_map(|shape| find(shape, matches)),
            _ => None,
        }
    }

    output
        .shapes
        .iter()
        .find_map(|value| find(&value.shape, &matches))
}

fn text_position(output: &FullOutput, label: &str) -> Pos2 {
    find_text(output, label)
        .unwrap_or_else(|| panic!("could not find {label:?} in the displayed frame"))
}

fn task_face<'output>(
    output: &'output FullOutput,
    title: &str,
) -> &'output eframe::egui::epaint::PathShape {
    let center = text_position(output, title);
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            Shape::Path(path)
                if path.points.len() == 6
                    && path.fill != Color32::TRANSPARENT
                    && Rect::from_points(&path.points).center().distance(center) < 2.0 =>
            {
                Some(path)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("could not find the task face for {title:?}"))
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

    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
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
    assert_eq!(app.map.selected, Some((0, 1)), "reserve remains selected");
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
fn running_task_pulses_faster_than_a_selected_task() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
    let ctx = UiContext::default();
    app.map.select(&ctx, Some((0, 0)));
    let height = |frame| text_position(frame, "First task").y;
    let selected_low = frame_at(&ctx, &mut app, Vec::new(), Some(0.0));
    let selected_high = frame_at(&ctx, &mut app, Vec::new(), Some(1.6));
    let selected_low_again = frame_at(&ctx, &mut app, Vec::new(), Some(3.2));
    assert!(
        height(&selected_low) - height(&selected_high) >= 4.0,
        "the selected face rises"
    );
    assert!(
        (height(&selected_low) - height(&selected_low_again)).abs() < 1.0,
        "the selected face settles after 3.2 seconds"
    );
    assert_eq!(
        text_position(&selected_low, "Neighbor task"),
        text_position(&selected_high, "Neighbor task")
    );

    let ctx = UiContext::default();
    app.map.world.tasks[0].activity = Activity::new(map::Status::Running, None);
    let running_low = frame_at(&ctx, &mut app, Vec::new(), Some(0.0));
    let running_high = frame_at(&ctx, &mut app, Vec::new(), Some(1.3));
    let running_low_again = frame_at(&ctx, &mut app, Vec::new(), Some(2.6));
    assert!(
        height(&running_low) - height(&running_high) >= 4.0,
        "the selected running task rises at the running rate"
    );
    assert!(
        (height(&running_low) - height(&running_low_again)).abs() < 1.0,
        "the selected running task settles after 2.6 seconds"
    );
}

#[test]
fn pointer_can_select_the_lifted_edge_of_a_running_task() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
    let ctx = UiContext::default();
    app.map.world.tasks[0].activity = Activity::new(map::Status::Running, None);
    let resting = frame_at(&ctx, &mut app, Vec::new(), Some(0.0));
    let output = frame_at(&ctx, &mut app, Vec::new(), Some(1.3));
    let face = Rect::from_points(&task_face(&output, "First task").points);
    let rest = Rect::from_points(&task_face(&resting, "First task").points);
    assert!(
        rest.top() - face.top() >= 4.0,
        "an unselected running task also pulses"
    );
    let pos = Pos2::new(face.center().x, face.top() + 1.0);
    for pressed in [true, false] {
        frame_at(
            &ctx,
            &mut app,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
            Some(1.3),
        );
    }
    assert_eq!(app.map.selected, Some((0, 0)));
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
    let form = app.saved.form.as_ref();
    panic!(
        "timed out waiting for {label}; selected {:?}, form {:?}",
        app.map.selected,
        form.map(Form::test_save_state)
    );
}

fn prefilled_task_name(ctx: &UiContext, app: &mut App) -> String {
    let Some(Draft::Task { title, .. }) = app.saved.form.as_ref().map(|form| &form.draft) else {
        panic!("expected a new task draft");
    };
    let title = title.clone();
    let (adjective, animal) = title
        .split_once('-')
        .expect("prefilled adjective-animal name");
    assert!(
        [adjective, animal]
            .iter()
            .all(|word| { !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_lowercase()) })
    );
    let form = frame(ctx, app, Vec::new());
    let label = text_position(&form, "Name:");
    let field = text_position(&form, &title);
    assert!(
        field.x > label.x && (field.y - label.y).abs() < 2.0,
        "the generated name is on the same row as its label"
    );
    title
}

fn replace_focused_text(ctx: &UiContext, app: &mut App, text: &str) {
    frame(
        ctx,
        app,
        vec![
            Event::Key {
                key: Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            },
            Event::Text(text.into()),
        ],
    );
}

#[test]
fn create_tasks_at_clicked_hexes_and_rename_a_generated_title() {
    let dir = tempfile::tempdir().expect("private desktop creation test directory");
    let repo = dir.path().join("Observatory");
    fixture_repository(&repo);
    let paths = AppPaths::prepare(&dir.path().join("data")).expect("prepare fixture data");
    let daemon = fixture_daemon(paths.clone());
    let runtime = runtime().expect("client runtime");
    let world = runtime.block_on(load(&paths)).expect("load empty map");
    let ctx = UiContext::default();
    let saved = SavedMap::new(paths.clone(), &ctx).expect("start the status feed");
    let mut app = App::new(Map::from_world(world), saved);

    frame(&ctx, &mut app, Vec::new());
    let anchor = Pos2::new(600.0, 405.0);
    click_at(&ctx, &mut app, anchor);
    assert_eq!(
        app.map.selected,
        Some((0, 0)),
        "empty ground can be selected"
    );
    click(&ctx, &mut app, "New project");
    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(app.saved.form.is_none());
    assert_eq!(app.map.selected, None, "Escape closes an unsaved form");

    click_at(&ctx, &mut app, anchor);
    click(&ctx, &mut app, "New project");
    frame(
        &ctx,
        &mut app,
        vec![Event::Text(repo.to_string_lossy().into_owned())],
    );
    click(&ctx, &mut app, "Create project");
    wait_for(&ctx, &mut app, "saved project", |app| {
        app.map.world.projects.len() == 1
    });
    assert_eq!(app.map.world.projects[0].anchor, (0, 0));
    assert_eq!(app.map.world.reserves.get(&(0, 1)), Some(&0));

    click_at(&ctx, &mut app, Pos2::new(600.0, 472.0));
    assert_eq!(app.map.selected, Some((0, 1)), "selected the reserve");
    click(&ctx, &mut app, "Add task");
    let suggested_name = prefilled_task_name(&ctx, &mut app);
    click(&ctx, &mut app, &suggested_name);
    replace_focused_text(&ctx, &mut app, "Review the route");
    click(&ctx, &mut app, "Create task");
    wait_for(&ctx, &mut app, "saved task", |app| {
        app.map.world.tasks.len() == 1
    });
    assert_eq!(app.map.selected, Some((0, 1)));

    let occupied = frame(&ctx, &mut app, Vec::new());
    assert!(find_text(&occupied, "Review the route").is_some());
    assert!(
        find_text(&occupied, "Add task").is_none(),
        "the occupied hex must not offer automatic placement"
    );

    click_at(&ctx, &mut app, Pos2::new(690.0, 438.0));
    assert_eq!(app.map.selected, Some((1, 0)), "selected another reserve");
    click(&ctx, &mut app, "Add task");
    let generated_title = prefilled_task_name(&ctx, &mut app);
    click(&ctx, &mut app, "Create task");
    wait_for(
        &ctx,
        &mut app,
        "task saved with its prefilled name",
        |app| app.map.world.tasks.len() == 2,
    );
    assert_eq!(app.map.selected, Some((1, 0)));
    let generated = &app.map.world.tasks[app.map.world.tiles[&(1, 0)]
        .task
        .expect("task on second reserve")];
    assert_eq!(generated.title, generated_title);
    let card = frame(&ctx, &mut app, Vec::new());
    assert!(find_text(&card, &generated_title).is_some());
    let generated_id = app
        .map
        .selected_task_id()
        .expect("saved generated task ID")
        .to_owned();
    wait_for(&ctx, &mut app, "status feed for the new task", |app| {
        app.saved.feed.run_state(&generated_id).is_some()
    });
    let card = frame(&ctx, &mut app, Vec::new());
    assert!(find_text(&card, "×").is_none());
    let name = text_position(&card, "Name:") + vec2(36.0, 0.0);
    click_at(&ctx, &mut app, name);
    replace_focused_text(&ctx, &mut app, "Plan the visit");
    let editor = frame(&ctx, &mut app, Vec::new());
    let cancel = text_position(&editor, "×");
    let check = editor
        .shapes
        .iter()
        .find_map(|shape| {
            let Shape::Path(path) = &shape.shape else {
                return None;
            };
            let [start, bend, end] = path.points.as_slice() else {
                return None;
            };
            (start.x < bend.x
                && bend.x < end.x
                && bend.y > start.y
                && start.y > end.y
                && (0.0..40.0).contains(&(cancel.x - bend.x))
                && (bend.y - cancel.y).abs() < 8.0)
                .then_some(*bend)
        })
        .expect("a drawn checkmark to the left of the cancel button");
    click_at(&ctx, &mut app, check);
    wait_for(&ctx, &mut app, "renamed task", |app| {
        app.saved.form.is_none()
            && app
                .map
                .world
                .tasks
                .iter()
                .any(|task| task.title == "Plan the visit")
    });
    assert_eq!(app.map.selected, Some((1, 0)), "rename keeps the selection");
    assert_eq!(app.map.selected_task_id(), Some(generated_id.as_str()));
    let card = frame(&ctx, &mut app, Vec::new());
    assert!(find_text(&card, "Plan the visit").is_some());
    assert!(find_text(&card, &generated_title).is_none());

    let persisted = runtime.block_on(load(&paths)).expect("reload saved map");
    assert_eq!(persisted.projects[0].name, "Observatory");
    assert_eq!(persisted.tiles[&(0, 0)].task, None, "anchor is still empty");
    let task = &persisted.tasks[persisted.tiles[&(0, 1)].task.expect("task on reserve")];
    assert_eq!(task.title, "Review the route");
    assert!(task.objective.is_empty(), "title alone is sufficient");
    let task = &persisted.tasks[persisted.tiles[&(1, 0)]
        .task
        .expect("task on second reserve")];
    assert_eq!(task.title, "Plan the visit");
    assert_eq!(task.id.as_deref(), Some(generated_id.as_str()));
    assert!(task.objective.is_empty(), "no objective was given");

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
        let directory = tempfile::tempdir().expect("private map data");
        let mut app = map_fixture(&directory);
        let initial = text_position(&frame(&ctx, &mut app, Vec::new()), "First task");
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
                text_position(&partway, "First task").distance(initial + (middle - from)) < 1.0,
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
        let panned = text_position(&settled, "First task");
        assert!(
            panned.distance(initial + (to - from)) < 1.0,
            "the task follows the whole drag, including a coalesced release ({coalesced_release})"
        );
        assert_eq!(app.map.selected, None, "dragging does not select a hex");
        let hover = frame(&ctx, &mut app, vec![Event::PointerMoved(from)]);
        assert_eq!(text_position(&hover, "First task"), panned);
    }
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
    let mut app = App::new(Map::from_world(world), saved);
    let wait_for_link = |app: &mut App, connected| {
        let until = Instant::now() + Duration::from_secs(8);
        let saved = &mut app.saved;
        while saved.feed.sync(&mut app.map.world) != connected {
            assert!(
                Instant::now() < until,
                "feed did not change connection state"
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    };
    let task_at = |app: &App, cell| {
        app.map.world.tiles[&cell].task.map(|index| {
            app.map.world.tasks[index]
                .id
                .clone()
                .expect("saved task ID")
        })
    };

    wait_for_link(&mut app, true);
    assert_eq!(app.map.world.reserves.get(&(0, 2)), Some(&0));
    assert_eq!(task_at(&app, (0, 1)).as_deref(), Some(live.id.as_str()));
    app.map.select(&ctx, Some((0, 1)));
    frame(&ctx, &mut app, Vec::new());
    click(&ctx, &mut app, "Delete");
    click(&ctx, &mut app, "Delete task and data");
    wait_for(&ctx, &mut app, "connected deletion", |app| {
        !app.map.world.tiles.contains_key(&(0, 1))
    });
    assert_eq!(app.map.world.tasks.len(), 2);
    assert!(!app.map.world.reserves.contains_key(&(0, 2)));
    assert_eq!(app.map.world.reserves.get(&(0, 1)), Some(&0));
    assert_eq!(task_at(&app, (1, 0)).as_deref(), Some(survivor.id.as_str()));

    request(Operation::Shutdown);
    daemon
        .join()
        .expect("join fixture daemon")
        .expect("fixture daemon result");
    wait_for_link(&mut app, false);
    assert_eq!(
        app.map.world.tasks.len(),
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
        app.map.world.tiles[&(0, 0)].task.is_none()
    });
    assert_eq!(app.map.world.tasks.len(), 1);
    assert_eq!(app.map.world.projects[0].anchor, (0, 0));
    assert_eq!(app.map.world.tiles[&(0, 0)].project, 0);
    assert_eq!(task_at(&app, (1, 0)).as_deref(), Some(survivor.id.as_str()));

    app.map.select(&ctx, Some((1, 0)));
    frame(&ctx, &mut app, Vec::new());
    click(&ctx, &mut app, "Delete");
    click(&ctx, &mut app, "Hide task");
    wait_for(&ctx, &mut app, "task hidden from the map", |app| {
        app.removal.is_none() && app.map.world.tasks.is_empty()
    });
    assert!(
        runtime
            .block_on(load(&paths))
            .expect("reload map")
            .tasks
            .is_empty()
    );

    drop(app);
    request(Operation::Shutdown);
    daemon
        .join()
        .expect("join fixture daemon")
        .expect("fixture daemon result");
}

#[test]
fn task_delete_menu_opens_both_choices_and_cancel_keeps_selection() {
    let directory = tempfile::tempdir().expect("isolated map data");
    let repo = directory.path().join("Observatory");
    fixture_repository(&repo);
    let paths = AppPaths::prepare(&directory.path().join("data")).expect("fixture paths");
    let (world, todos) = runtime().expect("runtime").block_on(async {
        let (database, worker) =
            crate::storage::Database::start(paths.root.join("menda.db"), paths.mode)
                .await
                .expect("open fixture database");
        let reply = database
            .request(client::new_request(Operation::CreateTodo {
                draft: crate::ipc::TodoDraft {
                    title: "Fixture deletion task".into(),
                    objective: "Confirm the two choices".into(),
                    acceptance: String::new(),
                    repo_path: repo.to_string_lossy().into_owned(),
                    base_branch: None,
                },
            }))
            .await
            .expect("create fixture task");
        assert!(matches!(reply.body, ResponseBody::Mutation { .. }));
        let reply = database
            .request(client::new_request(Operation::Snapshot))
            .await
            .expect("snapshot fixture");
        drop(database);
        worker.await.expect("close fixture database");
        let ResponseBody::Snapshot {
            projects,
            todos,
            placements,
            ..
        } = reply.body
        else {
            panic!("expected fixture snapshot");
        };
        (World::saved(projects, todos.clone(), &placements), todos)
    });
    let cell = world
        .tiles
        .iter()
        .find_map(|(&cell, tile)| tile.task.map(|_| cell))
        .expect("task hex");
    let mut app = App::new(
        Map::from_world(world),
        SavedMap {
            paths,
            feed: Feed::confirmed_tasks_for_test(todos),
            form: None,
        },
    );
    let ctx = UiContext::default();
    app.map.select(&ctx, Some(cell));
    frame(&ctx, &mut app, Vec::new());
    click(&ctx, &mut app, "Delete");
    let opened = frame(&ctx, &mut app, Vec::new());
    for label in [
        "Delete task?",
        "Hide task",
        "Delete task and data",
        "Cancel",
    ] {
        assert!(find_text(&opened, label).is_some(), "missing {label}");
    }
    click(&ctx, &mut app, "Cancel");
    let closed = frame(&ctx, &mut app, Vec::new());
    assert!(find_text(&closed, "Delete task?").is_none());
    assert!(app.map.selected_task_id().is_some());
    assert_eq!(app.map.world.tasks.len(), 1);
}

#[path = "terminal/integration_tests.rs"]
mod terminal_tests;
