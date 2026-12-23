use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui::{
    Color32, Context as UiContext, Event, FullOutput, Key, Modifiers, MouseWheelUnit,
    PointerButton, Pos2, RawInput, Rect, Shape, Vec2, ViewportId, ViewportInfo, vec2,
};

use crate::app_data::AppData;
use crate::config::Config;
use crate::core::geom::{HexCell, WindowState};
use crate::daemon::Mendaemon;
use crate::ipc::{Operation, ResponseBody, client};
use crate::ui::map::Map;
use crate::ui::map::forms::Form;
use crate::ui::task_feed::Feed;
use crate::ui::{App, SavedMap, load, map, runtime, task_menu, terminal};

pub(super) fn map_fixture(directory: &tempfile::TempDir) -> App {
    let tasks = [((0, 0), "First task"), ((1, -1), "Neighbor task")]
        .into_iter()
        .map(|(cell, title)| map::SceneTask {
            cell,
            title: title.into(),
            objective: String::new(),
            status: map::Status::Idle,
            detail: None,
            linked_from: Vec::new(),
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
        app_data: AppData::prepare(&directory.path().join("data")).expect("fixture paths"),
        feed: Feed::confirmed_for_test(),
        form: None,
    };
    new_app(map, saved)
}

pub(super) fn card_fixture(directory: &tempfile::TempDir) -> App {
    let mut app = map_fixture(directory);
    for (index, task) in app.map.world.tasks.iter_mut().enumerate() {
        task.id = Some(format!("fixture-task-{index}"));
    }
    app
}

pub(super) fn new_app(map: Map, saved: SavedMap) -> App {
    App::new(map, saved, Config::default().key_sequence_timeout, None)
}

pub(super) fn app_with_claude_home(map: Map, saved: SavedMap, claude_home: &Path) -> App {
    App::new(
        map,
        saved,
        Config::default().key_sequence_timeout,
        Some(claude_home.to_owned()),
    )
}

pub(super) const SCREEN: Rect = Rect {
    min: Pos2::ZERO,
    max: Pos2::new(1200.0, 810.0),
};

pub(in crate::ui) const WINDOW: WindowState = WindowState {
    size: (1000.0, 700.0),
    position: Some((100.0, 50.0)),
    maximized: false,
};

const TITLE_BAR: f32 = 28.0;

pub(in crate::ui) fn window_frame(screen: Option<Vec2>, info: ViewportInfo) -> RawInput {
    RawInput {
        screen_rect: screen.map(|size| Rect::from_min_size(Pos2::ZERO, size)),
        viewports: std::iter::once((ViewportId::ROOT, info)).collect(),
        ..Default::default()
    }
}

pub(in crate::ui) fn normal_window(corner: Pos2, size: Vec2) -> ViewportInfo {
    ViewportInfo {
        inner_rect: Some(Rect::from_min_size(corner + vec2(0.0, TITLE_BAR), size)),
        outer_rect: Some(Rect::from_min_size(corner, size + vec2(0.0, TITLE_BAR))),
        minimized: Some(false),
        maximized: Some(false),
        fullscreen: Some(false),
        ..Default::default()
    }
}

pub(in crate::ui) fn shown_window(corner: Pos2, size: Vec2) -> RawInput {
    window_frame(Some(size), normal_window(corner, size))
}

pub(super) fn frame(ctx: &UiContext, app: &mut App, events: Vec<Event>) -> FullOutput {
    frame_at(ctx, app, events, None)
}

pub(super) fn frame_at(
    ctx: &UiContext,
    app: &mut App,
    events: Vec<Event>,
    time: Option<f64>,
) -> FullOutput {
    run(
        ctx,
        app,
        RawInput {
            screen_rect: Some(SCREEN),
            events,
            time,
            ..Default::default()
        },
    )
}

pub(super) fn frame_on(
    ctx: &UiContext,
    app: &mut App,
    screen: Rect,
    events: Vec<Event>,
) -> FullOutput {
    run(
        ctx,
        app,
        RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        },
    )
}

fn run(ctx: &UiContext, app: &mut App, mut input: RawInput) -> FullOutput {
    app.raw_input_hook(ctx, &mut input);
    ctx.run(input, |ctx| app.draw(ctx))
}

pub(super) fn find_text(output: &FullOutput, label: &str) -> Option<Pos2> {
    find_text_matching(output, |text| text == label)
}

pub(super) fn find_text_matching(
    output: &FullOutput,
    matches: impl Fn(&str) -> bool,
) -> Option<Pos2> {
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

pub(super) fn card_text(ctx: &UiContext, app: &mut App, label: &str) -> bool {
    find_text(&frame(ctx, app, Vec::new()), label).is_some()
}

pub(super) fn card_text_matching(
    ctx: &UiContext,
    app: &mut App,
    matches: impl Fn(&str) -> bool,
) -> bool {
    find_text_matching(&frame(ctx, app, Vec::new()), matches).is_some()
}

pub(super) fn text_position(output: &FullOutput, label: &str) -> Pos2 {
    find_text(output, label)
        .unwrap_or_else(|| panic!("could not find {label:?} in the displayed frame"))
}

pub(super) fn task_face<'output>(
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
                    && Rect::from_points(&path.points).contains(center) =>
            {
                Some(path)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("could not find the task face for {title:?}"))
}

pub(super) fn click(ctx: &UiContext, app: &mut App, label: &str) {
    let out = frame(ctx, app, Vec::new());
    click_at(ctx, app, text_position(&out, label));
}

pub(super) fn click_at(ctx: &UiContext, app: &mut App, pos: Pos2) {
    click_before_next_frame(ctx, app, pos);
    frame(ctx, app, Vec::new());
}

pub(super) fn click_before_next_frame(ctx: &UiContext, app: &mut App, pos: Pos2) {
    click_on(ctx, app, SCREEN, pos);
}

pub(super) fn click_on(ctx: &UiContext, app: &mut App, screen: Rect, pos: Pos2) {
    frame_on(ctx, app, screen, vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        frame_on(
            ctx,
            app,
            screen,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }],
        );
    }
}

pub(super) fn drag(ctx: &UiContext, app: &mut App, from: Pos2, to: Pos2) {
    frame(ctx, app, vec![Event::PointerMoved(from)]);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(ctx, app, vec![button(from, true)]);
    frame(ctx, app, vec![Event::PointerMoved(from.lerp(to, 0.5))]);
    frame(ctx, app, vec![Event::PointerMoved(to)]);
    frame(ctx, app, vec![button(to, false)]);
    frame(ctx, app, Vec::new());
}

pub(super) fn task_menu_rect(ctx: &UiContext) -> Rect {
    ctx.memory(|memory| memory.area_rect(task_menu::task_menu_id()))
        .expect("the task menu is shown")
}

pub(super) fn terminal_panel_rect(ctx: &UiContext) -> Rect {
    ctx.memory(|memory| memory.area_rect(terminal::panel_id()))
        .expect("the terminal panel is shown")
}

pub(super) const PANEL_CORNER: Pos2 = Pos2::new(1182.0, 792.0);

pub(super) fn near(rect: Rect, expected: Rect) -> bool {
    rect.min.distance(expected.min) < 1.0 && (rect.size() - expected.size()).length() < 1.0
}

/// Shows a test shell for the first card fixture task. The script must print READY.
pub(super) fn show_shell(
    ctx: &UiContext,
    app: &mut App,
    directory: &tempfile::TempDir,
    script: &str,
) {
    app.terminals
        .show_test_shell(ctx, "fixture-task-0", directory.path(), script);
    wait_for(ctx, app, "the test shell", |app| {
        app.terminals
            .shown_text()
            .is_some_and(|text| text.contains("READY"))
    });
}

pub(super) fn drag_title(ctx: &UiContext, app: &mut App, offset: Vec2) -> Rect {
    let title = text_position(&frame(ctx, app, Vec::new()), "Test shell");
    drag(ctx, app, title, title + offset);
    terminal_panel_rect(ctx)
}

pub(super) fn open_task_menu(ctx: &UiContext, app: &mut App) -> Rect {
    click(ctx, app, "First task");
    settle(ctx, app)
}

pub(super) fn drag_menu(ctx: &UiContext, app: &mut App, offset: Vec2) -> Rect {
    let menu = task_menu_rect(ctx);
    let grip = Pos2::new(menu.left() + 9.0, menu.center().y);
    drag(ctx, app, grip, grip + offset);
    task_menu_rect(ctx)
}

pub(super) fn scroll_menu(ctx: &UiContext, app: &mut App, delta: f32) {
    scroll_at(ctx, app, task_menu_rect(ctx).center(), delta);
}

pub(super) fn scroll_at(ctx: &UiContext, app: &mut App, pos: Pos2, delta: f32) {
    frame(ctx, app, vec![Event::PointerMoved(pos)]);
    let wheel = Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: vec2(0.0, delta),
        modifiers: Modifiers::NONE,
    };
    frame(ctx, app, vec![wheel]);
    for _ in 0..30 {
        frame(ctx, app, Vec::new());
    }
}

pub(super) fn settle(ctx: &UiContext, app: &mut App) -> Rect {
    for _ in 0..3 {
        frame(ctx, app, Vec::new());
    }
    task_menu_rect(ctx)
}

pub(super) const OVERVIEW: &str = egui_phosphor::regular::HOUSE;

pub(super) const MONITORING: &str = egui_phosphor::regular::HAND_EYE;

pub(super) const OUTPUTS: &str = egui_phosphor::regular::PACKAGE;

pub(super) const SETTINGS: &str = egui_phosphor::regular::GEAR_SIX;

pub(super) fn find_text_in(output: &FullOutput, area: Rect, label: &str) -> Option<Pos2> {
    fn find(shape: &Shape, area: Rect, label: &str) -> Option<Pos2> {
        match shape {
            Shape::Text(text) if text.galley.text() == label => {
                let center = text.pos + text.galley.rect.center().to_vec2();
                area.contains(center).then_some(center)
            }
            Shape::Vec(children) => children.iter().find_map(|shape| find(shape, area, label)),
            _ => None,
        }
    }

    output
        .shapes
        .iter()
        .find_map(|shape| find(&shape.shape, area, label))
}

pub(super) fn click_tab(ctx: &UiContext, app: &mut App, icon: &str) {
    let output = frame(ctx, app, Vec::new());
    let tab = find_text_in(&output, task_menu_rect(ctx), icon)
        .unwrap_or_else(|| panic!("the task card shows the tab {icon:?}"));
    click_at(ctx, app, tab);
}

pub(super) fn escape(ctx: &UiContext, app: &mut App, modifiers: Modifiers) {
    press(ctx, app, Key::Escape, modifiers);
}

pub(super) fn key_down(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

pub(super) fn key_up(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers,
    }
}

// egui-winit sends the text of a letter right after its key press.
pub(super) fn typed(letters: &str) -> Vec<Event> {
    letters
        .chars()
        .flat_map(|letter| {
            let key = Key::from_name(&letter.to_string())
                .unwrap_or_else(|| panic!("no key for {letter:?}"));
            [
                key_down(key, Modifiers::NONE),
                Event::Text(letter.into()),
                key_up(key, Modifiers::NONE),
            ]
        })
        .collect()
}

pub(super) fn typed_line(text: &str) -> Vec<Event> {
    vec![
        Event::Text(text.into()),
        key_down(Key::Enter, Modifiers::NONE),
        key_up(Key::Enter, Modifiers::NONE),
    ]
}

pub(super) fn press(ctx: &UiContext, app: &mut App, key: Key, modifiers: Modifiers) {
    frame(ctx, app, vec![key_down(key, modifiers)]);
    frame(ctx, app, vec![key_up(key, modifiers)]);
}

pub(super) fn fixture_repository(repo: &Path) {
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

pub(super) fn fixture_daemon(app_data: AppData) -> Mendaemon {
    Mendaemon::start(app_data).expect("start isolated local service")
}

pub(super) const TASK_CELL: HexCell = (0, 1);

pub(super) fn one_saved_task(
    directory: &tempfile::TempDir,
    ctx: &UiContext,
) -> (AppData, Mendaemon, App, String) {
    let repo = directory.path().join("Observatory");
    fixture_repository(&repo);
    let app_data = AppData::prepare(&directory.path().join("data")).expect("prepare fixture data");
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
    let ResponseBody::Mutation { change, .. } = request(Operation::CreateTerritoryTask {
        project_id: project.id,
        title: "First task".into(),
        objective: String::new(),
        hex: Some(TASK_CELL),
    }) else {
        panic!("expected a saved task");
    };
    let saved = SavedMap::new(app_data.clone(), ctx).expect("start the status feed");
    let world = runtime.block_on(load(&app_data)).expect("load saved map");
    let mut app = new_app(Map::from_world(world), saved);
    app.map.select(ctx, Some(TASK_CELL));
    let id = change.todo.id;
    wait_for(ctx, &mut app, "saved task data", |app| {
        app.saved.feed.run_state(&id).is_some()
    });
    (app_data, daemon, app, id)
}

pub(super) fn wait_for(ctx: &UiContext, app: &mut App, label: &str, done: impl Fn(&App) -> bool) {
    let until = Instant::now() + crate::ui::TEST_DEADLINE;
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
