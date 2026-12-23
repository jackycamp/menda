use std::fs;
use std::time::{Duration, Instant};

use eframe::egui::{
    Color32, Context as UiContext, Event, FullOutput, Key, Modifiers, PointerButton, Pos2,
    RawInput, Rect, Shape, vec2,
};

use super::support::{
    click, click_at, escape, find_text, fixture_daemon, fixture_repository, frame, frame_at,
    key_down, map_fixture, new_app, press, task_face, text_position, typed, wait_for,
};
use crate::app_data::AppData;
use crate::ipc::{Operation, ResponseBody, client};
use crate::ui::map::forms::Draft;
use crate::ui::map::{HexCell, Map};
use crate::ui::task_feed::Activity;
use crate::ui::{App, SavedMap, install_icon_font, load, map, runtime};

fn minimap_surface(output: &FullOutput) -> Rect {
    fn find(shape: &Shape) -> Option<Rect> {
        match shape {
            Shape::Rect(shape)
                if (shape.rect.width() - 250.0).abs() < 1.0
                    && (170.0..210.0).contains(&shape.rect.height())
                    && shape.rect.left() < 40.0
                    && shape.fill != Color32::TRANSPARENT =>
            {
                Some(Rect::from_min_size(
                    shape.rect.min + vec2(10.0, 10.0),
                    vec2(230.0, 146.0),
                ))
            }
            Shape::Vec(children) => children.iter().find_map(find),
            _ => None,
        }
    }

    output
        .shapes
        .iter()
        .find_map(|shape| find(&shape.shape))
        .expect("the minimap has a map surface")
}

fn new_task_title(app: &App) -> String {
    let Some(Draft::Task { title, .. }) = app.saved.form.as_ref().map(|form| &form.draft) else {
        panic!("expected a new task draft");
    };
    title.clone()
}

fn title_at(app: &App, cell: HexCell) -> Option<&str> {
    let index = app.map.world.tiles.get(&cell)?.task?;
    Some(&app.map.world.tasks[index].title)
}

#[test]
fn minimap_shows_the_world_and_repositions_the_canvas() {
    fn has_mini_hex(shape: &Shape, map_rect: Rect) -> bool {
        match shape {
            Shape::Path(path) if path.points.len() == 6 => {
                map_rect.contains(Rect::from_points(&path.points).center())
            }
            Shape::Vec(children) => children.iter().any(|shape| has_mini_hex(shape, map_rect)),
            _ => false,
        }
    }

    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    frame(&ctx, &mut app, Vec::new());
    let first = frame(&ctx, &mut app, Vec::new());
    let map_rect = minimap_surface(&first);
    assert!(
        map_rect.left() < 40.0 && (750.0..795.0).contains(&map_rect.bottom()),
        "the minimap fits in the bottom left of the window: {map_rect:?}"
    );
    assert!(find_text(&first, "WORLD MAP").is_none());
    assert!(find_text(&first, egui_phosphor::regular::GEAR_SIX).is_none());
    assert!(
        first
            .shapes
            .iter()
            .any(|shape| has_mini_hex(&shape.shape, map_rect)),
        "occupied hexes are visible in the minimap"
    );

    let before = text_position(&first, "First task");
    click_at(&ctx, &mut app, map_rect.center() + vec2(45.0, 0.0));
    let moved = frame(&ctx, &mut app, Vec::new());
    assert!(
        text_position(&moved, "First task").distance(before) > 10.0,
        "clicking the minimap moves the main camera"
    );
    assert_eq!(
        app.map.selected, None,
        "the map click does not select a tile"
    );
}

#[test]
fn minimap_shows_two_distant_territories() {
    fn occupied_hex_centers(shape: &Shape, bounds: Rect, centers: &mut Vec<Pos2>) {
        match shape {
            Shape::Path(path) if path.points.len() == 6 && path.stroke.width == 0.5 => {
                let center = Rect::from_points(&path.points).center();
                if bounds.contains(center) {
                    assert_eq!(path.fill.r(), path.fill.g(), "minimap tiles are gray");
                    assert_eq!(path.fill.g(), path.fill.b(), "minimap tiles are gray");
                    centers.push(center);
                }
            }
            Shape::Vec(children) => {
                for shape in children {
                    occupied_hex_centers(shape, bounds, centers);
                }
            }
            _ => {}
        }
    }

    let workspace = tempfile::tempdir().expect("private map workspace");
    let territories = [(-20, 0), (20, 0)]
        .into_iter()
        .enumerate()
        .map(|(index, anchor)| map::SceneTerritory {
            name: format!("Territory {index}"),
            anchor,
            workspace: workspace.path().to_owned(),
            tasks: Vec::new(),
        })
        .collect();
    let mut map = Map::new(territories).expect("two distant territories");
    let ctx = UiContext::default();
    let input = || RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 810.0))),
        ..Default::default()
    };
    let _ = ctx.run(input(), |ctx| {
        map.draw(ctx, None);
    });
    let output = ctx.run(input(), |ctx| {
        map.draw(ctx, None);
    });
    let bounds = minimap_surface(&output);
    let mut centers = Vec::new();
    for shape in &output.shapes {
        occupied_hex_centers(&shape.shape, bounds, &mut centers);
    }
    assert_eq!(centers.len(), 2, "both project hexes are drawn");
    assert!(centers[0].x.min(centers[1].x) < bounds.center().x - 40.0);
    assert!(centers[0].x.max(centers[1].x) > bounds.center().x + 40.0);

    let small = || RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 520.0))),
        ..Default::default()
    };
    let _ = ctx.run(small(), |ctx| {
        map.draw(ctx, None);
    });
    let small_output = ctx.run(small(), |ctx| {
        map.draw(ctx, None);
    });
    let small_map = minimap_surface(&small_output);
    assert!(
        small_map.bottom() < 520.0,
        "the minimap fits the minimum window"
    );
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
    frame(&ctx, &mut app, Vec::new());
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

fn prefilled_task_name(ctx: &UiContext, app: &mut App) -> String {
    let title = new_task_title(app);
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
    let sibling = dir.path().join("Observatory");
    let folder = dir.path().join("Observatory ");
    fs::create_dir(&sibling).expect("distinct folder without a trailing space");
    fs::create_dir(&folder).expect("project folder with a trailing space");
    let app_data = AppData::prepare(&dir.path().join("data")).expect("prepare fixture data");
    let daemon = fixture_daemon(app_data.clone());
    let runtime = runtime().expect("client runtime");
    let world = runtime.block_on(load(&app_data)).expect("load empty map");
    let ctx = UiContext::default();
    let saved = SavedMap::new(app_data.clone(), &ctx).expect("start the status feed");
    let mut app = new_app(Map::from_world(world), saved);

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
        vec![Event::Text(folder.to_string_lossy().into_owned())],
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

    let persisted = runtime.block_on(load(&app_data)).expect("reload saved map");
    assert_eq!(persisted.projects[0].name, "Observatory ");
    assert_eq!(persisted.tiles[&(0, 0)].task, None, "anchor is still empty");
    let task = &persisted.tasks[persisted.tiles[&(0, 1)].task.expect("task on reserve")];
    assert_eq!(task.title, "Review the route");
    assert_eq!(
        task.workspace,
        folder.canonicalize().expect("canonical project folder")
    );
    assert_ne!(
        task.workspace,
        sibling.canonicalize().expect("canonical sibling")
    );
    assert!(task.objective.is_empty(), "title alone is sufficient");
    let task = &persisted.tasks[persisted.tiles[&(1, 0)]
        .task
        .expect("task on second reserve")];
    assert_eq!(task.title, "Plan the visit");
    assert_eq!(task.id.as_deref(), Some(generated_id.as_str()));
    assert!(task.objective.is_empty(), "no objective was given");

    drop(app);
    daemon.stop().expect("stop isolated local service");
}

#[test]
fn a_menu_key_does_not_act_before_an_earlier_press_in_the_same_frame() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
    app.map.world.projects[0].id = Some("fixture-project".into());
    let ctx = UiContext::default();

    app.map.select(&ctx, Some((1, 0)));
    let enter_then_a = [vec![key_down(Key::Enter, Modifiers::NONE)], typed("a")].concat();
    frame(&ctx, &mut app, enter_then_a);
    assert!(
        app.saved
            .form
            .as_ref()
            .is_none_or(|form| !form.test_save_state().0),
        "the earlier Enter submits the form that the later a opens"
    );

    app.saved.form = None;
    app.map.select(&ctx, Some((1, 0)));
    frame(&ctx, &mut app, [typed("l"), typed("a")].concat());
    assert_ne!(app.map.selected, Some((1, 0)), "the earlier l moves");
}

#[test]
fn keys_create_tasks_with_enter_and_rename_a_task() {
    let dir = tempfile::tempdir().expect("private desktop key test directory");
    let repo = dir.path().join("Observatory");
    fixture_repository(&repo);
    let app_data = AppData::prepare(&dir.path().join("data")).expect("prepare fixture data");
    let daemon = fixture_daemon(app_data.clone());
    let runtime = runtime().expect("client runtime");
    let registered = runtime.block_on(client::request(
        &app_data,
        Operation::RegisterProject {
            repo_path: repo.to_string_lossy().into_owned(),
            name: None,
            hex: Some((0, 0)),
        },
    ));
    assert!(matches!(registered, Ok(ResponseBody::Project { .. })));
    let ctx = UiContext::default();
    let saved = SavedMap::new(app_data.clone(), &ctx).expect("start the status feed");
    let world = runtime.block_on(load(&app_data)).expect("load saved map");
    let mut app = new_app(Map::from_world(world), saved);

    app.map.select(&ctx, Some((0, 1)));
    frame(&ctx, &mut app, typed("a"));
    let generated = new_task_title(&app);
    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    wait_for(&ctx, &mut app, "task with the generated name", |app| {
        title_at(app, (0, 1)) == Some(generated.as_str())
    });

    app.map.select(&ctx, Some((1, 0)));
    frame(&ctx, &mut app, typed("a"));
    let generated = new_task_title(&app);
    click(&ctx, &mut app, &generated);
    replace_focused_text(&ctx, &mut app, "Edited by keys");
    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    wait_for(&ctx, &mut app, "task with the edited name", |app| {
        title_at(app, (1, 0)) == Some("Edited by keys")
    });
    assert_eq!(app.map.world.tasks.len(), 2, "Enter creates each task once");
    assert_eq!(app.map.selected, Some((1, 0)));

    let id = app
        .map
        .selected_task_id()
        .expect("saved task ID")
        .to_owned();
    wait_for(&ctx, &mut app, "task data", |app| {
        app.saved.feed.run_state(&id).is_some()
    });
    frame(&ctx, &mut app, typed("rn"));
    let Some(Draft::RenameTask { title, .. }) = app.saved.form.as_ref().map(|form| &form.draft)
    else {
        panic!("expected the rename form");
    };
    assert_eq!(title, "Edited by keys");
    assert!(ctx.wants_keyboard_input(), "the name field has focus");
    press(&ctx, &mut app, Key::A, Modifiers::COMMAND);
    frame(&ctx, &mut app, typed("crane"));
    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    wait_for(&ctx, &mut app, "task renamed with menu letters", |app| {
        app.saved.form.is_none() && title_at(app, (1, 0)) == Some("crane")
    });

    drop(app);
    daemon.stop().expect("stop isolated local service");
}

#[test]
fn a_created_task_counts_as_opened() {
    let dir = tempfile::tempdir().expect("private desktop key test directory");
    let repo = dir.path().join("Observatory");
    fixture_repository(&repo);
    let app_data = AppData::prepare(&dir.path().join("data")).expect("prepare fixture data");
    let daemon = fixture_daemon(app_data.clone());
    let runtime = runtime().expect("client runtime");
    let request = |operation| {
        runtime
            .block_on(client::request(&app_data, operation))
            .expect("fixture daemon response")
    };
    let ResponseBody::Project { project, .. } = request(Operation::RegisterProject {
        repo_path: repo.to_string_lossy().into_owned(),
        name: None,
        hex: Some((0, 0)),
    }) else {
        panic!("expected a saved project");
    };
    let ctx = UiContext::default();
    let saved = SavedMap::new(app_data.clone(), &ctx).expect("start the status feed");
    let world = runtime.block_on(load(&app_data)).expect("load saved map");
    let mut app = new_app(Map::from_world(world), saved);

    app.map.select(&ctx, Some((0, 1)));
    frame(&ctx, &mut app, typed("a"));
    let generated = new_task_title(&app);
    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    wait_for(&ctx, &mut app, "the task created with keys", |app| {
        title_at(app, (0, 1)) == Some(generated.as_str())
    });
    let created = request(Operation::CreateTerritoryTask {
        project_id: project.id,
        title: "Created elsewhere".into(),
        objective: String::new(),
        hex: Some((1, 0)),
    });
    assert!(matches!(created, ResponseBody::Mutation { .. }));
    wait_for(&ctx, &mut app, "the task created elsewhere", |app| {
        title_at(app, (1, 0)) == Some("Created elsewhere")
    });
    escape(&ctx, &mut app, Modifiers::NONE);
    assert_eq!(app.map.selected, None);

    press(&ctx, &mut app, Key::CloseBracket, Modifiers::NONE);
    assert_eq!(
        app.map.shown_cursor(),
        Some((0, 1)),
        "the created task is the most recently opened"
    );
    press(&ctx, &mut app, Key::CloseCurlyBracket, Modifiers::SHIFT);
    assert_eq!(app.map.shown_cursor(), Some((1, 0)));

    drop(app);
    daemon.stop().expect("stop isolated local service");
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
    let app_data = AppData::prepare(&dir.path().join("data")).expect("prepare fixture data");
    let daemon = fixture_daemon(app_data.clone());
    let runtime = runtime().expect("client runtime");
    let request = |operation| {
        runtime
            .block_on(client::request(&app_data, operation))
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
    let saved = SavedMap::new(app_data.clone(), &ctx).expect("start the status feed");
    let world = runtime.block_on(load(&app_data)).expect("load saved map");
    let loaded: Vec<_> = world.tasks.iter().map(|task| task.id.as_deref()).collect();
    assert_eq!(
        loaded,
        [Some(&*anchor.id), Some(&*live.id), Some(&*survivor.id)],
        "the map loads tasks in creation order"
    );
    let mut app = new_app(Map::from_world(world), saved);
    let wait_for_link = |app: &mut App, connected| {
        let until = Instant::now() + crate::ui::TEST_DEADLINE;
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
    assert!(matches!(
        request(Operation::DeleteTodo {
            id: live.id,
            expected_revision: live.revision,
        }),
        ResponseBody::Deleted { .. }
    ));
    wait_for(&ctx, &mut app, "connected deletion", |app| {
        !app.map.world.tiles.contains_key(&(0, 1))
    });
    assert_eq!(app.map.world.tasks.len(), 2);
    assert!(!app.map.world.reserves.contains_key(&(0, 2)));
    assert_eq!(app.map.world.reserves.get(&(0, 1)), Some(&0));
    assert_eq!(task_at(&app, (1, 0)).as_deref(), Some(survivor.id.as_str()));

    daemon.stop().expect("stop isolated local service");
    wait_for_link(&mut app, false);
    assert_eq!(
        app.map.world.tasks.len(),
        2,
        "disconnect keeps last known tasks"
    );

    // Delete through the real store while the feed has no connection. The next
    // snapshot, not a live deletion event, must remove this task from the map.
    runtime.block_on(async {
        let (database, worker) = crate::db::Database::start(
            app_data.root.join("menda.db"),
            crate::daemon::dispatch::record_change,
        )
        .await
        .expect("open the isolated store offline");
        let reply = crate::daemon::dispatch::request(
            &database,
            client::new_request(Operation::DeleteTodo {
                id: anchor.id,
                expected_revision: anchor.revision,
            }),
        )
        .await
        .expect("offline store response");
        assert!(matches!(reply.body, ResponseBody::Deleted { .. }));
        drop(database);
        worker.await.expect("close isolated store");
    });
    let daemon = fixture_daemon(app_data.clone());
    wait_for(&ctx, &mut app, "deletion in reconnect snapshot", |app| {
        app.map.world.tiles[&(0, 0)].task.is_none()
    });
    assert_eq!(app.map.world.tasks.len(), 1);
    assert_eq!(app.map.world.projects[0].anchor, (0, 0));
    assert_eq!(app.map.world.tiles[&(0, 0)].project, 0);
    assert_eq!(task_at(&app, (1, 0)).as_deref(), Some(survivor.id.as_str()));

    drop(app);
    daemon.stop().expect("stop isolated local service");
}

#[test]
fn tasks_created_elsewhere_appear_at_their_saved_hex() {
    let dir = tempfile::tempdir().expect("private desktop creation test directory");
    let repo = dir.path().join("Observatory");
    fixture_repository(&repo);
    let app_data = AppData::prepare(&dir.path().join("data")).expect("prepare fixture data");
    let daemon = fixture_daemon(app_data.clone());
    let runtime = runtime().expect("client runtime");
    let request = |operation| {
        runtime
            .block_on(client::request(&app_data, operation))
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
        (change.todo.id, cell)
    };
    let shown = |app: &App, (id, cell): &(String, HexCell)| {
        let index = app.map.world.tiles.get(cell).and_then(|tile| tile.task);
        index.and_then(|index| app.map.world.tasks[index].id.as_deref()) == Some(id.as_str())
    };

    let ctx = UiContext::default();
    let world = runtime.block_on(load(&app_data)).expect("load saved map");
    let in_snapshot = create("Created before the status feed", (0, 1));
    let saved = SavedMap::new(app_data.clone(), &ctx).expect("start the status feed");
    let mut app = new_app(Map::from_world(world), saved);
    wait_for(&ctx, &mut app, "a task in the feed snapshot", |app| {
        shown(app, &in_snapshot)
    });
    let live = create("Created while connected", (1, 0));
    let until = Instant::now() + crate::ui::TEST_DEADLINE;
    while !shown(&app, &live) {
        assert!(
            app.saved.feed.sync(&mut app.map.world),
            "the feed disconnected before the live task arrived"
        );
        assert!(Instant::now() < until, "the live task did not arrive");
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(app.map.world.tasks.len(), 2);

    drop(app);
    daemon.stop().expect("stop isolated local service");
}

#[test]
fn keys_move_a_task_and_its_link_follows_it() {
    let dir = tempfile::tempdir().expect("private desktop move test directory");
    let repo = dir.path().join("Observatory");
    fixture_repository(&repo);
    let app_data = AppData::prepare(&dir.path().join("data")).expect("prepare fixture data");
    let daemon = fixture_daemon(app_data.clone());
    let runtime = runtime().expect("client runtime");
    let request = |operation| {
        runtime
            .block_on(client::request(&app_data, operation))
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
    let source = create("Source", (0, 1));
    let moved = create("Moved", (1, 0));
    rusqlite::Connection::open(app_data.root.join("menda.db"))
        .expect("open the fixture database")
        .execute(
            "INSERT INTO task_links(from_task_id,to_task_id) VALUES(?1,?2)",
            [&source.id, &moved.id],
        )
        .expect("link the tasks");

    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let saved = SavedMap::new(app_data.clone(), &ctx).expect("start the status feed");
    let world = runtime.block_on(load(&app_data)).expect("load saved map");
    let mut app = new_app(Map::from_world(world), saved);
    assert_eq!(app.map.world.links, [((0, 1), (1, 0))]);
    app.map.select(&ctx, Some((1, 0)));
    wait_for(&ctx, &mut app, "task data", |app| {
        app.saved.feed.run_state(&moved.id).is_some()
    });

    frame(&ctx, &mut app, typed("m"));
    press(&ctx, &mut app, Key::K, Modifiers::NONE);
    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    wait_for(&ctx, &mut app, "the moved task", |app| {
        title_at(app, (1, -1)) == Some("Moved")
    });
    assert_eq!(app.map.selected, Some((1, -1)), "the selection follows");
    assert!(
        !app.map.world.tiles.contains_key(&(1, 0)),
        "the old hex is free"
    );
    assert_eq!(app.map.world.links, [((0, 1), (1, -1))]);

    let persisted = runtime.block_on(load(&app_data)).expect("reload saved map");
    let index = persisted.tiles[&(1, -1)]
        .task
        .expect("the task at its new hex");
    assert_eq!(
        persisted.tasks[index].id.as_deref(),
        Some(moved.id.as_str())
    );
    assert_eq!(persisted.links, [((0, 1), (1, -1))]);

    drop(app);
    daemon.stop().expect("stop isolated local service");
}
