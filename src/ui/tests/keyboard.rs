use eframe::egui::epaint::ColorMode;
use eframe::egui::{
    Color32, Context as UiContext, Event, FullOutput, Key, Modifiers, Pos2, Rect, Shape, vec2,
};

use super::support::{
    click, click_at, drag, escape, find_text, find_text_in, frame, map_fixture, press,
    task_menu_rect, text_position,
};
use crate::ui::map::forms::Draft;
use crate::ui::map::{CURSOR, GOLD, HexCell};
use crate::ui::{App, install_icon_font};

// 1.5 hexes at the default zoom, where a hex has a 60 point radius.
const MARGIN: f32 = 90.0;
const WINDOW: Rect = Rect {
    min: Pos2::ZERO,
    max: Pos2::new(1200.0, 810.0),
};

fn outline(output: &FullOutput, color: Color32) -> Option<Rect> {
    output.shapes.iter().find_map(|shape| match &shape.shape {
        Shape::Path(path)
            if path.points.len() == 6
                && matches!(path.stroke.color, ColorMode::Solid(stroke) if stroke == color) =>
        {
            Some(Rect::from_points(&path.points))
        }
        _ => None,
    })
}

fn fixture() -> (tempfile::TempDir, UiContext, App) {
    let directory = tempfile::tempdir().expect("private map data");
    let app = map_fixture(&directory);
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    (directory, ctx, app)
}

fn folder(app: &App) -> &str {
    match app.saved.form.as_ref().map(|form| &form.draft) {
        Some(Draft::Project { folder, .. }) => folder,
        _ => panic!("expected the open project form"),
    }
}

fn selection_clear_of_the_menu(ctx: &UiContext, output: &FullOutput) -> Pos2 {
    let menu = task_menu_rect(ctx);
    let hex = outline(output, GOLD).expect("the selection is outlined");
    assert!(
        !hex.intersects(menu) && menu.distance_to_pos(hex.center()) >= MARGIN - 0.5,
        "the selection {hex:?} is under or next to the task menu {menu:?}"
    );
    hex.center()
}

// A long objective makes the neighbor task's card taller than a reserved hex card.
fn with_a_tall_neighbor_card(app: &mut App) {
    app.map.world.tasks[1].objective =
        "Check that the map keeps the selected hex clear of the task menu. ".repeat(18);
}

fn shown_cursor(app: &App) -> Option<HexCell> {
    app.map.cursor.shown.then_some(app.map.cursor.cell)
}

#[test]
fn the_first_key_shows_the_cursor_and_later_keys_move_it() {
    let (_directory, ctx, mut app) = fixture();
    let start = frame(&ctx, &mut app, Vec::new());
    assert!(
        outline(&start, CURSOR).is_none(),
        "the cursor starts hidden"
    );

    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    assert_eq!(
        shown_cursor(&app),
        Some((0, 0)),
        "the first key only shows the cursor"
    );
    let shown = frame(&ctx, &mut app, Vec::new());
    let painted = outline(&shown, CURSOR).expect("the cursor is painted");
    assert!(
        painted
            .center()
            .distance(text_position(&shown, "First task"))
            < 2.0,
        "the cursor outlines the first project hex"
    );

    let moves = [
        (Key::L, (1, 0)),
        (Key::L, (2, -1)),
        (Key::H, (1, 0)),
        (Key::J, (1, 1)),
        (Key::K, (1, 0)),
        (Key::ArrowRight, (2, -1)),
        (Key::ArrowLeft, (1, 0)),
        (Key::ArrowDown, (1, 1)),
        (Key::ArrowUp, (1, 0)),
    ];
    for (key, cell) in moves {
        press(&ctx, &mut app, key, Modifiers::NONE);
        assert_eq!(shown_cursor(&app), Some(cell), "after {key:?}");
    }
    assert_eq!(
        app.map.selected, None,
        "moving the cursor does not open a hex"
    );

    press(&ctx, &mut app, Key::L, Modifiers::SHIFT);
    press(&ctx, &mut app, Key::L, Modifiers::COMMAND);
    assert_eq!(
        shown_cursor(&app),
        Some((1, 0)),
        "modified letters do not move"
    );
}

#[test]
fn enter_opens_the_cursor_hex_and_the_selection_follows_the_keys() {
    let (_directory, ctx, mut app) = fixture();
    frame(&ctx, &mut app, Vec::new());
    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    assert_eq!(
        app.map.selected, None,
        "the first Enter only shows the cursor"
    );
    assert_eq!(shown_cursor(&app), Some((0, 0)));

    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    assert_eq!(app.map.selected, Some((0, 0)));
    let card = frame(&ctx, &mut app, Vec::new());
    assert!(find_text_in(&card, task_menu_rect(&ctx), "First task").is_some());

    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    assert_eq!(
        app.map.selected,
        Some((1, 0)),
        "the selection moves with the cursor"
    );
    let card = frame(&ctx, &mut app, Vec::new());
    assert!(find_text_in(&card, task_menu_rect(&ctx), "Reserved hex").is_some());

    escape(&ctx, &mut app, Modifiers::NONE);
    assert_eq!(app.map.selected, None);
    assert_eq!(shown_cursor(&app), Some((1, 0)), "closing keeps the cursor");
    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    assert_eq!(shown_cursor(&app), Some((2, -1)));
    assert_eq!(app.map.selected, None, "a closed panel stays closed");
}

#[test]
fn zoom_keys_change_the_readout_and_keep_the_cursor_in_place() {
    let (_directory, ctx, mut app) = fixture();
    frame(&ctx, &mut app, Vec::new());
    let start = frame(&ctx, &mut app, Vec::new());
    assert!(find_text(&start, "Zoom 100%").is_some());
    let steps = [
        (Key::Plus, Modifiers::NONE, "Zoom 125%"),
        (Key::Equals, Modifiers::NONE, "Zoom 156%"),
        (Key::Minus, Modifiers::NONE, "Zoom 125%"),
        (Key::Minus, Modifiers::NONE, "Zoom 100%"),
        (Key::Minus, Modifiers::NONE, "Zoom 80%"),
        (Key::Plus, Modifiers::SHIFT, "Zoom 100%"),
    ];
    for (key, modifiers, readout) in steps {
        press(&ctx, &mut app, key, modifiers);
        let output = frame(&ctx, &mut app, Vec::new());
        assert!(
            find_text(&output, readout).is_some(),
            "{key:?} gives {readout}"
        );
    }
    let output = frame(&ctx, &mut app, Vec::new());
    assert!(
        outline(&output, CURSOR).is_none(),
        "zoom does not show the cursor"
    );
    let first = text_position(&output, "First task").x;
    assert!(
        (first - 600.0).abs() < 0.5,
        "a hidden cursor zooms around the middle"
    );

    for key in [Key::L, Key::L, Key::K] {
        press(&ctx, &mut app, key, Modifiers::NONE);
    }
    assert_eq!(shown_cursor(&app), Some((1, -1)));
    let before = text_position(&frame(&ctx, &mut app, Vec::new()), "Neighbor task").x;
    press(&ctx, &mut app, Key::Plus, Modifiers::NONE);
    let after = frame(&ctx, &mut app, Vec::new());
    assert!(find_text(&after, "Zoom 125%").is_some());
    assert!(
        (text_position(&after, "Neighbor task").x - before).abs() < 0.5,
        "the cursor hex stays in place"
    );
    assert!(
        (text_position(&after, "First task").x - (before - 1.25 * MARGIN)).abs() < 0.5,
        "the other hexes spread out from the cursor"
    );
}

#[test]
fn brackets_step_through_tasks_in_creation_order() {
    let (_directory, ctx, mut app) = fixture();
    frame(&ctx, &mut app, Vec::new());
    let steps = [
        (Key::CloseBracket, (1, -1)),
        (Key::CloseBracket, (1, -1)),
        (Key::OpenBracket, (0, 0)),
        (Key::OpenBracket, (0, 0)),
        (Key::J, (0, 1)),
        (Key::OpenBracket, (1, -1)),
    ];
    for (key, cell) in steps {
        press(&ctx, &mut app, key, Modifiers::NONE);
        assert_eq!(shown_cursor(&app), Some(cell), "after {key:?}");
    }
    assert_eq!(app.map.selected, None, "a closed panel stays closed");

    drag(
        &ctx,
        &mut app,
        Pos2::new(1000.0, 300.0),
        Pos2::new(280.0, 300.0),
    );
    press(&ctx, &mut app, Key::OpenBracket, Modifiers::NONE);
    let output = frame(&ctx, &mut app, Vec::new());
    assert!(
        (text_position(&output, "First task").x - WINDOW.center().x).abs() < 0.5,
        "the camera brings a task from out of sight to the middle"
    );

    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    assert_eq!(app.map.selected, Some((0, 0)));
    press(&ctx, &mut app, Key::CloseBracket, Modifiers::NONE);
    assert_eq!(app.map.selected, Some((1, -1)), "the selection follows");
    let card = frame(&ctx, &mut app, Vec::new());
    assert!(find_text_in(&card, task_menu_rect(&ctx), "Neighbor task").is_some());
}

#[test]
fn a_click_moves_the_cursor_to_the_clicked_hex() {
    let (_directory, ctx, mut app) = fixture();
    click(&ctx, &mut app, "Neighbor task");
    assert_eq!(app.map.selected, Some((1, -1)));
    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    assert_eq!(
        app.map.selected,
        Some((2, -2)),
        "keys continue from the click"
    );

    let (_directory, ctx, mut app) = fixture();
    click(&ctx, &mut app, "Neighbor task");
    escape(&ctx, &mut app, Modifiers::NONE);
    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    assert_eq!(
        shown_cursor(&app),
        Some((1, -1)),
        "the first key shows the cursor at the clicked hex"
    );
}

#[test]
fn after_a_drag_the_first_key_brings_the_cursor_to_the_view() {
    let (_directory, ctx, mut app) = fixture();
    frame(&ctx, &mut app, Vec::new());
    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    assert_eq!(shown_cursor(&app), Some((0, 0)));

    // Eight columns at 90 points each put (8, -4) in the middle and (0, 0) out of sight.
    drag(
        &ctx,
        &mut app,
        Pos2::new(1000.0, 300.0),
        Pos2::new(280.0, 300.0),
    );
    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    assert_eq!(
        shown_cursor(&app),
        Some((8, -4)),
        "the cursor comes to the view"
    );
    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    assert_eq!(shown_cursor(&app), Some((9, -4)));
    assert_eq!(app.map.selected, None);
}

#[test]
fn the_camera_keeps_the_cursor_clear_of_the_edges_and_the_task_menu() {
    let (_directory, ctx, mut app) = fixture();
    frame(&ctx, &mut app, Vec::new());
    // The empty hex (4, -2) sits four columns right of the first project.
    click_at(&ctx, &mut app, Pos2::new(960.0, 405.0));
    assert_eq!(app.map.selected, Some((4, -2)));
    let mut last = None;
    for _ in 0..8 {
        press(&ctx, &mut app, Key::J, Modifiers::NONE);
        let center = selection_clear_of_the_menu(&ctx, &frame(&ctx, &mut app, Vec::new()));
        assert!(
            WINDOW.shrink(MARGIN - 0.5).contains(center),
            "{center:?} is too close to the window edge"
        );
        last = Some(center);
    }
    let pinned = last.expect("the selection was drawn");
    let output = frame(&ctx, &mut app, Vec::new());
    assert_eq!(
        outline(&output, GOLD).map(|hex| hex.center()),
        Some(pinned),
        "the camera stops when the keys stop"
    );

    escape(&ctx, &mut app, Modifiers::NONE);
    for _ in 0..8 {
        press(&ctx, &mut app, Key::J, Modifiers::NONE);
    }
    let output = frame(&ctx, &mut app, Vec::new());
    let center = outline(&output, CURSOR)
        .expect("the cursor stays painted")
        .center();
    assert!(
        (center.y - (WINDOW.bottom() - MARGIN)).abs() < 0.5 && (center.x - pinned.x).abs() < 0.5,
        "without the menu the cursor stops 1.5 hexes above the bottom edge: {center:?}"
    );
}

#[test]
fn a_task_card_that_grows_after_a_step_does_not_cover_the_task() {
    let (_directory, ctx, mut app) = fixture();
    with_a_tall_neighbor_card(&mut app);
    frame(&ctx, &mut app, Vec::new());
    // This drag puts the neighbor task (1, -1) and the reserve (1, 0) below it
    // in the column where the task menu opens.
    let shift = vec2(310.0, 108.0);
    drag(
        &ctx,
        &mut app,
        Pos2::new(300.0, 300.0),
        Pos2::new(300.0, 300.0) + shift,
    );
    click_at(&ctx, &mut app, Pos2::new(690.0, 438.0) + shift);
    assert_eq!(app.map.selected, Some((1, 0)));
    for _ in 0..3 {
        frame(&ctx, &mut app, Vec::new());
    }

    press(&ctx, &mut app, Key::K, Modifiers::NONE);
    assert_eq!(app.map.selected, Some((1, -1)));
    for _ in 0..6 {
        selection_clear_of_the_menu(&ctx, &frame(&ctx, &mut app, Vec::new()));
    }
}

#[test]
fn enter_near_the_menu_moves_the_hex_clear_of_the_menu() {
    let (_directory, ctx, mut app) = fixture();
    with_a_tall_neighbor_card(&mut app);
    frame(&ctx, &mut app, Vec::new());
    let shift = vec2(310.0, 108.0);
    drag(
        &ctx,
        &mut app,
        Pos2::new(300.0, 300.0),
        Pos2::new(300.0, 300.0) + shift,
    );
    click(&ctx, &mut app, "Neighbor task");
    escape(&ctx, &mut app, Modifiers::NONE);
    assert_eq!(app.map.selected, None);

    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    assert_eq!(app.map.selected, Some((1, -1)));
    for _ in 0..3 {
        selection_clear_of_the_menu(&ctx, &frame(&ctx, &mut app, Vec::new()));
    }
}

#[test]
fn a_closed_menu_does_not_push_the_cursor_away() {
    let (_directory, ctx, mut app) = fixture();
    frame(&ctx, &mut app, Vec::new());
    click_at(&ctx, &mut app, Pos2::new(960.0, 405.0));
    escape(&ctx, &mut app, Modifiers::NONE);
    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    press(&ctx, &mut app, Key::K, Modifiers::NONE);
    assert_eq!(shown_cursor(&app), Some((4, -3)));
    let output = frame(&ctx, &mut app, Vec::new());
    let cursor = outline(&output, CURSOR).expect("the cursor is painted");
    assert!(
        (cursor.center().x - 960.0).abs() < 0.5,
        "the camera stays where the menu was: {cursor:?}"
    );
}

#[test]
fn an_open_form_keeps_the_map_keys() {
    let (_directory, ctx, mut app) = fixture();
    frame(&ctx, &mut app, Vec::new());
    click_at(&ctx, &mut app, Pos2::new(960.0, 405.0));
    click(&ctx, &mut app, "New project");
    frame(
        &ctx,
        &mut app,
        vec![
            Event::Key {
                key: Key::J,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
            Event::Text("j".into()),
        ],
    );
    assert_eq!(folder(&app), "j", "the focused field receives the text");
    assert_eq!(app.map.selected, Some((4, -2)));

    click(&ctx, &mut app, "Folder");
    assert!(!ctx.wants_keyboard_input(), "no field has focus");
    press(&ctx, &mut app, Key::J, Modifiers::NONE);
    assert_eq!(
        app.map.selected,
        Some((4, -2)),
        "the open form still owns the keys"
    );
    assert_eq!(folder(&app), "j");
}

#[test]
fn a_focused_widget_keeps_the_map_keys_until_escape() {
    let (_directory, ctx, mut app) = fixture();
    frame(&ctx, &mut app, Vec::new());
    click_at(&ctx, &mut app, Pos2::new(960.0, 405.0));
    press(&ctx, &mut app, Key::Tab, Modifiers::NONE);
    assert!(ctx.wants_keyboard_input(), "Tab focused the task menu");
    press(&ctx, &mut app, Key::J, Modifiers::NONE);
    assert_eq!(app.map.selected, Some((4, -2)));

    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(!ctx.wants_keyboard_input());
    assert_eq!(app.map.selected, None);
    press(&ctx, &mut app, Key::J, Modifiers::NONE);
    assert_eq!(
        shown_cursor(&app),
        Some((4, -2)),
        "the map has the keys again"
    );
}

#[test]
fn tab_does_not_take_the_map_keys() {
    let (_directory, ctx, mut app) = fixture();
    frame(&ctx, &mut app, Vec::new());
    press(&ctx, &mut app, Key::Tab, Modifiers::NONE);
    assert!(!ctx.wants_keyboard_input(), "Tab found nothing to focus");
    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    assert_eq!(shown_cursor(&app), Some((0, 0)));
}
