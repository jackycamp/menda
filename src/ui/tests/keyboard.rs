use eframe::egui::epaint::ColorMode;
use eframe::egui::{
    Color32, Context as UiContext, Event, FullOutput, Key, Modifiers, Pos2, Rect, Shape, Vec2, vec2,
};

use super::support::{
    SCREEN, card_fixture, click, click_at, drag, drag_title, escape, find_text, find_text_in,
    find_text_matching, frame, key_down, map_fixture, open_task_menu, press, show_shell,
    task_menu_rect, terminal_panel_rect, text_position, typed, wait_for,
};
use crate::ui::map::forms::{Draft, Form};
use crate::ui::map::{BLOCKED, CURSOR, HexCell, basis};
use crate::ui::{App, install_icon_font, task_menu};

// The default zoom draws a hex with a 60 point radius, and the camera keeps
// 1.5 hexes of margin.
const RADIUS: f32 = 60.0;
const COLUMN: f32 = 1.5 * RADIUS;
const MARGIN: f32 = 1.5 * RADIUS;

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

// Where the fixture draws a hex before any pan or zoom: the first project is at the screen center.
fn hex_point(cell: HexCell) -> Pos2 {
    SCREEN.center() + basis(cell) * RADIUS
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
    let hex = outline(output, CURSOR).expect("the selection is outlined");
    assert!(
        !hex.intersects(menu) && menu.distance_to_pos(hex.center()) >= MARGIN - 0.5,
        "the selection {hex:?} is under or next to the task menu {menu:?}"
    );
    hex.center()
}

// The drag puts the task (1, -1) and the reserve (1, 0) below it in the task
// menu's column.
fn task_in_the_menu_column() -> (tempfile::TempDir, UiContext, App, Vec2) {
    let (directory, ctx, mut app) = fixture();
    frame(&ctx, &mut app, Vec::new());
    let shift = vec2(310.0, 108.0);
    let start = Pos2::new(300.0, 300.0);
    drag(&ctx, &mut app, start, start + shift);
    (directory, ctx, app, shift)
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
        app.map.shown_cursor(),
        Some((0, 0)),
        "the first key only shows the cursor"
    );
    let shown = frame(&ctx, &mut app, Vec::new());
    let painted = outline(&shown, CURSOR).expect("the cursor is painted");
    assert!(
        painted.contains(text_position(&shown, "First task")),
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
        assert_eq!(app.map.shown_cursor(), Some(cell), "after {key:?}");
    }
    assert_eq!(
        app.map.selected, None,
        "moving the cursor does not open a hex"
    );

    press(&ctx, &mut app, Key::L, Modifiers::SHIFT);
    press(&ctx, &mut app, Key::L, Modifiers::COMMAND);
    assert_eq!(
        app.map.shown_cursor(),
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
    assert_eq!(app.map.shown_cursor(), Some((0, 0)));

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
    assert_eq!(
        app.map.shown_cursor(),
        Some((1, 0)),
        "closing keeps the cursor"
    );
    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    assert_eq!(app.map.shown_cursor(), Some((2, -1)));
    assert_eq!(app.map.selected, None, "a closed panel stays closed");

    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    assert_eq!(app.map.selected, Some((2, -1)));
    escape(&ctx, &mut app, Modifiers::SHIFT);
    assert_eq!(app.map.selected, None, "Shift+Escape also closes the panel");
    assert_eq!(app.map.shown_cursor(), Some((2, -1)));
}

#[test]
fn zoom_keys_ignore_a_hidden_or_off_screen_cursor() {
    let (_directory, ctx, mut app) = fixture();
    click(&ctx, &mut app, "Neighbor task");
    escape(&ctx, &mut app, Modifiers::NONE);
    let (center, _) = app.map.viewpoint();
    press(&ctx, &mut app, Key::Plus, Modifiers::NONE);
    let (after, zoom) = app.map.viewpoint();
    assert!((zoom - 125.0).abs() < 1e-3, "zoom {zoom}");
    assert!(
        (after - center).length() < 1e-3,
        "a hidden cursor moved the center {center:?} to {after:?}"
    );
    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    assert_eq!(app.map.shown_cursor(), Some((1, -1)));
    drag(
        &ctx,
        &mut app,
        Pos2::new(1000.0, 300.0),
        Pos2::new(100.0, 300.0),
    );
    let (center, _) = app.map.viewpoint();
    press(&ctx, &mut app, Key::Minus, Modifiers::NONE);
    let (after, _) = app.map.viewpoint();
    assert!(
        (after - center).length() < 1e-3,
        "an off-screen cursor moved the center {center:?} to {after:?}"
    );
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

    for key in [Key::L, Key::L, Key::K] {
        press(&ctx, &mut app, key, Modifiers::NONE);
    }
    assert_eq!(app.map.shown_cursor(), Some((1, -1)));
    let before = text_position(&frame(&ctx, &mut app, Vec::new()), "Neighbor task").x;
    press(&ctx, &mut app, Key::Plus, Modifiers::NONE);
    let after = frame(&ctx, &mut app, Vec::new());
    assert!(find_text(&after, "Zoom 125%").is_some());
    assert!(
        (text_position(&after, "Neighbor task").x - before).abs() < 0.5,
        "the cursor hex stays in place"
    );
    assert!(
        (text_position(&after, "First task").x - (before - 1.25 * COLUMN)).abs() < 0.5,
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
        assert_eq!(app.map.shown_cursor(), Some(cell), "after {key:?}");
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
        (text_position(&output, "First task").x - SCREEN.center().x).abs() < 0.5,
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
        app.map.shown_cursor(),
        Some((1, -1)),
        "the first key shows the cursor at the clicked hex"
    );
}

#[test]
fn after_a_drag_the_first_key_brings_the_cursor_to_the_view() {
    let (_directory, ctx, mut app) = fixture();
    frame(&ctx, &mut app, Vec::new());
    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    assert_eq!(app.map.shown_cursor(), Some((0, 0)));

    // Eight columns at 90 points each put (8, -4) in the middle and (0, 0) out of sight.
    drag(
        &ctx,
        &mut app,
        Pos2::new(1000.0, 300.0),
        Pos2::new(280.0, 300.0),
    );
    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    assert_eq!(
        app.map.shown_cursor(),
        Some((8, -4)),
        "the cursor comes to the view"
    );
    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    assert_eq!(app.map.shown_cursor(), Some((9, -4)));
    assert_eq!(app.map.selected, None);
}

#[test]
fn the_camera_keeps_the_cursor_clear_of_the_edges_and_the_task_menu() {
    let (_directory, ctx, mut app) = fixture();
    frame(&ctx, &mut app, Vec::new());
    click_at(&ctx, &mut app, hex_point((4, -2)));
    assert_eq!(app.map.selected, Some((4, -2)));
    let mut last = None;
    for _ in 0..8 {
        press(&ctx, &mut app, Key::J, Modifiers::NONE);
        let center = selection_clear_of_the_menu(&ctx, &frame(&ctx, &mut app, Vec::new()));
        assert!(
            SCREEN.shrink(MARGIN - 0.5).contains(center),
            "{center:?} is too close to the window edge"
        );
        last = Some(center);
    }
    let pinned = last.expect("the selection was drawn");
    let output = frame(&ctx, &mut app, Vec::new());
    assert_eq!(
        outline(&output, CURSOR).map(|hex| hex.center()),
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
        (center.y - (SCREEN.bottom() - MARGIN)).abs() < 0.5 && (center.x - pinned.x).abs() < 0.5,
        "without the menu the cursor stops 1.5 hexes above the bottom edge: {center:?}"
    );
}

#[test]
fn a_step_into_the_menu_column_moves_the_hex_clear_of_the_menu() {
    let (_directory, ctx, mut app, shift) = task_in_the_menu_column();
    click_at(&ctx, &mut app, hex_point((1, 0)) + shift);
    assert_eq!(app.map.selected, Some((1, 0)));
    for _ in 0..3 {
        frame(&ctx, &mut app, Vec::new());
    }

    let task = text_position(&frame(&ctx, &mut app, Vec::new()), "Neighbor task");
    press(&ctx, &mut app, Key::K, Modifiers::NONE);
    assert_eq!(app.map.selected, Some((1, -1)));
    for _ in 0..6 {
        selection_clear_of_the_menu(&ctx, &frame(&ctx, &mut app, Vec::new()));
    }
    assert!(
        task_menu_rect(&ctx).contains(task),
        "the card covers where the task was"
    );
}

#[test]
fn enter_near_the_menu_moves_the_hex_clear_of_the_menu() {
    let (_directory, ctx, mut app, _) = task_in_the_menu_column();
    click(&ctx, &mut app, "Neighbor task");
    escape(&ctx, &mut app, Modifiers::NONE);
    assert_eq!(app.map.selected, None);

    let task = text_position(&frame(&ctx, &mut app, Vec::new()), "Neighbor task");
    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    let output = frame(&ctx, &mut app, vec![key_down(Key::Enter, Modifiers::NONE)]);
    assert_eq!(app.map.selected, Some((1, -1)));
    selection_clear_of_the_menu(&ctx, &output);
    for _ in 0..3 {
        selection_clear_of_the_menu(&ctx, &frame(&ctx, &mut app, Vec::new()));
    }
    assert!(
        task_menu_rect(&ctx).contains(task),
        "the card covers where the task was"
    );
}

#[test]
fn the_first_enter_moves_the_hex_clear_of_the_menu_once_it_opens() {
    let (_directory, ctx, mut app, _) = task_in_the_menu_column();
    let menu = ctx.memory(|memory| memory.area_rect(task_menu::task_menu_id()));
    assert_eq!(menu, None, "the menu has not opened yet");
    press(&ctx, &mut app, Key::CloseBracket, Modifiers::NONE);
    assert_eq!(app.map.shown_cursor(), Some((1, -1)));

    let task = text_position(&frame(&ctx, &mut app, Vec::new()), "Neighbor task");
    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    assert_eq!(app.map.selected, Some((1, -1)));
    for _ in 0..3 {
        selection_clear_of_the_menu(&ctx, &frame(&ctx, &mut app, Vec::new()));
    }
    assert!(
        task_menu_rect(&ctx).contains(task),
        "the card covers where the task was"
    );
}

#[test]
fn enter_after_the_terminal_hides_moves_the_hex_clear_of_where_the_menu_opens() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = card_fixture(&directory);
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    let menu_size = open_task_menu(&ctx, &mut app).size();
    show_shell(&ctx, &mut app, &directory, "echo READY; exec sleep 60");
    let corner = terminal_panel_rect(&ctx).min;
    drag_title(&ctx, &mut app, -corner.to_vec2());
    escape(&ctx, &mut app, Modifiers::SHIFT);
    assert!(!app.terminals.shown(), "Shift+Escape hides the terminal");
    assert_eq!(app.map.selected, None, "Shift+Escape also closes the card");

    let next_menu = Rect::from_min_size(Pos2::ZERO, menu_size);
    let start = Pos2::new(900.0, 300.0);
    drag(&ctx, &mut app, start, start - vec2(420.0, 205.0));
    press(&ctx, &mut app, Key::CloseBracket, Modifiers::NONE);
    let cursor = outline(&frame(&ctx, &mut app, Vec::new()), CURSOR).expect("the cursor");
    assert!(
        next_menu.contains(cursor.center()),
        "the menu will open over the cursor {cursor:?}"
    );

    let output = frame(&ctx, &mut app, vec![key_down(Key::Enter, Modifiers::NONE)]);
    assert!(app.map.selected.is_some(), "Enter opens the hex");
    assert!(
        task_menu_rect(&ctx).min.distance(next_menu.min) < 1.0,
        "the menu opens where the terminal was: {:?}",
        task_menu_rect(&ctx)
    );
    selection_clear_of_the_menu(&ctx, &output);
    let (center, _) = app.map.viewpoint();
    for _ in 0..3 {
        selection_clear_of_the_menu(&ctx, &frame(&ctx, &mut app, Vec::new()));
    }
    let (after, _) = app.map.viewpoint();
    assert!(
        (after - center).length() < 1e-3,
        "the camera moved after the menu opened: {center:?} to {after:?}"
    );
}

#[test]
fn a_later_selection_cancels_the_reveal_after_enter() {
    let (_directory, ctx, mut app, _) = task_in_the_menu_column();
    press(&ctx, &mut app, Key::CloseBracket, Modifiers::NONE);
    frame(&ctx, &mut app, vec![key_down(Key::Enter, Modifiers::NONE)]);
    assert_eq!(app.map.selected, Some((1, -1)));

    app.map.select(&ctx, Some((0, 0)));
    let (center, _) = app.map.viewpoint();
    frame(&ctx, &mut app, Vec::new());
    let (after, _) = app.map.viewpoint();
    assert!(
        (after - center).length() < 1e-3,
        "the camera moved for an old selection: {center:?} to {after:?}"
    );
}

#[test]
fn the_reveal_after_enter_lapses_when_the_map_misses_the_next_frame() {
    let (_directory, ctx, mut app, _) = task_in_the_menu_column();
    press(&ctx, &mut app, Key::CloseBracket, Modifiers::NONE);
    frame(
        &ctx,
        &mut app,
        vec![
            key_down(Key::Enter, Modifiers::NONE),
            key_down(Key::Tab, Modifiers::NONE),
        ],
    );
    assert_eq!(app.map.selected, Some((1, -1)));
    let before = outline(&frame(&ctx, &mut app, Vec::new()), CURSOR).expect("the selection");
    assert!(ctx.wants_keyboard_input(), "Tab focused the task menu");
    assert!(
        before.intersects(task_menu_rect(&ctx)),
        "the missed reveal leaves the hex under the menu: {before:?}"
    );

    let shift = vec2(-40.0, 30.0);
    let start = Pos2::new(200.0, 400.0);
    drag(&ctx, &mut app, start, start + shift);
    assert!(!ctx.wants_keyboard_input(), "the drag gave the keys back");
    assert_eq!(app.map.selected, Some((1, -1)));
    let after = outline(&frame(&ctx, &mut app, Vec::new()), CURSOR).expect("the selection");
    assert!(
        (after.center() - (before.center() + shift)).length() < 0.5,
        "only the drag moved the selection: {before:?} to {after:?}"
    );
}

#[test]
fn a_closed_menu_does_not_push_the_cursor_away() {
    let (_directory, ctx, mut app) = fixture();
    frame(&ctx, &mut app, Vec::new());
    click_at(&ctx, &mut app, hex_point((4, -2)));
    escape(&ctx, &mut app, Modifiers::NONE);
    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    press(&ctx, &mut app, Key::K, Modifiers::NONE);
    assert_eq!(app.map.shown_cursor(), Some((4, -3)));
    let output = frame(&ctx, &mut app, Vec::new());
    let cursor = outline(&output, CURSOR).expect("the cursor is painted");
    assert!(
        (cursor.center().x - hex_point((4, -2)).x).abs() < 0.5,
        "the camera stays where the menu was: {cursor:?}"
    );
}

#[test]
fn an_open_form_keeps_the_map_keys() {
    let (_directory, ctx, mut app) = fixture();
    frame(&ctx, &mut app, Vec::new());
    click_at(&ctx, &mut app, hex_point((4, -2)));
    click(&ctx, &mut app, "New project");
    frame(
        &ctx,
        &mut app,
        vec![key_down(Key::J, Modifiers::NONE), Event::Text("j".into())],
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
    click_at(&ctx, &mut app, hex_point((4, -2)));
    press(&ctx, &mut app, Key::Tab, Modifiers::NONE);
    assert!(ctx.wants_keyboard_input(), "Tab focused the task menu");
    press(&ctx, &mut app, Key::J, Modifiers::NONE);
    assert_eq!(app.map.selected, Some((4, -2)));

    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(!ctx.wants_keyboard_input());
    assert_eq!(app.map.selected, None);
    press(&ctx, &mut app, Key::J, Modifiers::NONE);
    assert_eq!(
        app.map.shown_cursor(),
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
    assert_eq!(app.map.shown_cursor(), Some((0, 0)));
}

fn card() -> (tempfile::TempDir, UiContext, App) {
    let directory = tempfile::tempdir().expect("private map data");
    let app = card_fixture(&directory);
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    (directory, ctx, app)
}

fn outlines(output: &FullOutput, color: Color32) -> Vec<Rect> {
    output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Path(path)
                if path.points.len() == 6
                    && matches!(path.stroke.color, ColorMode::Solid(stroke) if stroke == color) =>
            {
                Some(Rect::from_points(&path.points))
            }
            _ => None,
        })
        .collect()
}

fn start_move(ctx: &UiContext, app: &mut App, title: &str) {
    click(ctx, app, title);
    frame(ctx, app, typed("m"));
    assert!(app.map.is_moving(), "m starts to move {title}");
}

#[test]
fn m_moves_only_a_task_while_the_map_has_the_keys() {
    let (directory, ctx, mut app) = card();
    frame(&ctx, &mut app, Vec::new());
    assert!(app.map.world.move_task((0, 0), (-1, 1)), "free the anchor");
    for (cell, kind) in [
        ((0, 0), "project"),
        ((1, 0), "reserved"),
        ((4, -2), "empty"),
    ] {
        app.map.select(&ctx, Some(cell));
        frame(&ctx, &mut app, typed("m"));
        assert!(!app.map.is_moving(), "m on the {kind} hex {cell:?}");
    }

    click(&ctx, &mut app, "Neighbor task");
    press(&ctx, &mut app, Key::Tab, Modifiers::NONE);
    assert!(ctx.wants_keyboard_input(), "Tab focused the task menu");
    frame(&ctx, &mut app, typed("m"));
    assert!(!app.map.is_moving(), "a focused widget has the keys");
    escape(&ctx, &mut app, Modifiers::NONE);

    app.map.select(&ctx, Some((1, -1)));
    let rename = Draft::rename_task("fixture-task-1".into(), 1, "Neighbor task".into());
    app.saved.form = Some(Form::new(rename));
    frame(&ctx, &mut app, typed("m"));
    assert!(!app.map.is_moving(), "an open form has the keys");
    app.saved.form = None;

    start_move(&ctx, &mut app, "First task");
    show_shell(&ctx, &mut app, &directory, "echo READY; exec sleep 60");
    assert!(!app.map.is_moving(), "a shown terminal ends the move");
}

#[test]
fn move_keys_choose_a_target_and_escape_keeps_the_card() {
    let (_directory, ctx, mut app) = card();
    start_move(&ctx, &mut app, "Neighbor task");
    let output = frame(&ctx, &mut app, Vec::new());
    assert!(
        outlines(&output, BLOCKED).is_empty(),
        "the task hex is not red"
    );
    assert!(find_text(&output, "Choose a free hex in this territory.").is_none());
    press(&ctx, &mut app, Key::J, Modifiers::NONE);
    assert_eq!(app.map.shown_cursor(), Some((1, 0)));
    assert_eq!(app.map.selected, Some((1, -1)), "the task stays selected");
    let output = frame(&ctx, &mut app, Vec::new());
    assert!(find_text_in(&output, task_menu_rect(&ctx), "Neighbor task").is_some());
    assert!(find_text_matching(&output, |text| text.starts_with("Move: ")).is_some());
    assert_eq!(
        outlines(&output, CURSOR).len(),
        2,
        "the task and a free target"
    );
    assert!(outlines(&output, BLOCKED).is_empty());

    press(&ctx, &mut app, Key::ArrowRight, Modifiers::NONE);
    assert_eq!(app.map.shown_cursor(), Some((2, -1)));
    let output = frame(&ctx, &mut app, Vec::new());
    assert_eq!(outlines(&output, BLOCKED).len(), 1, "a red target");
    assert_eq!(outlines(&output, CURSOR).len(), 1, "only the task is blue");
    assert!(find_text(&output, "Choose a free hex in this territory.").is_some());
    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    assert!(app.map.is_moving(), "Enter on a red hex keeps the move");
    assert!(app.task_move.is_none(), "Enter on a red hex sends nothing");

    for key in [Key::OpenBracket, Key::CloseBracket, Key::M] {
        press(&ctx, &mut app, key, Modifiers::NONE);
    }
    assert_eq!(
        app.map.shown_cursor(),
        Some((2, -1)),
        "[, ] and m do nothing"
    );
    assert_eq!(app.map.selected, Some((1, -1)));
    press(&ctx, &mut app, Key::Plus, Modifiers::NONE);
    assert!(find_text(&frame(&ctx, &mut app, Vec::new()), "Zoom 125%").is_some());

    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(!app.map.is_moving());
    assert_eq!(app.map.selected, Some((1, -1)), "Escape keeps the card");
    assert_eq!(
        app.map.shown_cursor(),
        Some((1, -1)),
        "the cursor is on the task"
    );
    let output = frame(&ctx, &mut app, Vec::new());
    assert!(find_text_in(&output, task_menu_rect(&ctx), "Neighbor task").is_some());
    assert!(outlines(&output, BLOCKED).is_empty());
    escape(&ctx, &mut app, Modifiers::NONE);
    assert_eq!(app.map.selected, None, "a second Escape closes the card");
}

#[test]
fn the_camera_keeps_the_move_target_clear_of_the_menu() {
    let (_directory, ctx, mut app, shift) = task_in_the_menu_column();
    for (index, task) in app.map.world.tasks.iter_mut().enumerate() {
        task.id = Some(format!("fixture-task-{index}"));
    }
    start_move(&ctx, &mut app, "First task");
    for _ in 0..3 {
        frame(&ctx, &mut app, Vec::new());
    }
    let target = hex_point((1, 0)) + shift;
    assert!(
        task_menu_rect(&ctx).contains(target),
        "the card covers the target {target:?}"
    );

    press(&ctx, &mut app, Key::L, Modifiers::NONE);
    assert_eq!(app.map.shown_cursor(), Some((1, 0)));
    for _ in 0..3 {
        let output = frame(&ctx, &mut app, Vec::new());
        let menu = task_menu_rect(&ctx);
        let blue = outlines(&output, CURSOR);
        assert_eq!(blue.len(), 2, "the task and the target");
        for hex in blue {
            assert!(
                !hex.intersects(menu) && menu.distance_to_pos(hex.center()) >= MARGIN - 0.5,
                "{hex:?} is under or next to the task menu {menu:?}"
            );
        }
    }
}

#[test]
fn enter_on_the_task_or_a_click_elsewhere_ends_the_move() {
    let (_directory, ctx, mut app) = card();
    start_move(&ctx, &mut app, "Neighbor task");
    press(&ctx, &mut app, Key::J, Modifiers::NONE);
    press(&ctx, &mut app, Key::K, Modifiers::NONE);
    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    assert!(!app.map.is_moving(), "Enter on the task's own hex");
    assert!(app.task_move.is_none());
    assert_eq!(app.map.selected, Some((1, -1)));

    frame(&ctx, &mut app, typed("m"));
    press(&ctx, &mut app, Key::J, Modifiers::NONE);
    click(&ctx, &mut app, "First task");
    assert_eq!(app.map.selected, Some((0, 0)));
    assert!(!app.map.is_moving(), "a click on another hex");
}

#[test]
fn a_click_on_the_moving_task_puts_the_target_back_on_it() {
    let (_directory, ctx, mut app) = card();
    start_move(&ctx, &mut app, "Neighbor task");
    press(&ctx, &mut app, Key::J, Modifiers::NONE);
    click(&ctx, &mut app, "Neighbor task");
    assert!(app.map.is_moving());
    assert_eq!(app.map.shown_cursor(), Some((1, -1)));
    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    assert!(app.task_move.is_none(), "Enter on the task sends nothing");
    assert!(!app.map.is_moving());
}

#[test]
fn a_failed_move_shows_the_error_and_the_task_stays() {
    let (_directory, ctx, mut app) = card();
    start_move(&ctx, &mut app, "Neighbor task");
    press(&ctx, &mut app, Key::J, Modifiers::NONE);
    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    assert!(
        app.task_move.is_some(),
        "Enter on a free hex sends the move"
    );
    wait_for(&ctx, &mut app, "the failed move", |app| {
        app.task_move.as_ref().is_some_and(|sent| !sent.in_flight())
    });
    let output = frame(&ctx, &mut app, Vec::new());
    let menu = task_menu_rect(&ctx);
    let error = find_text_matching(&output, |text| text.starts_with("Menda is not listening"))
        .expect("the error in the card");
    assert!(
        menu.contains(error),
        "{error:?} is outside the card {menu:?}"
    );
    let at = |cell| app.map.task_at(cell).map(|(id, _)| id.to_owned());
    assert_eq!(at((1, -1)).as_deref(), Some("fixture-task-1"));
    assert_eq!(at((1, 0)), None);
    assert!(app.map.is_moving(), "Enter can send the move again");

    let error = |ctx: &UiContext, app: &mut App| {
        let output = frame(ctx, app, Vec::new());
        find_text_matching(&output, |text| text.starts_with("Menda is not listening")).is_some()
    };
    for key in [Key::K, Key::Enter] {
        press(&ctx, &mut app, key, Modifiers::NONE);
    }
    assert!(!app.map.is_moving());
    assert!(error(&ctx, &mut app), "the error stays until the next move");
    frame(&ctx, &mut app, typed("m"));
    assert!(app.map.is_moving());
    assert!(!error(&ctx, &mut app), "a new move clears the error");

    for key in [Key::J, Key::Enter] {
        press(&ctx, &mut app, key, Modifiers::NONE);
    }
    wait_for(&ctx, &mut app, "the second failed move", |app| {
        app.task_move.as_ref().is_some_and(|sent| !sent.in_flight())
    });
    assert!(error(&ctx, &mut app));
    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(!error(&ctx, &mut app), "Escape clears the error");
    assert_eq!(app.map.selected, Some((1, -1)));
}

#[test]
fn a_move_in_flight_blocks_a_second_move() {
    let (_directory, ctx, mut app) = card();
    let _silent = std::os::unix::net::UnixListener::bind(app.saved.app_data.socket())
        .expect("a service that never answers");
    start_move(&ctx, &mut app, "Neighbor task");
    press(&ctx, &mut app, Key::J, Modifiers::NONE);
    press(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    let sent = |app: &App| {
        app.task_move
            .as_ref()
            .map(|pending| (pending.step.to, pending.in_flight()))
    };
    assert_eq!(sent(&app), Some(((1, 0), true)));
    for key in [Key::J, Key::H, Key::Enter] {
        press(&ctx, &mut app, key, Modifiers::NONE);
    }
    assert_eq!(app.map.shown_cursor(), Some((0, 1)), "a free target");
    assert_eq!(sent(&app), Some(((1, 0), true)), "one move at a time");
    escape(&ctx, &mut app, Modifiers::NONE);
    assert_eq!(sent(&app), Some(((1, 0), true)), "Escape keeps the request");
    frame(&ctx, &mut app, typed("m"));
    assert!(!app.map.is_moving(), "no new move while one is out");
}

#[test]
fn the_move_ends_when_the_feed_removes_the_task() {
    let (_directory, ctx, mut app) = card();
    start_move(&ctx, &mut app, "Neighbor task");
    press(&ctx, &mut app, Key::J, Modifiers::NONE);
    app.map
        .world
        .sync_tasks(|task| task.id.as_deref() != Some("fixture-task-1"));
    frame(&ctx, &mut app, Vec::new());
    assert!(!app.map.is_moving());
}

#[test]
fn a_retry_of_a_failed_move_keeps_its_request_id() {
    fn failed_move(ctx: &UiContext, app: &mut App) -> String {
        press(ctx, app, Key::Enter, Modifiers::NONE);
        wait_for(ctx, app, "the failed move", |app| {
            app.task_move.as_ref().is_some_and(|sent| !sent.in_flight())
        });
        let sent = app.task_move.as_ref().expect("the failed move");
        assert!(sent.error().is_some());
        sent.request_id().to_owned()
    }
    let (_directory, ctx, mut app) = card();
    start_move(&ctx, &mut app, "Neighbor task");
    press(&ctx, &mut app, Key::J, Modifiers::NONE);
    let first = failed_move(&ctx, &mut app);
    assert_eq!(failed_move(&ctx, &mut app), first, "Enter again");

    escape(&ctx, &mut app, Modifiers::NONE);
    frame(&ctx, &mut app, typed("m"));
    press(&ctx, &mut app, Key::J, Modifiers::NONE);
    assert_eq!(
        failed_move(&ctx, &mut app),
        first,
        "a new move to the same hex"
    );

    escape(&ctx, &mut app, Modifiers::NONE);
    frame(&ctx, &mut app, typed("m"));
    for key in [Key::J, Key::J, Key::H] {
        press(&ctx, &mut app, key, Modifiers::NONE);
    }
    assert_eq!(app.map.shown_cursor(), Some((0, 1)));
    assert_ne!(failed_move(&ctx, &mut app), first, "a move to another hex");
}
