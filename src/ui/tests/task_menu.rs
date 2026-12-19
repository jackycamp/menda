use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{
    Context as UiContext, Event, FullOutput, Key, Modifiers, PointerButton, Pos2, Rect, Shape,
    WidgetType, vec2,
};

use super::support::{
    MONITORING, OUTPUTS, OVERVIEW, PANEL_CORNER, SETTINGS, app_with_claude_home, card_fixture,
    card_text, click, click_tab, drag, drag_menu, escape, find_text, find_text_in, fixture_daemon,
    fixture_repository, frame, frame_at, frame_on, key_down, key_up, map_fixture, new_app,
    open_task_menu, press, scroll_at, scroll_menu, settle, task_menu_rect, text_position, wait_for,
};
use crate::app_data::AppData;
use crate::core::agent::Provider;
use crate::core::usage::claude::folder_name;
use crate::daemon::Mendaemon;
use crate::ipc::{Operation, ResponseBody, Task, client};
use crate::ui::map::Map;
use crate::ui::task_menu::keys::MenuKeys;
use crate::ui::{App, SELECTED_FILL, SavedMap, install_icon_font, load, runtime};

const TABS: [&str; 4] = [OVERVIEW, MONITORING, OUTPUTS, SETTINGS];

fn selected_tab(ctx: &UiContext, app: &mut App) -> &'static str {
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
                .find_map(|shape| match &shape.shape {
                    Shape::Path(path) if path.points.len() == 6 => {
                        (Rect::from_points(&path.points).center().distance(center) < 1.0)
                            .then_some(path.fill)
                    }
                    _ => None,
                })
                .is_some_and(|fill| fill == SELECTED_FILL)
        })
        .collect();
    match selected.as_slice() {
        [icon] => icon,
        other => panic!("expected one selected tab, found {other:?}"),
    }
}

#[test]
fn task_menu_opens_at_its_default_size_and_scrolls_long_content() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = card_fixture(&directory);
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let menu = open_task_menu(&ctx, &mut app);
    assert!(
        menu.right_bottom().distance(PANEL_CORNER) < 1.0,
        "the menu is 18 points from the corner: {menu:?}"
    );
    assert!(
        (menu.size() - vec2(450.0, 342.0)).length() < 1.0,
        "a short card shows in a menu of the default size: {menu:?}"
    );

    app.map.world.tasks[0].activity.detail = Some("Line\n".repeat(40));
    assert_eq!(
        settle(&ctx, &mut app),
        menu,
        "long content keeps the menu size"
    );
    let output = frame(&ctx, &mut app, Vec::new());
    assert!(
        find_text_in(&output, menu, OVERVIEW).is_none(),
        "the long status detail pushes the tabs out of the menu"
    );

    scroll_menu(&ctx, &mut app, -600.0);
    let output = frame(&ctx, &mut app, Vec::new());
    assert!(
        find_text_in(&output, menu, OVERVIEW).is_some(),
        "the wheel scrolls the tabs into the menu"
    );
    assert_eq!(task_menu_rect(&ctx), menu, "scrolling keeps the menu size");
}

fn text_and_clip(output: &FullOutput, label: &str) -> Option<(Rect, Rect)> {
    fn find(shape: &Shape, label: &str) -> Option<Rect> {
        match shape {
            Shape::Text(text) if text.galley.text() == label => {
                Some(text.galley.rect.translate(text.pos.to_vec2()))
            }
            Shape::Vec(children) => children.iter().find_map(|shape| find(shape, label)),
            _ => None,
        }
    }
    output
        .shapes
        .iter()
        .find_map(|clipped| find(&clipped.shape, label).map(|text| (text, clipped.clip_rect)))
}

fn toggle_instructions(ctx: &UiContext, app: &mut App) -> FullOutput {
    click(ctx, app, "Instructions");
    for _ in 0..10 {
        frame(ctx, app, Vec::new());
    }
    frame(ctx, app, Vec::new())
}

#[test]
fn long_instructions_scroll_and_collapse_below_the_start_buttons_on_overview_only() {
    let directory = tempfile::tempdir().expect("private task menu test directory");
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
    let objective = (1..=40)
        .map(|line| format!("Step {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let ResponseBody::Mutation { change, .. } = request(Operation::CreateTerritoryTask {
        project_id: project.id,
        title: "First task".into(),
        objective: objective.clone(),
        hex: Some((0, 0)),
    }) else {
        panic!("expected a saved task");
    };
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let saved = SavedMap::new(app_data.clone(), &ctx).expect("start the status feed");
    let world = runtime.block_on(load(&app_data)).expect("load saved map");
    let mut app = new_app(Map::from_world(world), saved);
    let menu = open_task_menu(&ctx, &mut app);
    wait_for(&ctx, &mut app, "saved task data", |app| {
        app.saved.feed.run_state(&change.todo.id).is_some()
    });

    let output = frame(&ctx, &mut app, Vec::new());
    let tabs = find_text_in(&output, menu, OVERVIEW).expect("the tabs show in the menu");
    let start = find_text_in(&output, menu, "Open Codex").expect("the start buttons show");
    let header = find_text_in(&output, menu, "Instructions").expect("the header shows");
    let (text, area) = text_and_clip(&output, &objective).expect("Overview shows the instructions");
    assert!(
        tabs.y < start.y && start.y < header.y && header.y < area.top(),
        "the tabs, the start buttons, the header, and the instructions show in this order: \
         {tabs:?}, {start:?}, {header:?}, {area:?}"
    );
    let (_, card) = text_and_clip(&output, "Open Codex").expect("the start buttons show");
    assert!(
        menu.contains_rect(area) && (area.bottom() - card.bottom()).abs() < 0.5,
        "the instructions fill the menu to its bottom: {area:?} in {card:?}"
    );
    assert!(text.height() > 2.0 * area.height(), "{text:?}");

    scroll_at(&ctx, &mut app, start, -200.0);
    assert_eq!(
        find_text_in(&frame(&ctx, &mut app, Vec::new()), menu, OVERVIEW),
        Some(tabs),
        "the menu has nothing more to scroll"
    );

    scroll_at(&ctx, &mut app, area.center(), -200.0);
    let output = frame(&ctx, &mut app, Vec::new());
    let (scrolled, _) = text_and_clip(&output, &objective).expect("the instructions stay shown");
    assert!(
        scrolled.top() < text.top() - 100.0,
        "the wheel scrolls the instructions: {text:?} to {scrolled:?}"
    );
    assert_eq!(
        find_text_in(&output, menu, "Open Codex"),
        Some(start),
        "the start buttons stay in place"
    );
    assert_eq!(
        find_text_in(&output, menu, OVERVIEW),
        Some(tabs),
        "the tabs stay in place"
    );

    escape(&ctx, &mut app, Modifiers::NONE);
    assert_eq!(app.map.selected, None, "Escape closes the menu");
    assert_eq!(open_task_menu(&ctx, &mut app), menu);
    let output = frame(&ctx, &mut app, Vec::new());
    let (reopened, _) = text_and_clip(&output, &objective).expect("the instructions show again");
    assert!(
        (reopened.top() - text.top()).abs() < 0.5,
        "the instructions start at their top again: {text:?} to {reopened:?}"
    );

    let collapsed = toggle_instructions(&ctx, &mut app);
    assert!(
        text_and_clip(&collapsed, &objective).is_none(),
        "the header hides the instructions"
    );
    assert_eq!(
        find_text_in(&collapsed, menu, "Open Codex"),
        Some(start),
        "the start buttons stay in place"
    );
    let expanded = toggle_instructions(&ctx, &mut app);
    assert!(
        text_and_clip(&expanded, &objective).is_some(),
        "the header shows the instructions again"
    );

    for tab in [MONITORING, OUTPUTS, SETTINGS] {
        click_tab(&ctx, &mut app, tab);
        let output = frame(&ctx, &mut app, Vec::new());
        assert!(
            text_and_clip(&output, &objective).is_none()
                && find_text(&output, "Instructions").is_none(),
            "{tab:?} hides the instructions"
        );
    }

    drop(app);
    daemon.stop().expect("stop isolated local service");
}

fn menu_shows(ctx: &UiContext, app: &mut App, label: &str) -> bool {
    let output = frame(ctx, app, Vec::new());
    find_text_in(&output, task_menu_rect(ctx), label).is_some()
}

#[test]
fn every_opening_of_a_card_starts_at_its_top() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = card_fixture(&directory);
    for task in &mut app.map.world.tasks {
        task.activity.detail = Some("Line\n".repeat(40));
    }
    let ctx = UiContext::default();
    open_task_menu(&ctx, &mut app);
    scroll_menu(&ctx, &mut app, -600.0);
    assert!(
        !menu_shows(&ctx, &mut app, "First task"),
        "the wheel scrolls the first card"
    );

    escape(&ctx, &mut app, Modifiers::NONE);
    assert_eq!(app.map.selected, None, "Escape closes the menu");
    open_task_menu(&ctx, &mut app);
    assert!(
        menu_shows(&ctx, &mut app, "First task"),
        "the first card opens again at its top"
    );

    scroll_menu(&ctx, &mut app, -600.0);
    assert!(
        !menu_shows(&ctx, &mut app, "First task"),
        "the wheel scrolls the first card again"
    );
    app.map.select(&ctx, Some((1, -1)));
    settle(&ctx, &mut app);
    assert!(
        menu_shows(&ctx, &mut app, "Neighbor task"),
        "the next card opens at its top"
    );
    app.map.select(&ctx, Some((0, 0)));
    settle(&ctx, &mut app);
    assert!(
        menu_shows(&ctx, &mut app, "First task"),
        "the first card opens at its top after the next card"
    );
}

#[test]
fn a_moved_task_menu_stays_in_place_when_the_card_changes() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
    let ctx = UiContext::default();
    let start = open_task_menu(&ctx, &mut app);
    let moved = drag_menu(&ctx, &mut app, vec2(-300.0, -400.0));
    assert!(
        moved.min.distance(start.min - vec2(300.0, 400.0)) < 1.0,
        "the menu follows the pointer: {start:?} to {moved:?}"
    );

    app.map.select(&ctx, Some((5, -2)));
    for frame_number in 0..6 {
        frame(&ctx, &mut app, Vec::new());
        assert_eq!(
            task_menu_rect(&ctx),
            moved,
            "the empty hex card keeps the menu in frame {frame_number}"
        );
    }
    click(&ctx, &mut app, "New project");
    assert!(app.saved.form.is_some(), "the project form is open");
    for frame_number in 0..6 {
        frame(&ctx, &mut app, Vec::new());
        assert_eq!(
            task_menu_rect(&ctx),
            moved,
            "the project form keeps the menu in frame {frame_number}"
        );
    }
}

#[test]
fn task_card_starts_on_overview_and_shows_each_section_in_its_tab() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = card_fixture(&directory);
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    open_task_menu(&ctx, &mut app);
    assert_eq!(selected_tab(&ctx, &mut app), OVERVIEW);
    let overview = frame(&ctx, &mut app, Vec::new());
    assert!(find_text(&overview, "Waiting for saved task data.").is_some());
    assert!(find_text(&overview, "Delete").is_none());

    for (tab, shown, hidden) in [
        (MONITORING, "No plan yet.", "Delete"),
        (OUTPUTS, "No outputs yet.", "Delete"),
        (SETTINGS, "Delete", "No outputs yet."),
        (OVERVIEW, "Waiting for saved task data.", "Delete"),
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
            find_text(&output, "Waiting for saved task data.").is_some(),
            "{tab:?} keeps the daemon status visible"
        );
        for label in [
            "Prompt",
            "Enter a prompt for Codex",
            "Run",
            "Stop",
            "Open agent session",
        ] {
            assert!(
                find_text(&output, label).is_none(),
                "{tab:?} hides {label:?}"
            );
        }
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
    install_icon_font(&ctx);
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
    install_icon_font(&ctx);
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
fn ctrl_tab_steps_through_the_tabs_without_moving_the_focus() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = card_fixture(&directory);
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    open_task_menu(&ctx, &mut app);
    let linux_ctrl = Modifiers::CTRL | Modifiers::COMMAND;
    for (modifiers, shown) in [
        (Modifiers::CTRL, MONITORING),
        (linux_ctrl, OUTPUTS),
        (Modifiers::CTRL, SETTINGS),
        (Modifiers::CTRL, OVERVIEW),
        (Modifiers::CTRL | Modifiers::SHIFT, SETTINGS),
        (linux_ctrl | Modifiers::SHIFT, OUTPUTS),
    ] {
        press(&ctx, &mut app, Key::Tab, modifiers);
        assert_eq!(selected_tab(&ctx, &mut app), shown, "after {modifiers:?}");
        assert!(!ctx.wants_keyboard_input(), "{modifiers:?} moved the focus");
    }

    press(&ctx, &mut app, Key::Tab, Modifiers::NONE);
    assert!(ctx.wants_keyboard_input(), "Tab focused the task menu");
    press(&ctx, &mut app, Key::Tab, Modifiers::CTRL);
    assert_eq!(
        selected_tab(&ctx, &mut app),
        OUTPUTS,
        "a focused widget keeps Ctrl+Tab"
    );
}

#[test]
fn escape_cancels_a_live_key_wait_but_closes_the_menu_after_the_timeout() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = card_fixture(&directory);
    app.menu_keys = MenuKeys::new(Duration::from_secs(1));
    let ctx = UiContext::default();
    let press_at = |app: &mut App, key, time| {
        frame_at(&ctx, app, vec![key_down(key, Modifiers::NONE)], Some(time));
        frame_at(&ctx, app, vec![key_up(key, Modifiers::NONE)], Some(time));
    };
    open_task_menu(&ctx, &mut app);
    press_at(&mut app, Key::C, 10.0);
    press_at(&mut app, Key::Escape, 10.875);
    assert_eq!(app.map.selected, Some((0, 0)), "Escape cancels the wait");
    press_at(&mut app, Key::Escape, 11.0);
    assert_eq!(app.map.selected, None, "the next Escape closes the menu");

    open_task_menu(&ctx, &mut app);
    press_at(&mut app, Key::C, 20.0);
    press_at(&mut app, Key::Escape, 21.0);
    assert_eq!(app.map.selected, None, "the wait has ended");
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
        grown.right_bottom().distance(PANEL_CORNER) < 1.0,
        "the bottom-right corner stays in place: {grown:?}"
    );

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
    app.map.world.tasks[0].activity.detail = Some("Step\n".repeat(80));
    let ctx = UiContext::default();
    let start = open_task_menu(&ctx, &mut app);
    let neighbor = text_position(&frame(&ctx, &mut app, Vec::new()), "Neighbor task");
    let moved = drag_menu(&ctx, &mut app, vec2(-300.0, -10.0));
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
fn task_menu_stays_on_a_smaller_screen() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
    app.map.world.tasks[0].activity.detail = Some("Step\n".repeat(80));
    let ctx = UiContext::default();
    open_task_menu(&ctx, &mut app);
    let small = Rect::from_min_size(Pos2::ZERO, vec2(700.0, 520.0));
    for _ in 0..2 {
        frame_on(&ctx, &mut app, small, Vec::new());
    }
    let menu = task_menu_rect(&ctx);
    assert!(
        small.contains_rect(menu),
        "the menu fits the minimum window: {menu:?}"
    );
}

#[test]
fn task_menu_deletes_a_task_or_all_of_its_data() {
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
    let hidden = create("Hide this task", (0, 1));
    let erased = create("Erase this task", (1, 0));
    let artifacts = app_data.root.join("artifacts").join(&erased.id);
    fs::create_dir_all(artifacts.join("executions/old")).expect("task artifacts");
    fs::write(artifacts.join("executions/old/stdout.log"), "old output").expect("artifact log");

    let ctx = UiContext::default();
    let saved = SavedMap::new(app_data.clone(), &ctx).expect("start the status feed");
    let world = runtime.block_on(load(&app_data)).expect("load saved map");
    let mut app = new_app(Map::from_world(world), saved);
    let select = |ctx: &UiContext, app: &mut App, cell, id: &str| {
        app.map.select(ctx, Some(cell));
        wait_for(ctx, app, "task menu", |app| {
            app.saved.feed.run_state(id).is_some()
        });
    };
    let database = rusqlite::Connection::open(app_data.root.join("menda.db")).expect("read store");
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
    daemon.stop().expect("stop isolated local service");
}

struct UsageFixture {
    directory: tempfile::TempDir,
    repo: PathBuf,
    app_data: AppData,
    runtime: tokio::runtime::Runtime,
    daemon: Option<Mendaemon>,
    project: String,
}

impl UsageFixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("private task usage test directory");
        let repo = directory.path().join("Observatory");
        fixture_repository(&repo);
        let repo = repo.canonicalize().expect("canonical fixture checkout");
        let app_data =
            AppData::prepare(&directory.path().join("data")).expect("prepare fixture data");
        let daemon = Some(fixture_daemon(app_data.clone()));
        let mut fixture = Self {
            directory,
            repo,
            app_data,
            runtime: runtime().expect("client runtime"),
            daemon,
            project: String::new(),
        };
        let ResponseBody::Project { project, .. } = fixture.request(Operation::RegisterProject {
            repo_path: fixture.repo.to_string_lossy().into_owned(),
            name: None,
            hex: Some((0, 0)),
        }) else {
            panic!("expected a saved project");
        };
        fixture.project = project.id;
        fixture
    }

    fn request(&self, operation: Operation) -> ResponseBody {
        self.runtime
            .block_on(client::request(&self.app_data, operation))
            .expect("fixture daemon response")
    }

    fn task(&self, title: &str, hex: (i32, i32)) -> Task {
        let ResponseBody::Mutation { change, .. } = self.request(Operation::CreateTerritoryTask {
            project_id: self.project.clone(),
            title: title.into(),
            objective: "Count the tokens.".into(),
            hex: Some(hex),
        }) else {
            panic!("expected a saved task");
        };
        change.todo
    }

    fn start(&self, task: &Task, provider: Provider) -> (String, Option<String>) {
        let ResponseBody::InteractiveLaunch {
            execution_id,
            session_id,
            ..
        } = self.request(Operation::StartInteractive {
            id: task.id.clone(),
            provider,
            parent_execution_id: None,
            owner_pid: std::process::id(),
        })
        else {
            panic!("expected an interactive launch");
        };
        (execution_id, session_id)
    }

    fn exit(&self, execution_id: String) {
        let exited = self.request(Operation::InteractiveExited {
            execution_id,
            exit_code: Some(0),
        });
        assert!(
            matches!(exited, ResponseBody::Mutation { .. }),
            "{exited:?}"
        );
    }

    fn claude_home(&self) -> PathBuf {
        self.directory.path().join("claude")
    }

    fn transcript(&self, session_id: &str) -> PathBuf {
        self.claude_home()
            .join("projects")
            .join(folder_name(&self.repo))
            .join(format!("{session_id}.jsonl"))
    }

    fn app(&self, ctx: &UiContext) -> App {
        install_icon_font(ctx);
        let saved = SavedMap::new(self.app_data.clone(), ctx).expect("start the status feed");
        let world = self
            .runtime
            .block_on(load(&self.app_data))
            .expect("load saved map");
        app_with_claude_home(Map::from_world(world), saved, &self.claude_home())
    }
}

impl Drop for UsageFixture {
    fn drop(&mut self) {
        if let Some(daemon) = self.daemon.take() {
            let _ = daemon.stop();
        }
    }
}

fn opus_reply(id: &str, input: u64, write_1h: u64, read: u64, output: u64) -> String {
    let line = serde_json::json!({
        "type": "assistant",
        "requestId": format!("req-{id}"),
        "message": {
            "id": id,
            "model": "claude-opus-5-5",
            "role": "assistant",
            "usage": {
                "input_tokens": input,
                "cache_creation_input_tokens": write_1h,
                "cache_read_input_tokens": read,
                "output_tokens": output,
                "cache_creation": {
                    "ephemeral_5m_input_tokens": 0,
                    "ephemeral_1h_input_tokens": write_1h,
                },
                "inference_geo": "global",
                "speed": "standard",
            },
        },
    });
    format!("{line}\n")
}

fn append(file: &Path, text: &str) {
    fs::create_dir_all(file.parent().expect("transcript folder")).expect("transcript folder");
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .and_then(|mut opened| opened.write_all(text.as_bytes()))
        .expect("write transcript");
}

fn texts(output: &FullOutput) -> Vec<(String, Pos2)> {
    fn collect(shape: &Shape, found: &mut Vec<(String, Pos2)>) {
        match shape {
            Shape::Text(text) => found.push((
                text.galley.text().to_owned(),
                text.pos + text.galley.rect.center().to_vec2(),
            )),
            Shape::Vec(children) => children.iter().for_each(|shape| collect(shape, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for clipped in &output.shapes {
        collect(&clipped.shape, &mut found);
    }
    found
}

fn usage_row(output: &FullOutput, menu: Rect, label: &str) -> Option<String> {
    let label = find_text_in(output, menu, label)?;
    texts(output)
        .into_iter()
        .filter(|(_, at)| menu.contains(*at) && (at.y - label.y).abs() < 2.0 && at.x > label.x)
        .min_by(|(_, a), (_, b)| a.x.total_cmp(&b.x))
        .map(|(text, _)| text)
}

fn wait_for_row(ctx: &UiContext, app: &mut App, label: &str, value: &str) {
    let deadline = Instant::now() + crate::ui::TEST_DEADLINE;
    loop {
        let output = frame(ctx, app, Vec::new());
        let shown = usage_row(&output, task_menu_rect(ctx), label);
        if shown.as_deref() == Some(value) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {label} {value}; shown {shown:?}"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn select_task(ctx: &UiContext, app: &mut App, cell: (i32, i32), id: &str) {
    app.map.select(ctx, Some(cell));
    wait_for(ctx, app, "the token use of the task", |app| {
        app.saved.feed.run_state(id).is_some() && app.task_menu.usage_settled(id)
    });
}

const RESUME: &str = "Resume agent session";

#[test]
fn overview_shows_the_claude_token_use_and_cost_between_the_session_control_and_the_instructions() {
    let fixture = UsageFixture::new();
    let counted = fixture.task("Counted task", (0, 0));
    let quiet = fixture.task("Quiet task", (1, 0));
    let codex = fixture.task("Codex task", (0, 1));
    let (execution, session) = fixture.start(&counted, Provider::Claude);
    let session = session.expect("Claude sessions have an ID from the start");
    fixture.exit(execution);
    let (codex_execution, _) = fixture.start(&codex, Provider::Codex);
    fixture.exit(codex_execution);
    append(
        &fixture.transcript(&session),
        &[
            serde_json::json!({ "type": "user", "message": { "role": "user", "content": "Go" } })
                .to_string(),
            "\n".into(),
            opus_reply("msg-1", 1186, 99166, 4947601, 23088),
        ]
        .concat(),
    );
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    select_task(&ctx, &mut app, (0, 0), &counted.id);

    let output = frame(&ctx, &mut app, Vec::new());
    let menu = task_menu_rect(&ctx);
    let control = find_text_in(&output, menu, RESUME).expect("the resume control shows");
    let tokens = find_text_in(&output, menu, "Tokens used").expect("the token use shows");
    let cost = find_text_in(&output, menu, "Estimated cost").expect("the cost shows");
    let header = find_text_in(&output, menu, "Instructions").expect("the instructions show");
    assert!(
        control.y < tokens.y && tokens.y < cost.y && cost.y < header.y,
        "the session control, the token use, the cost, and the instructions show in this \
         order: {control:?}, {tokens:?}, {cost:?}, {header:?}"
    );
    assert_eq!(
        usage_row(&output, menu, "Tokens used").as_deref(),
        Some("123.4K")
    );
    assert_eq!(
        usage_row(&output, menu, "Estimated cost").as_deref(),
        Some("$2.25")
    );
    let mut block: Vec<_> = texts(&output)
        .into_iter()
        .filter(|(_, at)| menu.contains(*at) && control.y + 2.0 < at.y && at.y < header.y - 2.0)
        .map(|(text, _)| text)
        .collect();
    block.sort();
    assert_eq!(block, ["$2.25", "123.4K", "Estimated cost", "Tokens used"]);

    let mut time = ctx.input(|input| input.time) + 1.0;
    let value = find_text_in(&output, menu, "123.4K").expect("the token count shows");
    for step in [30.0, 20.0, 10.0, 0.0] {
        time += 0.02;
        let pointer = Event::PointerMoved(value - vec2(step, 0.0));
        frame_at(&ctx, &mut app, vec![pointer], Some(time));
    }
    frame_at(&ctx, &mut app, Vec::new(), Some(time + 1.0));
    let hovered = frame_at(&ctx, &mut app, Vec::new(), Some(time + 1.1));
    let hover = texts(&hovered)
        .into_iter()
        .map(|(text, _)| text)
        .find(|text| text.starts_with("Input: "))
        .expect("hover shows the token counts");
    assert_eq!(
        hover,
        [
            "Input: 1,186",
            "Cache write: 99,166",
            "Cache read: 4,947,601",
            "Output: 23,088",
            "Tokens used does not count cache reads.",
            "Estimated at API list prices from Claude Code transcripts.",
            "Claude Code's internal calls, such as compaction, are not counted.",
        ]
        .join("\n")
    );
    frame(
        &ctx,
        &mut app,
        vec![Event::PointerMoved(Pos2::new(10.0, 10.0))],
    );

    for tab in [MONITORING, OUTPUTS, SETTINGS] {
        click_tab(&ctx, &mut app, tab);
        let output = frame(&ctx, &mut app, Vec::new());
        for label in ["Tokens used", "Estimated cost", "123.4K"] {
            assert!(
                find_text(&output, label).is_none(),
                "{tab:?} hides {label:?}"
            );
        }
    }

    for (cell, task) in [((1, 0), &quiet), ((0, 1), &codex)] {
        select_task(&ctx, &mut app, cell, &task.id);
        let output = frame(&ctx, &mut app, Vec::new());
        assert!(
            find_text(&output, "Instructions").is_some(),
            "{} shows its Overview",
            task.title
        );
        for label in [
            "Tokens used",
            "Estimated cost",
            "Token usage is not available.",
        ] {
            assert!(
                find_text(&output, label).is_none(),
                "{} hides {label:?}",
                task.title
            );
        }
    }
}

#[test]
fn the_token_use_of_an_active_claude_session_refreshes_every_five_seconds() {
    let fixture = UsageFixture::new();
    let task = fixture.task("Active task", (0, 0));
    let (_, session) = fixture.start(&task, Provider::Claude);
    let transcript = fixture.transcript(&session.expect("a Claude session ID"));
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    select_task(&ctx, &mut app, (0, 0), &task.id);
    wait_for_row(&ctx, &mut app, "Tokens used", "0");
    wait_for_row(&ctx, &mut app, "Estimated cost", "$0.00");

    let later = |ctx: &UiContext, app: &mut App, seconds: f64| {
        let now = ctx.input(|input| input.time);
        frame_at(ctx, app, Vec::new(), Some(now + seconds));
    };
    append(
        &transcript,
        &opus_reply("msg-1", 1186, 99166, 4947601, 23088),
    );
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(20));
        later(&ctx, &mut app, 0.5);
    }
    wait_for(&ctx, &mut app, "no early refresh", |app| {
        app.task_menu.usage_settled(&task.id)
    });
    let output = frame(&ctx, &mut app, Vec::new());
    assert_eq!(
        usage_row(&output, task_menu_rect(&ctx), "Tokens used").as_deref(),
        Some("0"),
        "the token use waits for the next refresh"
    );

    later(&ctx, &mut app, 6.0);
    wait_for_row(&ctx, &mut app, "Tokens used", "123.4K");
    wait_for_row(&ctx, &mut app, "Estimated cost", "$2.25");

    append(&transcript, &opus_reply("msg-2", 1000, 0, 0, 2_000_000));
    later(&ctx, &mut app, 6.0);
    wait_for_row(&ctx, &mut app, "Tokens used", "2.1M");
    wait_for_row(&ctx, &mut app, "Estimated cost", "$42.25");
}
