use eframe::egui::{Context as UiContext, Modifiers, Pos2, Rect, pos2, vec2};

use super::support::{
    OUTPUTS, PANEL_CORNER, SCREEN, card_fixture, click, click_on, click_tab, drag, drag_menu,
    drag_title, escape, frame, frame_on, near, open_task_menu, settle, show_shell, task_menu_rect,
    terminal_panel_rect, text_position, typed_line, wait_for,
};
use crate::core::geom::TaskMenuState;
use crate::ui::task_menu::task_menu_id;
use crate::ui::{
    App, corner_aligned, install_icon_font, next_panel_rect, restore_task_menu, task_menu_state,
};

fn fixture() -> (tempfile::TempDir, UiContext, App) {
    let directory = tempfile::tempdir().expect("private map data");
    let app = card_fixture(&directory);
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    (directory, ctx, app)
}

#[test]
fn the_terminal_opens_in_the_corner_at_its_default_text_size() {
    let (directory, ctx, mut app) = fixture();
    show_shell(&ctx, &mut app, &directory, "echo READY; exec sleep 60");
    let panel = terminal_panel_rect(&ctx);
    assert!(
        panel.right_bottom().distance(PANEL_CORNER) < 1.0,
        "the terminal is 18 points from the corner: {panel:?}"
    );
    let text = app
        .terminals
        .shown_text_rect(&ctx)
        .expect("the terminal text is drawn");
    assert!(
        (text.size() - vec2(696.0, 453.6)).length() < 1.0,
        "the text area has the default size: {text:?}"
    );
}

#[test]
fn the_header_moves_the_terminal_and_a_text_drag_selects() {
    let (directory, ctx, mut app) = fixture();
    show_shell(
        &ctx,
        &mut app,
        &directory,
        "echo alpha READY; exec sleep 60",
    );
    let start = terminal_panel_rect(&ctx);
    let moved = drag_title(&ctx, &mut app, vec2(-200.0, -150.0));
    assert!(
        moved.min.distance(start.min - vec2(200.0, 150.0)) < 1.0 && moved.size() == start.size(),
        "the title row moves the terminal: {start:?} to {moved:?}"
    );

    let hide = text_position(&frame(&ctx, &mut app, Vec::new()), "Hide");
    drag(&ctx, &mut app, hide, hide + vec2(60.0, 40.0));
    let again = terminal_panel_rect(&ctx);
    assert!(
        app.terminals.shown() && again.min.distance(moved.min + vec2(60.0, 40.0)) < 1.0,
        "a drag on the Hide button moves the terminal and does not hide it: {again:?}"
    );

    let text = app
        .terminals
        .shown_text_rect(&ctx)
        .expect("the terminal text is drawn");
    let from = text.min + vec2(8.0, 12.0);
    drag(&ctx, &mut app, from, from + vec2(60.0, 0.0));
    assert_eq!(
        terminal_panel_rect(&ctx),
        again,
        "a drag on the text does not move the terminal"
    );
    let selection = app.terminals.shown_selection().unwrap_or_default();
    assert!(
        selection.starts_with("alpha"),
        "a drag on the text selects it: {selection:?}"
    );
}

#[test]
fn the_edges_resize_the_terminal_and_its_pty() {
    let (directory, ctx, mut app) = fixture();
    show_shell(
        &ctx,
        &mut app,
        &directory,
        r#"trap 'echo "SIZE $(stty size)"' WINCH; echo READY; while :; do sleep 0.05; done"#,
    );
    let start = terminal_panel_rect(&ctx);
    let first = app.terminals.shown_grid().expect("the terminal has a grid");
    let pty_reports = |app: &App, (cols, rows): (u16, u16)| {
        app.terminals
            .shown_text()
            .is_some_and(|text| text.contains(&format!("SIZE {rows} {cols}")))
    };

    let left = Pos2::new(start.left() + 0.5, start.center().y);
    drag(&ctx, &mut app, left, left - vec2(160.0, 0.0));
    let top = Pos2::new(start.center().x, start.top() + 0.5);
    drag(&ctx, &mut app, top, top - vec2(0.0, 96.0));
    let grown = terminal_panel_rect(&ctx);
    assert!(
        (grown.size() - start.size() - vec2(160.0, 96.0)).length() < 1.0
            && grown.right_bottom().distance(start.right_bottom()) < 1.0,
        "the terminal grows with the pointer: {start:?} to {grown:?}"
    );
    let larger = app.terminals.shown_grid().expect("the terminal has a grid");
    assert!(
        larger.0 > first.0 && larger.1 > first.1,
        "the grid grows with the terminal: {first:?} to {larger:?}"
    );
    wait_for(&ctx, &mut app, "the larger PTY size", |app| {
        pty_reports(app, larger)
    });

    drag(
        &ctx,
        &mut app,
        grown.left_top() + vec2(0.5, 0.5),
        Pos2::new(1150.0, 780.0),
    );
    let smallest = terminal_panel_rect(&ctx);
    assert!(
        (smallest.size() - vec2(390.0, 230.0)).length() < 1.0,
        "the terminal stops at its minimum size: {smallest:?}"
    );
    let fewer = app.terminals.shown_grid().expect("the terminal has a grid");
    assert!(
        fewer.0 < first.0 && fewer.1 < first.1,
        "the grid shrinks with the terminal: {first:?} to {fewer:?}"
    );
    wait_for(&ctx, &mut app, "the smaller PTY size", |app| {
        pty_reports(app, fewer)
    });

    click(&ctx, &mut app, "Hide");
    assert!(!app.terminals.shown(), "Hide hides the terminal");
    show_shell(&ctx, &mut app, &directory, "echo READY; exec sleep 60");
    assert_eq!(
        terminal_panel_rect(&ctx).size(),
        smallest.size(),
        "the next terminal opens at the size that the user chose"
    );
}

#[test]
fn panels_stay_on_a_small_screen() {
    let small = Rect::from_min_size(Pos2::ZERO, vec2(700.0, 520.0));
    let (directory, ctx, mut app) = fixture();
    app.map.select(&ctx, Some((0, 0)));
    show_shell(&ctx, &mut app, &directory, "echo READY; exec sleep 60");
    let large = terminal_panel_rect(&ctx);
    assert!(large.height() > 520.0, "the terminal is taller: {large:?}");

    for _ in 0..2 {
        frame_on(&ctx, &mut app, small, Vec::new());
    }
    let output = frame_on(&ctx, &mut app, small, Vec::new());
    let terminal = terminal_panel_rect(&ctx);
    assert!(
        small.contains_rect(terminal),
        "the terminal fits the minimum window: {terminal:?}"
    );

    let hide = text_position(&output, "Hide");
    click_on(&ctx, &mut app, small, hide);
    for _ in 0..3 {
        frame_on(&ctx, &mut app, small, Vec::new());
    }
    assert!(!app.terminals.shown(), "Hide hides the terminal");
    let menu = task_menu_rect(&ctx);
    assert!(
        small.contains_rect(menu),
        "the menu fits the minimum window: {menu:?}"
    );
}

#[test]
fn the_menu_and_the_terminal_share_one_position() {
    let (directory, ctx, mut app) = fixture();
    let menu_size = open_task_menu(&ctx, &mut app).size();
    let menu = drag_menu(&ctx, &mut app, vec2(-600.0, -400.0));
    show_shell(&ctx, &mut app, &directory, "echo READY; exec sleep 60");
    let terminal = terminal_panel_rect(&ctx);
    assert!(
        terminal.left_top().distance(menu.left_top()) < 1.0 && terminal.size() != menu.size(),
        "the terminal opens at the left-top corner of the menu: {menu:?} to {terminal:?}"
    );
    let left = Pos2::new(terminal.left() + 0.5, terminal.center().y);
    drag(&ctx, &mut app, left, left + vec2(100.0, 0.0));
    let terminal_size = terminal_panel_rect(&ctx).size();
    assert_eq!(
        terminal_size,
        terminal.size() - vec2(100.0, 0.0),
        "the left edge makes the terminal narrower"
    );

    let terminal = drag_title(&ctx, &mut app, vec2(300.0, 200.0));
    assert_eq!(
        task_menu_state(&ctx),
        Some(TaskMenuState {
            position: terminal.min.into(),
            size: terminal.size().into(),
            menu_size: Some(menu_size.into()),
            terminal_size: Some(terminal.size().into()),
        }),
        "Quit would save the terminal place and the size of each panel"
    );
    click(&ctx, &mut app, "Hide");
    let menu = task_menu_rect(&ctx);
    assert!(
        menu.right_bottom().distance(terminal.right_bottom()) < 1.0 && menu.size() == menu_size,
        "Hide shows the menu at the right-bottom corner of the terminal: {terminal:?} to {menu:?}"
    );

    let menu = drag_menu(&ctx, &mut app, vec2(0.0, -380.0));
    click_tab(&ctx, &mut app, OUTPUTS);
    click(&ctx, &mut app, "Show Neovim");
    let terminal = terminal_panel_rect(&ctx);
    assert!(
        terminal.right_top().distance(menu.right_top()) < 1.0 && terminal.size() == terminal_size,
        "Show Neovim opens the terminal at the right-top corner of the menu: {menu:?} to {terminal:?}"
    );

    let terminal = drag_title(&ctx, &mut app, vec2(-400.0, 200.0));
    escape(&ctx, &mut app, Modifiers::SHIFT);
    assert!(!app.terminals.shown(), "Shift+Escape hides the terminal");
    assert_eq!(app.map.selected, None, "Shift+Escape closes the menu");
    let menu = open_task_menu(&ctx, &mut app);
    assert!(
        menu.left_bottom().distance(terminal.left_bottom()) < 1.0 && menu.size() == menu_size,
        "the menu opens at the left-bottom corner of the terminal: {terminal:?} to {menu:?}"
    );
}

#[test]
fn a_panel_drag_keeps_the_keyboard_on_the_terminal() {
    let (directory, ctx, mut app) = fixture();
    show_shell(
        &ctx,
        &mut app,
        &directory,
        r#"stty -echo; echo READY; while IFS= read -r line; do echo "REPLY=$line"; done"#,
    );
    let replied = |app: &App, text: &str| {
        app.terminals
            .shown_text()
            .is_some_and(|shown| shown.contains(&format!("REPLY={text}")))
    };

    drag_title(&ctx, &mut app, vec2(-200.0, -150.0));
    frame(&ctx, &mut app, typed_line("moved"));
    wait_for(&ctx, &mut app, "the reply after the header drag", |app| {
        replied(app, "moved")
    });

    let panel = terminal_panel_rect(&ctx);
    let left = Pos2::new(panel.left() + 0.5, panel.center().y);
    drag(&ctx, &mut app, left, left - vec2(100.0, 0.0));
    frame(&ctx, &mut app, typed_line("resized"));
    wait_for(&ctx, &mut app, "the reply after the edge drag", |app| {
        replied(app, "resized")
    });
    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(app.terminals.shown(), "Escape goes to the focused terminal");

    let map = terminal_panel_rect(&ctx).center_top() - vec2(0.0, 40.0);
    drag(&ctx, &mut app, map, map + vec2(20.0, 0.0));
    escape(&ctx, &mut app, Modifiers::NONE);
    assert!(
        !app.terminals.shown(),
        "after a drag on the map, Escape hides the terminal"
    );
}

#[test]
fn a_panel_keeps_the_edges_that_are_nearer_to_the_screen_edges() {
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0));
    let size = vec2(300.0, 200.0);
    for (center, expected) in [
        (pos2(200.0, 150.0), pos2(150.0, 125.0)),
        (pos2(1000.0, 150.0), pos2(750.0, 125.0)),
        (pos2(200.0, 650.0), pos2(150.0, 475.0)),
        (pos2(1000.0, 650.0), pos2(750.0, 475.0)),
    ] {
        let from = Rect::from_center_size(center, vec2(100.0, 50.0));
        assert_eq!(
            corner_aligned(from, size, screen),
            expected,
            "a panel at {from:?}"
        );
    }
}

#[test]
fn a_panel_that_takes_the_place_of_another_stays_on_the_screen() {
    let screen = Rect::from_min_max(pos2(10.0, 20.0), pos2(1210.0, 820.0));
    let size = vec2(300.0, 200.0);
    let partly_off = |min, max| Rect::from_min_max(min, max);
    assert_eq!(
        corner_aligned(
            partly_off(pos2(-50.0, -20.0), pos2(150.0, 80.0)),
            size,
            screen
        ),
        screen.min,
        "left-top"
    );
    assert_eq!(
        corner_aligned(
            partly_off(pos2(1100.0, 750.0), pos2(1300.0, 900.0)),
            size,
            screen
        ),
        screen.max - size,
        "right-bottom"
    );
    let from = Rect::from_center_size(pos2(1000.0, 650.0), vec2(100.0, 50.0));
    assert_eq!(
        corner_aligned(from, vec2(1500.0, 900.0), screen),
        screen.min,
        "a panel larger than the screen"
    );
}

#[test]
fn a_restored_menu_opens_at_the_saved_place_and_the_terminal_takes_it_at_its_saved_size() {
    let place = Rect::from_min_size(pos2(120.0, 90.0), vec2(500.0, 400.0));
    let saved = TaskMenuState {
        position: place.min.into(),
        size: place.size().into(),
        menu_size: Some(place.size().into()),
        terminal_size: Some((640.0, 420.0)),
    };
    let (directory, ctx, mut app) = fixture();
    restore_task_menu(&ctx, Some(saved));
    frame(&ctx, &mut app, Vec::new());
    assert_eq!(
        next_panel_rect(&ctx, task_menu_id()),
        Some(place),
        "the map keys know the saved place before the menu opens"
    );

    app.map.select(&ctx, Some((0, 0)));
    let menu = settle(&ctx, &mut app);
    assert!(
        near(menu, place),
        "the menu opens at the saved place: {menu:?}"
    );
    assert_eq!(
        task_menu_state(&ctx).and_then(|state| state.terminal_size),
        Some((640.0, 420.0)),
        "the terminal keeps its saved size until it shows"
    );

    show_shell(&ctx, &mut app, &directory, "echo READY; exec sleep 60");
    let terminal = terminal_panel_rect(&ctx);
    assert!(
        near(terminal, Rect::from_min_size(place.min, vec2(640.0, 420.0))),
        "the terminal opens at the left-top corner of the place at its saved size: {terminal:?}"
    );
}

#[test]
fn the_menu_takes_a_restored_terminal_place_and_gives_it_back() {
    let place = Rect::from_min_size(pos2(420.0, 250.0), vec2(680.0, 460.0));
    let saved = TaskMenuState {
        position: place.min.into(),
        size: place.size().into(),
        menu_size: Some((520.0, 300.0)),
        terminal_size: Some(place.size().into()),
    };
    let (directory, ctx, mut app) = fixture();
    restore_task_menu(&ctx, Some(saved));
    app.map.select(&ctx, Some((0, 0)));
    let menu = settle(&ctx, &mut app);
    assert!(
        near(
            menu,
            Rect::from_min_size(place.max - vec2(520.0, 300.0), vec2(520.0, 300.0))
        ),
        "the menu opens at the right-bottom corner of the place at its saved size: {menu:?}"
    );

    show_shell(&ctx, &mut app, &directory, "echo READY; exec sleep 60");
    let terminal = terminal_panel_rect(&ctx);
    assert!(
        near(terminal, place),
        "the terminal opens at the saved place: {terminal:?}"
    );
}

#[test]
fn a_restored_panel_fits_a_smaller_window() {
    let saved = TaskMenuState {
        position: (1500.0, 900.0),
        size: (1600.0, 1000.0),
        menu_size: Some((20.0, 20.0)),
        terminal_size: Some((1600.0, 1000.0)),
    };
    let (directory, ctx, mut app) = fixture();
    restore_task_menu(&ctx, Some(saved));
    app.map.select(&ctx, Some((0, 0)));
    let menu = settle(&ctx, &mut app);
    assert!(
        (menu.size() - vec2(330.0, 94.0)).length() < 1.0 && SCREEN.contains_rect(menu),
        "the menu opens at its minimum size inside the window: {menu:?}"
    );

    show_shell(&ctx, &mut app, &directory, "echo READY; exec sleep 60");
    let terminal = terminal_panel_rect(&ctx);
    assert!(
        near(terminal, SCREEN),
        "the terminal shrinks to the window: {terminal:?}"
    );
}

#[test]
fn the_saved_place_is_in_points_at_zoom_one() {
    let (_directory, ctx, mut app) = fixture();
    frame(&ctx, &mut app, Vec::new());
    assert_eq!(task_menu_state(&ctx), None, "no panel showed");

    ctx.options_mut(|options| options.zoom_factor = 1.25);
    app.map.select(&ctx, Some((0, 0)));
    settle(&ctx, &mut app);
    let menu = drag_menu(&ctx, &mut app, vec2(-500.0, -300.0));
    let scaled = menu * 1.25;
    let saved = task_menu_state(&ctx);
    assert_eq!(
        saved,
        Some(TaskMenuState {
            position: scaled.min.into(),
            size: scaled.size().into(),
            menu_size: Some(scaled.size().into()),
            terminal_size: None,
        })
    );

    let (_directory, ctx, mut app) = fixture();
    ctx.options_mut(|options| options.zoom_factor = 1.25);
    restore_task_menu(&ctx, saved);
    app.map.select(&ctx, Some((0, 0)));
    let restored = settle(&ctx, &mut app);
    assert!(
        near(restored, menu),
        "the menu opens at the same place at the same zoom: {menu:?} to {restored:?}"
    );
}

#[test]
fn an_invalid_saved_place_is_ignored_and_an_invalid_place_is_not_saved() {
    let (_directory, ctx, mut app) = fixture();
    restore_task_menu(
        &ctx,
        Some(TaskMenuState {
            position: (f32::NAN, 90.0),
            size: (500.0, 400.0),
            menu_size: Some((500.0, 400.0)),
            terminal_size: None,
        }),
    );
    app.map.select(&ctx, Some((0, 0)));
    let menu = settle(&ctx, &mut app);
    assert!(
        menu.right_bottom().distance(PANEL_CORNER) < 1.0
            && (menu.size() - vec2(450.0, 342.0)).length() < 1.0,
        "the menu opens at its default place and size: {menu:?}"
    );

    let far = Rect::from_min_size(pos2(150_000.0, 0.0), SCREEN.size());
    for _ in 0..3 {
        frame_on(&ctx, &mut app, far, Vec::new());
    }
    let menu = task_menu_rect(&ctx);
    assert!(
        far.contains_rect(menu),
        "the menu follows the window: {menu:?}"
    );
    assert_eq!(
        task_menu_state(&ctx),
        None,
        "a place outside the saved bounds is not saved"
    );
}

#[test]
fn the_map_keys_know_a_restored_place_that_the_window_makes_smaller() {
    let saved = TaskMenuState {
        position: (1500.0, 900.0),
        size: (700.0, 1000.0),
        menu_size: Some((700.0, 1000.0)),
        terminal_size: None,
    };
    let (_directory, ctx, mut app) = fixture();
    restore_task_menu(&ctx, Some(saved));
    frame(&ctx, &mut app, Vec::new());
    let next = next_panel_rect(&ctx, task_menu_id()).expect("the saved place");
    app.map.select(&ctx, Some((0, 0)));
    let menu = settle(&ctx, &mut app);
    assert!(
        near(
            menu,
            Rect::from_min_size(pos2(500.0, 0.0), vec2(700.0, 810.0))
        ),
        "the menu fits the window: {menu:?}"
    );
    assert!(
        near(next, menu),
        "the map keys knew where the menu opens: {next:?} and {menu:?}"
    );
}
