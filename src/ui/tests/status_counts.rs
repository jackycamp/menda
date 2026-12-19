use eframe::egui::epaint::RectShape;
use eframe::egui::{
    Color32, Context as UiContext, CornerRadius, FullOutput, Key, Modifiers, Pos2, Rect, Shape,
    vec2,
};

use super::support::{
    click_at, drag, drag_menu, find_text_in, frame, map_fixture, open_task_menu, press, scroll_at,
    task_face,
};
use crate::ui::task_feed::Activity;
use crate::ui::{App, install_icon_font, map, status_counts, task_menu};

fn status_counts_rect(ctx: &UiContext) -> Rect {
    ctx.memory(|memory| memory.area_rect(status_counts::area_id()))
        .expect("the status counts are shown")
}

fn status_box(output: &FullOutput, area: Rect) -> (RectShape, Vec<RectShape>) {
    fn collect(shape: &Shape, area: Rect, rects: &mut Vec<RectShape>) {
        match shape {
            Shape::Rect(shape) if area.contains_rect(shape.rect) => rects.push(shape.clone()),
            Shape::Vec(children) => {
                for shape in children {
                    collect(shape, area, rects);
                }
            }
            _ => {}
        }
    }

    let mut rects = Vec::new();
    for shape in &output.shapes {
        collect(&shape.shape, area, &mut rects);
    }
    let (frames, mut pills): (Vec<_>, Vec<_>) = rects
        .into_iter()
        .partition(|rect| rect.fill == Color32::BLACK);
    let [frame_shape] = <[RectShape; 1]>::try_from(frames).expect("one black box");
    pills.sort_by(|a, b| a.rect.left().total_cmp(&b.rect.left()));
    (frame_shape, pills)
}

fn assert_pill_numbers(output: &FullOutput, pills: &[RectShape], numbers: [&str; 4]) {
    let glyphs = [
        egui_phosphor::regular::PLAY,
        egui_phosphor::regular::HAND_PALM,
        egui_phosphor::regular::PROHIBIT,
        egui_phosphor::regular::MOON,
    ];
    assert_eq!(pills.len(), 4, "one pill for each status: {pills:?}");
    for (pill, (glyph, number)) in pills.iter().zip(glyphs.into_iter().zip(numbers)) {
        let rect = pill.rect;
        assert!(
            find_text_in(output, rect, glyph).is_some(),
            "the pill at {rect:?} shows {glyph:?}"
        );
        assert!(
            find_text_in(output, rect, number).is_some(),
            "the pill at {rect:?} shows {number:?}"
        );
    }
}

fn set_status(app: &mut App, title: &str, kind: map::Status) {
    let task = app
        .map
        .world
        .tasks
        .iter_mut()
        .find(|task| task.title == title)
        .expect("a fixture task");
    task.activity = Activity::new(kind, None);
}
#[test]
fn status_counts_show_in_the_top_left_corner_in_the_tile_colors() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    ctx.style_mut(|style| style.animation_time = 0.0);
    frame(&ctx, &mut app, Vec::new());
    let idle = frame(&ctx, &mut app, Vec::new());
    let area = status_counts_rect(&ctx);
    assert_eq!(
        area.min,
        Pos2::ZERO,
        "the box touches the left and top window edges"
    );
    let (frame_shape, pills) = status_box(&idle, area);
    assert_eq!(
        frame_shape.corner_radius,
        CornerRadius::ZERO,
        "the box has square corners"
    );
    assert_pill_numbers(&idle, &pills, ["0", "0", "0", "2"]);
    let (first, last) = (pills[0].rect, pills[3].rect);
    for (edge, inset) in [
        ("left", first.left() - area.left()),
        ("top", first.top() - area.top()),
        ("right", area.right() - last.right()),
        ("bottom", area.bottom() - first.bottom()),
    ] {
        assert!(
            (inset - 6.0).abs() < 0.1,
            "the pills are 6 points inside the {edge} edge of the box: {inset}"
        );
    }
    for pill in &pills {
        assert!(
            (pill.rect.height() - 18.0).abs() < 0.1,
            "a pill is 18 points tall: {:?}",
            pill.rect
        );
        assert_eq!(
            pill.corner_radius,
            CornerRadius::ZERO,
            "a pill has square corners"
        );
    }
    for pair in pills.windows(2) {
        let gap = pair[1].rect.left() - pair[0].rect.right();
        assert!(
            (gap - 3.0).abs() < 0.1,
            "the pills are 3 points apart: {gap}"
        );
    }
    assert_eq!(
        pills[3].fill,
        task_face(&idle, "First task").fill,
        "the idle pill has the color of an unstarted tile"
    );

    set_status(&mut app, "First task", map::Status::Running);
    set_status(&mut app, "Neighbor task", map::Status::Waiting);
    let busy = frame(&ctx, &mut app, Vec::new());
    let (_, pills) = status_box(&busy, area);
    assert_pill_numbers(&busy, &pills, ["1", "1", "0", "0"]);
    assert_eq!(
        pills[0].fill,
        task_face(&busy, "First task").fill,
        "the running pill has the color of a running tile"
    );
    assert_eq!(
        pills[1].fill,
        task_face(&busy, "Neighbor task").fill,
        "the waiting pill has the color of a waiting tile"
    );

    set_status(&mut app, "First task", map::Status::Failed);
    set_status(&mut app, "Neighbor task", map::Status::Completed);
    let failed = frame(&ctx, &mut app, Vec::new());
    let (_, pills) = status_box(&failed, area);
    assert_pill_numbers(&failed, &pills, ["0", "0", "1", "0"]);
    assert_eq!(
        pills[2].fill,
        task_face(&failed, "First task").fill,
        "the blocked pill has the color of a failed tile"
    );
}

#[test]
fn a_click_on_the_status_counts_does_not_reach_the_map() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
    let ctx = UiContext::default();
    install_icon_font(&ctx);
    frame(&ctx, &mut app, Vec::new());
    frame(&ctx, &mut app, Vec::new());
    let area = status_counts_rect(&ctx);
    click_at(&ctx, &mut app, area.center());
    assert_eq!(app.map.selected, None, "the click does not select a hex");
    click_at(&ctx, &mut app, area.center_bottom() - vec2(0.0, 2.0));
    assert_eq!(
        app.map.selected, None,
        "a click near the edge of the box does not select a hex"
    );
    press(&ctx, &mut app, Key::Tab, Modifiers::NONE);
    assert!(
        !ctx.wants_keyboard_input(),
        "neither the click nor Tab gives the box the keyboard focus"
    );

    click_at(&ctx, &mut app, area.center_bottom() + vec2(0.0, 20.0));
    assert!(
        app.map.selected.is_some(),
        "a click on the map below the box selects a hex"
    );
}

#[test]
fn a_drag_or_a_scroll_at_the_edge_of_the_status_counts_does_not_move_the_map() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
    let ctx = UiContext::default();
    frame(&ctx, &mut app, Vec::new());
    frame(&ctx, &mut app, Vec::new());
    let area = status_counts_rect(&ctx);
    let edge = area.min + vec2(2.0, 2.0);
    let before = app.map.viewpoint();
    drag(&ctx, &mut app, edge, edge + vec2(100.0, 100.0));
    assert_eq!(
        app.map.viewpoint(),
        before,
        "a drag from the box does not pan the map"
    );
    scroll_at(&ctx, &mut app, edge, 120.0);
    assert_eq!(
        app.map.viewpoint(),
        before,
        "a scroll over the box does not zoom the map"
    );
    assert_eq!(
        app.map.selected, None,
        "neither the drag nor the scroll selects a hex"
    );

    scroll_at(
        &ctx,
        &mut app,
        area.center_bottom() + vec2(0.0, 40.0),
        120.0,
    );
    assert_ne!(
        app.map.viewpoint(),
        before,
        "a scroll over the map below the box zooms the map"
    );
}

#[test]
fn the_task_menu_stays_above_the_status_counts_after_a_press_on_the_box() {
    let directory = tempfile::tempdir().expect("private map data");
    let mut app = map_fixture(&directory);
    let ctx = UiContext::default();
    frame(&ctx, &mut app, Vec::new());
    frame(&ctx, &mut app, Vec::new());
    let area = status_counts_rect(&ctx);
    let menu = open_task_menu(&ctx, &mut app);
    let menu = drag_menu(&ctx, &mut app, Pos2::new(area.center().x, 0.0) - menu.min);
    assert!(
        menu.left() < area.right() && menu.top() < area.bottom(),
        "the task menu covers part of the box: {menu:?}"
    );

    click_at(
        &ctx,
        &mut app,
        Pos2::new(area.left() + 10.0, area.center().y),
    );
    let overlap = Pos2::new(menu.left() + 10.0, area.center().y);
    assert_eq!(
        ctx.layer_id_at(overlap).map(|layer| layer.id),
        Some(task_menu::task_menu_id()),
        "the task menu is on top where it covers the box"
    );
}
