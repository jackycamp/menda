//! Exercise map geometry and the egui input path.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui::{
    Color32, Event, FullOutput, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape,
    WidgetType, vec2,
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

/// The map fixture with saved task IDs, so the selected task shows its card.
fn card_fixture(directory: &tempfile::TempDir) -> App {
    let mut app = map_fixture(directory);
    for (index, task) in app.map.world.tasks.iter_mut().enumerate() {
        task.id = Some(format!("fixture-task-{index}"));
    }
    app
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

fn card_text(ctx: &UiContext, app: &mut App, label: &str) -> bool {
    find_text(&frame(ctx, app, Vec::new()), label).is_some()
}

fn card_text_matching(ctx: &UiContext, app: &mut App, matches: impl Fn(&str) -> bool) -> bool {
    find_text_matching(&frame(ctx, app, Vec::new()), matches).is_some()
}

fn text_position(output: &FullOutput, label: &str) -> Pos2 {
    find_text(output, label)
        .unwrap_or_else(|| panic!("could not find {label:?} in the displayed frame"))
}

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

fn settings_button_center(output: &FullOutput, map_rect: Rect) -> Pos2 {
    fn find(shape: &Shape, map_rect: Rect) -> Option<Pos2> {
        match shape {
            Shape::Path(path) if path.points.len() == 6 => {
                let rect = Rect::from_points(&path.points);
                (rect.width() > 23.0
                    && rect.width() < 26.0
                    && rect.height() > 27.0
                    && rect.height() < 29.0
                    && rect.bottom() < map_rect.top())
                .then_some(rect.center())
            }
            Shape::Vec(children) => children.iter().find_map(|shape| find(shape, map_rect)),
            _ => None,
        }
    }

    output
        .shapes
        .iter()
        .find_map(|shape| find(&shape.shape, map_rect))
        .expect("the hex settings button is above the minimap")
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

fn drag(ctx: &UiContext, app: &mut App, from: Pos2, to: Pos2) {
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

fn task_menu_rect(ctx: &UiContext) -> Rect {
    ctx.memory(|memory| memory.area_rect(map::task_menu_id()))
        .expect("the task menu is shown")
}

fn open_task_menu(ctx: &UiContext, app: &mut App) -> Rect {
    click(ctx, app, "First task");
    settle(ctx, app)
}

fn settle(ctx: &UiContext, app: &mut App) -> Rect {
    for _ in 0..3 {
        frame(ctx, app, Vec::new());
    }
    task_menu_rect(ctx)
}

const OVERVIEW: &str = egui_phosphor::regular::HOUSE;
const MONITORING: &str = egui_phosphor::regular::HAND_EYE;
const OUTPUTS: &str = egui_phosphor::regular::PACKAGE;
const SETTINGS: &str = egui_phosphor::regular::GEAR_SIX;
const TABS: [&str; 4] = [OVERVIEW, MONITORING, OUTPUTS, SETTINGS];

/// Find `label` only where its center is inside `area`.
fn find_text_in(output: &FullOutput, area: Rect, label: &str) -> Option<Pos2> {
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

/// Click the task card tab with `icon`. The minimap settings button also shows a gear.
fn click_tab(ctx: &UiContext, app: &mut App, icon: &str) {
    let output = frame(ctx, app, Vec::new());
    let tab = find_text_in(&output, task_menu_rect(ctx), icon)
        .unwrap_or_else(|| panic!("the task card shows the tab {icon:?}"));
    click_at(ctx, app, tab);
}

/// Return the task card tab that is drawn as selected.
fn selected_tab(ctx: &UiContext, app: &mut App) -> &'static str {
    fn fill_at(shape: &Shape, point: Pos2) -> Option<Color32> {
        match shape {
            Shape::Path(path) if path.points.len() == 6 => {
                (Rect::from_points(&path.points).center().distance(point) < 1.0)
                    .then_some(path.fill)
            }
            Shape::Vec(children) => children.iter().find_map(|shape| fill_at(shape, point)),
            _ => None,
        }
    }

    let output = frame(ctx, app, Vec::new());
    let menu = task_menu_rect(ctx);
    let selected: Vec<_> = TABS
        .into_iter()
        .filter(|icon| {
            let center = find_text_in(&output, menu, icon)
                .unwrap_or_else(|| panic!("the task card shows the tab {icon:?}"));
            output
                .shapes
                .iter()
                .find_map(|shape| fill_at(&shape.shape, center))
                .is_some_and(|fill| fill == hex_button::SELECTED_FILL)
        })
        .collect();
    match selected.as_slice() {
        [icon] => icon,
        other => panic!("expected one selected tab, found {other:?}"),
    }
}

const MENU_CORNER: Pos2 = Pos2::new(1182.0, 792.0);

#[test]
fn task_menu_starts_in_the_bottom_right_corner_and_fits_its_content() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
    let ctx = UiContext::default();
    let menu = open_task_menu(&ctx, &mut app);
    assert!(
        menu.right_bottom().distance(MENU_CORNER) < 1.0,
        "the menu is 18 points from the corner: {menu:?}"
    );
    assert!(
        (menu.width() - 352.0).abs() < 1.0 && menu.height() < 200.0,
        "the menu has the default width and fits a short task: {menu:?}"
    );

    app.map.world.tasks[0].objective = "Line\n".repeat(10);
    let taller = settle(&ctx, &mut app);
    assert!(
        taller.right_bottom().distance(MENU_CORNER) < 1.0
            && taller.height() > menu.height() + 100.0,
        "the menu grows upward with its content: {menu:?} to {taller:?}"
    );

    app.map.world.tasks[0].objective.clear();
    let shorter = settle(&ctx, &mut app);
    assert!(
        shorter.right_bottom().distance(MENU_CORNER) < 1.0
            && (shorter.height() - menu.height()).abs() < 1.0,
        "the menu shrinks back to its first size: {menu:?} to {shorter:?}"
    );
}

#[test]
fn task_card_starts_on_overview_and_shows_each_section_in_its_tab() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = card_fixture(&directory);
    let ctx = UiContext::default();
    hex_button::install_fonts(&ctx);
    open_task_menu(&ctx, &mut app);
    assert_eq!(selected_tab(&ctx, &mut app), OVERVIEW);
    let overview = frame(&ctx, &mut app, Vec::new());
    assert!(find_text(&overview, "Prompt").is_some());
    assert!(find_text(&overview, "Delete").is_none());

    for (tab, shown, hidden) in [
        (MONITORING, "No sessions or plan yet.", "Prompt"),
        (OUTPUTS, "No outputs yet.", "Delete"),
        (SETTINGS, "Delete", "Prompt"),
        (OVERVIEW, "Prompt", "Delete"),
    ] {
        click_tab(&ctx, &mut app, tab);
        assert_eq!(selected_tab(&ctx, &mut app), tab);
        let output = frame(&ctx, &mut app, Vec::new());
        assert!(
            find_text(&output, shown).is_some(),
            "{tab:?} shows {shown:?}"
        );
        assert!(
            find_text(&output, hidden).is_none(),
            "{tab:?} hides {hidden:?}"
        );
        assert!(
            find_text(&output, "Waiting for the daemon.").is_some(),
            "{tab:?} keeps the daemon status visible"
        );
    }
}

#[test]
fn each_task_card_tab_names_itself_on_hover_and_to_assistive_technology() {
    // Tooltips depend on input time, so every frame here gives an explicit, increasing time.
    fn later(
        ctx: &UiContext,
        app: &mut App,
        time: &mut f64,
        seconds: f64,
        events: Vec<Event>,
    ) -> FullOutput {
        *time += seconds;
        frame_at(ctx, app, events, Some(*time))
    }

    let directory = tempfile::tempdir().expect("private map data");
    let mut app = card_fixture(&directory);
    let ctx = UiContext::default();
    hex_button::install_fonts(&ctx);
    open_task_menu(&ctx, &mut app);
    let mut time = 10.0;
    for (icon, name) in TABS
        .into_iter()
        .zip(["Overview", "Monitoring", "Outputs", "Settings"])
    {
        let away = Event::PointerMoved(Pos2::new(10.0, 10.0));
        let output = later(&ctx, &mut app, &mut time, 1.0, vec![away]);
        let tab = find_text_in(&output, task_menu_rect(&ctx), icon)
            .unwrap_or_else(|| panic!("the task card shows the tab {name:?}"));
        assert!(
            find_text(&output, name).is_none(),
            "no {name:?} before hover"
        );
        // egui shows a tooltip only after the pointer moves with some speed, well after a click.
        for step in [30.0, 20.0, 10.0, 0.0] {
            let pointer = Event::PointerMoved(tab - vec2(0.0, step));
            later(&ctx, &mut app, &mut time, 0.02, vec![pointer]);
        }
        // A new tooltip area measures itself in its first frame and shows in the next frame.
        later(&ctx, &mut app, &mut time, 1.0, Vec::new());
        let hovered = later(&ctx, &mut app, &mut time, 0.1, Vec::new());
        assert!(find_text(&hovered, name).is_some(), "hover shows {name:?}");

        let mut clicked = Vec::new();
        for pressed in [true, false] {
            let press = Event::PointerButton {
                pos: tab,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let output = later(&ctx, &mut app, &mut time, 0.05, vec![press]);
            clicked.extend(output.platform_output.events);
        }
        assert!(
            clicked.iter().any(|event| matches!(
                event,
                eframe::egui::output::OutputEvent::Clicked(info)
                    if info.label.as_deref() == Some(name) && info.typ == WidgetType::Button
            )),
            "the {name:?} tab reports its name: {clicked:?}"
        );
    }
}

#[test]
fn task_card_returns_to_overview_for_another_task_and_after_reselection() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = card_fixture(&directory);
    let ctx = UiContext::default();
    hex_button::install_fonts(&ctx);
    open_task_menu(&ctx, &mut app);
    click_tab(&ctx, &mut app, SETTINGS);
    assert_eq!(selected_tab(&ctx, &mut app), SETTINGS);

    click(&ctx, &mut app, "Neighbor task");
    settle(&ctx, &mut app);
    assert_eq!(app.map.selected, Some((1, -1)));
    assert_eq!(selected_tab(&ctx, &mut app), OVERVIEW, "another task");

    click_tab(&ctx, &mut app, OUTPUTS);
    escape(&ctx, &mut app, Modifiers::NONE);
    assert_eq!(app.map.selected, None);
    click(&ctx, &mut app, "Neighbor task");
    settle(&ctx, &mut app);
    assert_eq!(selected_tab(&ctx, &mut app), OVERVIEW, "a reselected task");
}

#[test]
fn task_menu_resizes_from_its_left_and_top_edges() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
    let ctx = UiContext::default();
    let start = open_task_menu(&ctx, &mut app);
    let left = Pos2::new(start.left() + 0.5, start.center().y);
    drag(&ctx, &mut app, left, left - vec2(120.0, 0.0));
    let top = Pos2::new(start.center().x - 60.0, start.top() + 0.5);
    drag(&ctx, &mut app, top, top - vec2(0.0, 80.0));
    let grown = task_menu_rect(&ctx);
    assert!(
        (grown.width() - start.width() - 120.0).abs() < 1.0
            && (grown.height() - start.height() - 80.0).abs() < 1.0,
        "the menu grows with the pointer: {start:?} to {grown:?}"
    );
    assert!(
        grown.right_bottom().distance(MENU_CORNER) < 1.0,
        "the bottom-right corner stays in place: {grown:?}"
    );

    app.map.world.tasks[0].objective = "Line\n".repeat(10);
    let kept = settle(&ctx, &mut app);
    assert_eq!(kept, grown, "the menu keeps the height that the user chose");

    let corner = grown.left_top() + vec2(0.5, 0.5);
    drag(&ctx, &mut app, corner, Pos2::new(1150.0, 780.0));
    let smallest = task_menu_rect(&ctx);
    assert!(
        (smallest.width() - 330.0).abs() < 1.0 && (smallest.height() - 94.0).abs() < 1.0,
        "the menu stops at its minimum size: {smallest:?}"
    );
    assert!(
        ctx.screen_rect().contains_rect(smallest),
        "the menu stays on the screen: {smallest:?}"
    );

    let left = Pos2::new(smallest.left() + 0.5, smallest.center().y);
    drag(&ctx, &mut app, left, Pos2::new(0.0, left.y));
    let widest = task_menu_rect(&ctx);
    assert!(
        (widest.width() - 790.0).abs() < 1.0,
        "the menu stops at its maximum width: {widest:?}"
    );
}

#[test]
fn dragging_the_task_menu_background_moves_only_the_menu() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
    app.map.world.tasks[0].objective = "Step\n".repeat(80);
    let ctx = UiContext::default();
    let start = open_task_menu(&ctx, &mut app);
    let neighbor = text_position(&frame(&ctx, &mut app, Vec::new()), "Neighbor task");
    let grip = Pos2::new(start.left() + 9.0, start.center().y);
    drag(&ctx, &mut app, grip, grip - vec2(300.0, 10.0));
    let moved = task_menu_rect(&ctx);
    assert!(
        moved.min.distance(start.min - vec2(300.0, 10.0)) < 1.0 && moved.size() == start.size(),
        "the menu follows the pointer: {start:?} to {moved:?}"
    );
    let blank = moved.center_bottom() - vec2(0.0, 40.0);
    drag(&ctx, &mut app, blank, blank + vec2(100.0, 20.0));
    let again = task_menu_rect(&ctx);
    assert!(
        again.min.distance(moved.min + vec2(100.0, 20.0)) < 1.0,
        "a drag on blank scrolling content also moves the menu: {moved:?} to {again:?}"
    );
    assert_eq!(app.map.selected, Some((0, 0)), "the selection stays");
    assert_eq!(
        text_position(&frame(&ctx, &mut app, Vec::new()), "Neighbor task"),
        neighbor,
        "the map camera does not pan"
    );
}

#[test]
fn terminal_panel_stays_in_the_corner_after_the_menu_moves() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
    let ctx = UiContext::default();
    let start = open_task_menu(&ctx, &mut app);
    let grip = Pos2::new(start.left() + 9.0, start.center().y);
    drag(&ctx, &mut app, grip, grip - vec2(300.0, 100.0));
    assert!(
        task_menu_rect(&ctx).right_bottom().distance(MENU_CORNER) > 100.0,
        "the menu moved away from the corner"
    );
    for _ in 0..2 {
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 810.0))),
                ..Default::default()
            },
            |ctx| {
                map::terminal_panel(ctx, |ui| {
                    ui.allocate_space(vec2(400.0, 200.0));
                });
            },
        );
    }
    let terminal = ctx
        .memory(|memory| memory.area_rect(eframe::egui::Id::new("task-command")))
        .expect("the terminal panel is shown");
    assert!(
        terminal.right_bottom().distance(MENU_CORNER) < 1.0,
        "the terminal panel stays in the corner after the menu moves: {terminal:?}"
    );
}

#[test]
fn task_menu_stays_on_a_smaller_screen() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
    app.map.world.tasks[0].objective = "Step\n".repeat(80);
    let ctx = UiContext::default();
    open_task_menu(&ctx, &mut app);
    let small = Rect::from_min_size(Pos2::ZERO, vec2(700.0, 520.0));
    for _ in 0..2 {
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(small),
                ..Default::default()
            },
            |ctx| app.draw(ctx),
        );
    }
    let menu = task_menu_rect(&ctx);
    assert!(
        small.contains_rect(menu),
        "the menu fits the minimum window: {menu:?}"
    );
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
    frame(&ctx, &mut app, Vec::new());
    let first = frame(&ctx, &mut app, Vec::new());
    let map_rect = minimap_surface(&first);
    assert!(
        map_rect.left() < 40.0 && (750.0..795.0).contains(&map_rect.bottom()),
        "the minimap fits in the bottom left of the window: {map_rect:?}"
    );
    assert!(find_text(&first, "WORLD MAP").is_none());
    assert!(find_text(&first, "⚙ Settings").is_none());
    let settings = settings_button_center(&first, map_rect);
    assert!(
        (settings.x - map_rect.left()).abs() < 10.0 && settings.y + 14.0 < map_rect.top() - 8.0,
        "the separate settings button sits above the left edge"
    );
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

    let settings = settings_button_center(&moved, minimap_surface(&moved));
    let before_settings = text_position(&moved, "First task");
    click_at(&ctx, &mut app, settings);
    let after_settings = frame(&ctx, &mut app, Vec::new());
    assert!(
        text_position(&after_settings, "First task").distance(before_settings) < 1.0,
        "the settings button does not change the camera"
    );
    assert_eq!(app.map.selected, None, "settings does not select a tile");
}

#[test]
fn settings_button_shows_the_gear_icon_in_its_hexagon() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
    let ctx = UiContext::default();
    hex_button::install_fonts(&ctx);
    frame(&ctx, &mut app, Vec::new());
    let output = frame(&ctx, &mut app, Vec::new());
    let settings = settings_button_center(&output, minimap_surface(&output));
    let icon = text_position(&output, egui_phosphor::regular::GEAR_SIX);
    assert!(
        icon.distance(settings) < 2.0,
        "the gear icon is centered in the hexagon: {icon:?} and {settings:?}"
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
    let small_settings = settings_button_center(&small_output, small_map);
    assert!(small_settings.y > 14.0, "settings fits above the minimap");
    assert!(
        small_map.bottom() < 520.0,
        "the minimap fits the minimum window"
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

    drop(app);
    request(Operation::Shutdown);
    daemon
        .join()
        .expect("join fixture daemon")
        .expect("fixture daemon result");
}

#[test]
fn task_menu_deletes_a_task_or_all_of_its_data() {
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
    let hidden = create("Hide this task", (0, 1));
    let erased = create("Erase this task", (1, 0));
    let artifacts = paths.root.join("artifacts").join(&erased.id);
    fs::create_dir_all(artifacts.join("executions/old")).expect("task artifacts");
    fs::write(artifacts.join("executions/old/stdout.log"), "old output").expect("artifact log");

    let ctx = UiContext::default();
    let saved = SavedMap::new(paths.clone(), &ctx).expect("start the status feed");
    let world = runtime.block_on(load(&paths)).expect("load saved map");
    let mut app = App::new(Map::from_world(world), saved);
    let select = |ctx: &UiContext, app: &mut App, cell, id: &str| {
        app.map.select(ctx, Some(cell));
        wait_for(ctx, app, "task menu", |app| {
            app.saved.feed.run_state(id).is_some()
        });
    };
    let database = rusqlite::Connection::open(paths.root.join("menda.db")).expect("read store");
    let rows = |id: &str| -> (i64, i64) {
        database
            .query_row(
                "SELECT count(*),count(deleted_at) FROM tasks WHERE id=?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("count saved task")
    };

    select(&ctx, &mut app, (0, 1), &hidden.id);
    let overview = frame(&ctx, &mut app, Vec::new());
    assert!(
        find_text(&overview, "Delete").is_none(),
        "Overview has no Delete"
    );
    click_tab(&ctx, &mut app, SETTINGS);
    click(&ctx, &mut app, "Delete");
    assert!(card_text(&ctx, &mut app, "Delete this task?"));
    click_tab(&ctx, &mut app, OVERVIEW);
    click_tab(&ctx, &mut app, SETTINGS);
    assert!(
        !card_text(&ctx, &mut app, "Delete this task?"),
        "leaving Settings cancels the choices"
    );
    click(&ctx, &mut app, "Delete");
    let choices = frame(&ctx, &mut app, Vec::new());
    for label in [
        "Delete this task?",
        "Delete task",
        "Delete all data",
        "Cancel",
    ] {
        assert!(find_text(&choices, label).is_some(), "shows {label:?}");
    }
    click(&ctx, &mut app, "Cancel");
    let menu = frame(&ctx, &mut app, Vec::new());
    assert!(
        find_text(&menu, "Delete all data").is_none(),
        "Cancel closes the choices"
    );
    assert!(find_text(&menu, "Delete").is_some());

    click(&ctx, &mut app, "Delete");
    click(&ctx, &mut app, "Delete task");
    wait_for(&ctx, &mut app, "hidden task leaves the map", |app| {
        app.map.selected.is_none() && app.map.world.tasks.len() == 1
    });
    assert_eq!(
        rows(&hidden.id),
        (1, 1),
        "the task record stays, marked deleted"
    );

    select(&ctx, &mut app, (1, 0), &erased.id);
    click_tab(&ctx, &mut app, SETTINGS);
    click(&ctx, &mut app, "Delete");
    click(&ctx, &mut app, "Delete all data");
    wait_for(&ctx, &mut app, "erased task leaves the map", |app| {
        app.map.selected.is_none() && app.map.world.tasks.is_empty()
    });
    assert_eq!(rows(&erased.id), (0, 0), "the task record is gone");
    assert!(!artifacts.exists(), "task artifacts are gone");
    assert!(repo.join(".git").exists(), "the repository stays");

    drop(app);
    request(Operation::Shutdown);
    daemon
        .join()
        .expect("join fixture daemon")
        .expect("fixture daemon result");
}

#[path = "terminal/integration_tests.rs"]
mod terminal_tests;
