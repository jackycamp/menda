use eframe::egui::epaint::{ColorMode, PathShape};
use eframe::egui::{Event, RawInput};

use super::*;
use crate::ui::map::scene::{SceneTask, SceneTerritory, Tile};

const VIEW: Rect = Rect {
    min: Pos2::ZERO,
    max: Pos2::new(800.0, 500.0),
};

// A 60 point hex radius puts (0, 0) at the view center and each column 90 points apart.
fn camera_over(view: Rect) -> Camera {
    Camera {
        center: Vec2::ZERO,
        scale: 60.0,
        fit_on_open: false,
        pan_from: None,
        grid_texture: None,
        view: Some(view),
    }
}

fn revealed(cell: HexCell, covered: Option<Rect>) -> Pos2 {
    let mut camera = camera_over(VIEW);
    camera.reveal(cell, covered);
    camera.center_of(VIEW, cell)
}

fn assert_near(actual: Pos2, expected: Pos2) {
    assert!(
        actual.distance(expected) < 0.01,
        "{actual:?} is not at {expected:?}"
    );
}

#[test]
fn reveal_pans_only_as_far_as_the_margin() {
    assert_near(revealed((2, -1), None), Pos2::new(580.0, 250.0));
    assert_near(revealed((4, -2), None), Pos2::new(800.0 - 90.0, 250.0));
    assert_near(revealed((-4, 2), None), Pos2::new(90.0, 250.0));
    let below = revealed((0, 3), None);
    assert_near(below, Pos2::new(400.0, 500.0 - 90.0));
}

#[test]
fn reveal_centers_a_hex_that_is_out_of_sight() {
    assert_near(revealed((10, -5), None), VIEW.center());
    assert_near(revealed((0, -40), None), VIEW.center());
}

#[test]
fn reveal_keeps_the_hex_clear_of_the_panel() {
    let right = Rect::from_min_max(Pos2::new(600.0, 0.0), Pos2::new(800.0, 500.0));
    assert_near(
        revealed((2, -1), Some(right)),
        Pos2::new(600.0 - 90.0, 250.0),
    );
    assert_near(revealed((4, -2), Some(right)), Pos2::new(300.0, 250.0));
    let short = Rect::from_min_max(Pos2::new(600.0, 400.0), Pos2::new(800.0, 500.0));
    assert_near(revealed((4, -2), Some(short)), Pos2::new(300.0, 250.0));
    let left = Rect::from_min_max(Pos2::ZERO, Pos2::new(200.0, 500.0));
    assert_near(
        revealed((-2, 1), Some(left)),
        Pos2::new(200.0 + 90.0, 250.0),
    );
    let elsewhere = Rect::from_min_max(Pos2::new(900.0, 0.0), Pos2::new(1000.0, 100.0));
    assert_near(revealed((4, -2), Some(elsewhere)), Pos2::new(710.0, 250.0));
}

#[test]
fn uncovered_is_the_wider_side_beside_the_panel_column() {
    let left_part = Rect::from_min_max(Pos2::ZERO, Pos2::new(600.0, 500.0));
    let tall = Rect::from_min_max(Pos2::new(600.0, 100.0), Pos2::new(780.0, 480.0));
    assert_eq!(uncovered(VIEW, tall, 120.0), left_part);
    let short = Rect::from_min_max(Pos2::new(600.0, 420.0), Pos2::new(780.0, 480.0));
    assert_eq!(
        uncovered(VIEW, short, 120.0),
        left_part,
        "the column above counts too"
    );
    let top_left = Rect::from_min_max(Pos2::new(-20.0, -20.0), Pos2::new(300.0, 100.0));
    assert_eq!(
        uncovered(VIEW, top_left, 120.0),
        Rect::from_min_max(Pos2::new(300.0, 0.0), VIEW.max)
    );
}

#[test]
fn a_panel_with_no_room_beside_it_leaves_the_strip_above_or_below() {
    let view = Rect::from_min_max(Pos2::ZERO, Pos2::new(360.0, 300.0));
    let low = Rect::from_min_max(Pos2::new(0.0, 183.0), Pos2::new(352.0, 282.0));
    let above = Rect::from_min_max(Pos2::ZERO, Pos2::new(360.0, 183.0));
    assert_eq!(uncovered(view, low, 120.0), above);
    let high = Rect::from_min_max(Pos2::new(50.0, 10.0), Pos2::new(402.0, 100.0));
    assert_eq!(
        uncovered(view, high, 120.0),
        Rect::from_min_max(Pos2::new(0.0, 100.0), view.max)
    );
    let tall = Rect::from_min_max(Pos2::new(0.0, 8.0), Pos2::new(352.0, 292.0));
    assert_eq!(uncovered(view, tall, 120.0), view, "no strip has room");

    let mut camera = camera_over(view);
    camera.reveal((0, 0), Some(low));
    let margin = 0.25 * above.height();
    assert_near(
        camera.center_of(view, (0, 0)),
        Pos2::new(180.0, above.bottom() - margin),
    );
}

#[test]
fn reveal_survives_tiny_and_covered_views() {
    let tiny = Rect::from_min_size(Pos2::ZERO, vec2(10.0, 10.0));
    let mut camera = camera_over(tiny);
    camera.reveal((0, 0), None);
    assert_near(camera.center_of(tiny, (0, 0)), tiny.center());
    camera.reveal((1, 0), None);
    assert_near(camera.center_of(tiny, (1, 0)), tiny.center());

    let all = VIEW.expand(10.0);
    assert_near(revealed((4, -2), Some(all)), Pos2::new(710.0, 250.0));

    let empty = Rect::from_min_size(Pos2::new(5.0, 5.0), Vec2::ZERO);
    let mut camera = camera_over(empty);
    camera.reveal((3, 0), None);
    assert_eq!(camera.center, Vec2::ZERO, "an empty view does not move");

    let mut camera = camera_over(VIEW);
    camera.view = None;
    camera.reveal((30, 0), None);
    assert_eq!(
        camera.center,
        Vec2::ZERO,
        "nothing moves before the first frame"
    );
}

#[test]
fn zoom_steps_scale_by_a_quarter_around_the_focus() {
    let mut camera = camera_over(VIEW);
    let focus = camera.center_of(VIEW, (3, -1));
    camera.zoom_step(Zoom::In, Some((3, -1)));
    assert_eq!(camera.scale, 75.0);
    assert_near(camera.center_of(VIEW, (3, -1)), focus);

    camera.zoom_step(Zoom::Out, Some((3, -1)));
    assert!((camera.scale - 60.0).abs() < 1e-3);
    assert_near(camera.center_of(VIEW, (3, -1)), focus);

    let mut camera = camera_over(VIEW);
    camera.zoom_step(Zoom::Out, None);
    assert_eq!(camera.scale, 48.0);
    assert_near(camera.center_of(VIEW, (0, 0)), VIEW.center());
    let spread = VIEW.center() + (focus - VIEW.center()) * 0.8;
    assert_near(camera.center_of(VIEW, (3, -1)), spread);
}

#[test]
fn zoom_steps_stop_at_the_scale_limits() {
    let mut camera = camera_over(VIEW);
    for _ in 0..20 {
        camera.zoom_step(Zoom::In, None);
    }
    assert_eq!(camera.scale, MAX_SCALE);
    for _ in 0..40 {
        camera.zoom_step(Zoom::Out, None);
    }
    assert_eq!(camera.scale, MIN_SCALE);
    camera.view = None;
    camera.zoom_step(Zoom::In, None);
    assert_eq!(
        camera.scale, MIN_SCALE,
        "nothing changes before the first frame"
    );
}

fn painted(
    selected: Option<HexCell>,
    cursor: Option<HexCell>,
    hover: Option<HexCell>,
) -> Vec<PathShape> {
    let world = World::from_territories(vec![SceneTerritory {
        name: "Fixture".into(),
        anchor: (0, 0),
        workspace: "/fixture".into(),
        tasks: vec![SceneTask {
            cell: (0, 0),
            title: "Task".into(),
            objective: String::new(),
            status: Status::Idle,
            detail: None,
        }],
    }])
    .expect("fixture world");
    let ctx = egui::Context::default();
    let mut camera = Camera::new(&world);
    let mut output = None;
    for pointer in [
        None,
        hover.map(|cell| camera_over(VIEW).center_of(VIEW, cell)),
    ] {
        output = Some(ctx.run(
            RawInput {
                screen_rect: Some(VIEW),
                events: pointer.map(Event::PointerMoved).into_iter().collect(),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| camera.show(ui, &world, selected, cursor, None));
            },
        ));
    }
    output
        .expect("two frames ran")
        .shapes
        .into_iter()
        .filter_map(|shape| match shape.shape {
            Shape::Path(path) if path.points.len() == 6 => Some(path),
            _ => None,
        })
        .collect()
}

fn stroked(paths: &[PathShape], color: Color32) -> Vec<&PathShape> {
    paths
        .iter()
        .filter(|path| matches!(path.stroke.color, ColorMode::Solid(stroke) if stroke == color))
        .collect()
}

fn center(path: &PathShape) -> Pos2 {
    Rect::from_points(&path.points).center()
}

#[test]
fn the_cursor_has_its_own_outline_on_each_kind_of_hex() {
    let paths = painted(None, None, None);
    assert!(stroked(&paths, CURSOR).is_empty(), "no cursor, no outline");

    let camera = camera_over(VIEW);
    let paths = painted(None, Some((0, 0)), None);
    let [face] = stroked(&paths, CURSOR)[..] else {
        panic!("one cursor outline on the task");
    };
    let lifted = camera.center_of(VIEW, (0, 0)) - vec2(0.0, LIFT * 60.0);
    assert_near(center(face), lifted);
    assert_eq!(face.stroke.width, 2.5, "as wide as the hover edge");

    for cell in [(0, 1), (3, 0)] {
        let paths = painted(None, Some(cell), None);
        let [outline] = stroked(&paths, CURSOR)[..] else {
            panic!("one cursor outline at {cell:?}");
        };
        assert_near(center(outline), camera.center_of(VIEW, cell));
    }
}

#[test]
fn the_selection_outranks_the_cursor_and_the_cursor_outranks_hover() {
    let paths = painted(Some((0, 0)), Some((0, 0)), None);
    assert!(stroked(&paths, CURSOR).is_empty());
    assert_eq!(stroked(&paths, GOLD).len(), 1);

    let paths = painted(None, None, Some((3, 0)));
    assert_eq!(
        stroked(&paths, GRID_OUTLINE).len(),
        1,
        "hover outlines empty ground"
    );
    let paths = painted(None, Some((3, 0)), Some((3, 0)));
    assert!(stroked(&paths, GRID_OUTLINE).is_empty());
    assert_eq!(stroked(&paths, CURSOR).len(), 1);

    let paths = painted(None, Some((0, 0)), Some((0, 0)));
    assert!(stroked(&paths, Color32::WHITE).is_empty());
    assert_eq!(stroked(&paths, CURSOR).len(), 1);
}

#[test]
fn reserve_frontier_excludes_edges_against_claims_and_reserves() {
    let anchor = (0, 0);
    let mut world = World {
        projects: Vec::new(),
        tasks: Vec::new(),
        tiles: [(
            anchor,
            Tile {
                project: 0,
                task: None,
            },
        )]
        .into(),
        reserves: neighbors(anchor).map(|cell| (cell, 0)).collect(),
    };
    assert_eq!(
        reserve_frontier(&world, (0, 1)).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    world.reserves.insert((1, 1), 1);
    assert_eq!(reserve_frontier(&world, (0, 1)).collect::<Vec<_>>(), [1, 2]);
}

#[test]
fn zoom_keeps_pointer_on_same_world_position() {
    let mut camera = Camera {
        center: vec2(-12.0, 20.0),
        scale: 40.0,
        fit_on_open: false,
        pan_from: None,
        grid_texture: None,
        view: None,
    };
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 500.0));
    let cell = (-7, 15);
    let before = camera.center_of(rect, cell);
    camera.zoom(rect, before, 1.3);
    assert!(
        before.distance(camera.center_of(rect, cell)) < 0.01,
        "pointer must stay anchored"
    );
}

#[test]
fn visible_range_and_hit_test_work_at_negative_coordinates() {
    let camera = Camera {
        center: basis((-100, -50)),
        scale: 55.0,
        fit_on_open: false,
        pan_from: None,
        grid_texture: None,
        view: None,
    };
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 500.0));
    let cell = (-100, -50);
    let top = camera.top(rect, cell, LIFT);
    assert!(
        camera.visible(rect).contains(&cell),
        "center hex must be drawn"
    );
    assert!(
        contains(
            &top,
            camera.center_of(rect, cell) - vec2(0.0, LIFT * camera.scale)
        ),
        "raised top center is selectable"
    );
    assert!(
        !contains(&top, rect.left_top()),
        "outside does not select the hex"
    );
}
