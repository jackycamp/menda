use std::fs;
use std::time::{Duration, Instant};

use eframe::egui::{
    Color32, Context as UiContext, Event, FullOutput, Key, Modifiers, PointerButton, Pos2, Rect,
    Shape, WidgetType, vec2,
};

use super::support::{
    MONITORING, OUTPUTS, OVERVIEW, PANEL_CORNER, SETTINGS, card_fixture, card_text, click,
    click_tab, drag, drag_menu, escape, find_text, find_text_in, fixture_daemon,
    fixture_repository, frame, frame_at, frame_on, key_down, key_up, map_fixture, new_app,
    open_task_menu, press, scroll_at, scroll_menu, settle, task_menu_rect, text_position, typed,
    wait_for,
};
use crate::app_data::AppData;
use crate::daemon::Mendaemon;
use crate::ipc::{Operation, ResponseBody, client};
use crate::ui::map::{Map, Status};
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

const TASK_CELL: (i32, i32) = (0, 1);

fn one_saved_task(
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

fn shown_status(app: &App, id: &str) -> Option<Status> {
    app.map
        .world
        .tasks
        .iter()
        .find(|task| task.id.as_deref() == Some(id))
        .map(|task| task.activity.kind)
}

fn saved_status(app_data: &AppData, id: &str) -> Option<String> {
    rusqlite::Connection::open(app_data.root.join("menda.db"))
        .expect("read store")
        .query_row("SELECT manual_status FROM tasks WHERE id=?1", [id], |row| {
            row.get(0)
        })
        .expect("saved status")
}

fn text_rows(output: &FullOutput, label: &str) -> Vec<f32> {
    fn collect(shape: &Shape, label: &str, rows: &mut Vec<f32>) {
        match shape {
            Shape::Text(text) if text.galley.text() == label => {
                rows.push(text.pos.y + text.galley.rect.center().y);
            }
            Shape::Vec(children) => {
                for shape in children {
                    collect(shape, label, rows);
                }
            }
            _ => {}
        }
    }
    let mut rows = Vec::new();
    for clipped in &output.shapes {
        collect(&clipped.shape, label, &mut rows);
    }
    rows
}

#[test]
fn the_overview_status_list_sets_and_clears_a_manual_status() {
    let directory = tempfile::tempdir().expect("private task status test directory");
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let (app_data, daemon, mut app, id) = one_saved_task(&directory, &ctx);

    let output = frame(&ctx, &mut app, Vec::new());
    let menu = task_menu_rect(&ctx);
    let label = find_text_in(&output, menu, "Status").expect("Overview shows the status list");
    let shown = find_text_in(&output, menu, "Automatic").expect("an unset status is Automatic");
    let start = find_text_in(&output, menu, "Open Codex").expect("the start buttons show");
    assert!(
        (label.y - shown.y).abs() < 1.0 && shown.y < start.y,
        "the status list shows above the start buttons: {label:?}, {shown:?}, {start:?}"
    );

    frame(&ctx, &mut app, typed("rn"));
    assert!(app.saved.form.is_some(), "the rename form is open");
    click(&ctx, &mut app, "Automatic");
    assert!(
        find_text(&frame(&ctx, &mut app, Vec::new()), "Blocked").is_none(),
        "the rename form disables the status list"
    );
    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(app.saved.form.is_none(), "Escape closes the rename form");
    assert_eq!(app.map.selected, Some(TASK_CELL));

    click(&ctx, &mut app, "Automatic");
    let output = frame(&ctx, &mut app, Vec::new());
    let choices = [
        "Idle",
        "Running",
        "Waiting on you",
        "Blocked",
        "Failed",
        "Completed",
        "Stopped",
    ];
    let rows: Vec<f32> = choices
        .iter()
        .map(|choice| match text_rows(&output, choice).as_slice() {
            [row] => *row,
            other => panic!("expected one {choice:?} in the list, found {other:?}"),
        })
        .collect();
    let step = rows[1] - rows[0];
    assert!(
        step > 0.0
            && rows
                .windows(2)
                .all(|pair| (pair[1] - pair[0] - step).abs() < 1.0),
        "the choices show in order: {rows:?}"
    );
    assert!(
        text_rows(&output, "Automatic")
            .iter()
            .any(|row| (rows[0] - row - step).abs() < 1.0),
        "Automatic is the first choice"
    );

    click(&ctx, &mut app, "Completed");
    wait_for(&ctx, &mut app, "the Completed status on the map", |app| {
        shown_status(app, &id) == Some(Status::Completed)
    });
    assert_eq!(saved_status(&app_data, &id).as_deref(), Some("completed"));
    assert_eq!(app.map.selected, Some(TASK_CELL), "the task stays selected");
    let output = frame(&ctx, &mut app, Vec::new());
    assert!(find_text(&output, "Task status · Completed").is_some());
    assert!(
        find_text_in(&output, menu, "Completed").is_some(),
        "the list shows the choice"
    );

    click(&ctx, &mut app, "Completed");
    click(&ctx, &mut app, "Automatic");
    wait_for(&ctx, &mut app, "the automatic status on the map", |app| {
        shown_status(app, &id) == Some(Status::Idle)
    });
    assert_eq!(saved_status(&app_data, &id), None);
    assert_eq!(app.map.selected, Some(TASK_CELL), "the task stays selected");
    assert!(card_text(&ctx, &mut app, "Automatic"));

    drop(app);
    daemon.stop().expect("stop isolated local service");
}

#[test]
fn a_stale_status_choice_shows_an_error_and_works_after_the_feed_catches_up() {
    let directory = tempfile::tempdir().expect("private task status test directory");
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let (app_data, daemon, mut app, id) = one_saved_task(&directory, &ctx);
    let database = rusqlite::Connection::open(app_data.root.join("menda.db")).expect("open store");
    database
        .execute("UPDATE tasks SET revision=revision+1 WHERE id=?1", [&id])
        .expect("change the revision without an event");

    let choose = |app: &mut App, choice: &str| {
        click(&ctx, app, "Automatic");
        click(&ctx, app, choice);
    };
    choose(&mut app, "Blocked");
    let error = "The task changed. Choose its status again.";
    let until = Instant::now() + crate::ui::TEST_DEADLINE;
    while !card_text(&ctx, &mut app, error) {
        assert!(
            Instant::now() < until,
            "timed out waiting for the stale error"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
    let output = frame(&ctx, &mut app, Vec::new());
    assert_eq!(
        text_color(&output, error),
        Some(Color32::LIGHT_RED),
        "the error is red"
    );
    assert_eq!(saved_status(&app_data, &id), None, "nothing is saved");
    assert_eq!(shown_status(&app, &id), Some(Status::Idle));

    let revision: i64 = database
        .query_row("SELECT revision FROM tasks WHERE id=?1", [&id], |row| {
            row.get(0)
        })
        .expect("saved revision");
    let renamed = runtime().expect("client runtime").block_on(client::request(
        &app_data,
        Operation::RenameTodo {
            id: id.clone(),
            expected_revision: revision,
            title: "Renamed task".into(),
        },
    ));
    assert!(matches!(renamed, Ok(ResponseBody::Mutation { .. })));
    wait_for(&ctx, &mut app, "the feed to catch up", |app| {
        app.saved
            .feed
            .run_state(&id)
            .is_some_and(|state| state.revision == revision + 1)
    });
    choose(&mut app, "Blocked");
    wait_for(&ctx, &mut app, "the Blocked status on the map", |app| {
        shown_status(app, &id) == Some(Status::Blocked)
    });
    assert_eq!(saved_status(&app_data, &id).as_deref(), Some("blocked"));
    assert!(
        !card_text(&ctx, &mut app, error),
        "a saved choice clears the error"
    );

    drop(app);
    daemon.stop().expect("stop isolated local service");
}

fn text_color(output: &FullOutput, label: &str) -> Option<Color32> {
    fn find(shape: &Shape, label: &str) -> Option<Color32> {
        match shape {
            Shape::Text(text) if text.galley.text() == label => text
                .galley
                .job
                .sections
                .first()
                .map(|section| section.format.color),
            Shape::Vec(children) => children.iter().find_map(|shape| find(shape, label)),
            _ => None,
        }
    }
    output
        .shapes
        .iter()
        .find_map(|clipped| find(&clipped.shape, label))
}

#[test]
fn the_status_list_waits_for_saved_task_data() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = card_fixture(&directory);
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    open_task_menu(&ctx, &mut app);
    assert!(card_text(&ctx, &mut app, "Waiting for saved task data."));
    click(&ctx, &mut app, "Automatic");
    assert!(
        !card_text(&ctx, &mut app, "Blocked"),
        "the status list does not open"
    );
}

#[test]
fn s_then_a_letter_sets_the_status_of_the_selected_task() {
    let directory = tempfile::tempdir().expect("private task status test directory");
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let (app_data, daemon, mut app, id) = one_saved_task(&directory, &ctx);
    let events = || -> i64 {
        rusqlite::Connection::open(app_data.root.join("menda.db"))
            .expect("read store")
            .query_row("SELECT count(*) FROM events", [], |row| row.get(0))
            .expect("count events")
    };

    frame(&ctx, &mut app, typed("sb"));
    wait_for(&ctx, &mut app, "the Blocked status on the map", |app| {
        shown_status(app, &id) == Some(Status::Blocked)
    });
    assert_eq!(saved_status(&app_data, &id).as_deref(), Some("blocked"));
    assert_eq!(app.map.selected, Some(TASK_CELL), "the task stays selected");

    let saved = events();
    frame(&ctx, &mut app, typed("sb"));
    std::thread::sleep(Duration::from_millis(300));
    settle(&ctx, &mut app);
    assert_eq!(events(), saved, "the same status sends nothing");

    frame(&ctx, &mut app, typed("sa"));
    wait_for(&ctx, &mut app, "the automatic status on the map", |app| {
        shown_status(app, &id) == Some(Status::Idle)
    });
    assert_eq!(saved_status(&app_data, &id), None);
    assert!(app.saved.form.is_none(), "s a does not open the task form");

    drop(app);
    daemon.stop().expect("stop isolated local service");
}

#[test]
fn escape_closes_an_open_status_list_before_the_menu() {
    let directory = tempfile::tempdir().expect("private task status test directory");
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let (_app_data, daemon, mut app, _id) = one_saved_task(&directory, &ctx);
    let list_shown = |app: &mut App| card_text(&ctx, app, "Blocked");

    click(&ctx, &mut app, "Automatic");
    assert!(list_shown(&mut app), "the list opens");
    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(!list_shown(&mut app), "Escape closes the list");
    assert_eq!(app.map.selected, Some(TASK_CELL), "the menu stays open");
    escape(&ctx, &mut app, Modifiers::NONE);
    assert_eq!(app.map.selected, None, "the next Escape closes the menu");

    app.map.select(&ctx, Some(TASK_CELL));
    settle(&ctx, &mut app);
    click(&ctx, &mut app, "Automatic");
    assert!(list_shown(&mut app), "the list opens again");
    app.map.select(&ctx, Some((5, -2)));
    settle(&ctx, &mut app);
    app.map.select(&ctx, Some(TASK_CELL));
    settle(&ctx, &mut app);
    assert!(!list_shown(&mut app), "another card closes the list");

    drop(app);
    daemon.stop().expect("stop isolated local service");
}
