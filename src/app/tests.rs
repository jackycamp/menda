//! Exercise map geometry and the egui input path.

use std::path::PathBuf;

use eframe::egui::{Event, FullOutput, PointerButton, Pos2, RawInput, Rect, Shape, vec2};

use super::*;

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

fn text_position(output: &FullOutput, label: &str) -> Pos2 {
    fn find(shape: &Shape, label: &str) -> Option<Pos2> {
        match shape {
            Shape::Text(text) if text.galley.text() == label => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            Shape::Vec(children) => children.iter().find_map(|shape| find(shape, label)),
            _ => None,
        }
    }

    output
        .shapes
        .iter()
        .find_map(|value| find(&value.shape, label))
        .unwrap_or_else(|| panic!("could not find {label:?} in the displayed frame"))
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

    let mut app = App::new(World::demo(PathBuf::from(".")));
    let ctx = UiContext::default();
    let reserve = Pos2::new(600.0, 472.0);
    let away = Pos2::new(240.0, 600.0);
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
    assert_eq!(app.selected, Some((0, 1)), "reserve remains selected");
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
fn large_demo_contains_twenty_connected_territories_and_both_count_limits() {
    let world = World::demo_large(PathBuf::from("/fixture"), 42);
    assert_eq!(world.projects.len(), 20);
    for kind in [
        activity::Kind::Idle,
        activity::Kind::Running,
        activity::Kind::Waiting,
        activity::Kind::Blocked,
        activity::Kind::Failed,
        activity::Kind::Completed,
        activity::Kind::Queued,
        activity::Kind::Cancelling,
        activity::Kind::Stopped,
    ] {
        assert!(
            world.tasks.iter().any(|task| task.activity.kind == kind),
            "large demo contains {kind:?}"
        );
    }
    let counts: Vec<_> = (0..world.projects.len())
        .map(|index| {
            world
                .tasks
                .iter()
                .filter(|task| task.project == index)
                .count()
        })
        .collect();
    assert!(counts.contains(&0) && counts.contains(&200));
    assert!(counts.iter().all(|&count| count <= 200));
    assert_eq!(
        world.tiles.len(),
        world.tasks.len() + counts.iter().filter(|&&count| count == 0).count()
    );
    let directions = [(1, 0), (0, 1), (-1, 1), (-1, 0), (0, -1), (1, -1)];
    for (index, project) in world.projects.iter().enumerate() {
        let mut seen = std::collections::HashSet::from([project.anchor]);
        let mut queue = vec![project.anchor];
        while let Some((q, r)) = queue.pop() {
            for (dq, dr) in directions {
                let next = (q + dq, r + dr);
                if world
                    .tiles
                    .get(&next)
                    .is_some_and(|tile| tile.project == index)
                    && seen.insert(next)
                {
                    queue.push(next);
                }
            }
        }
        assert_eq!(
            seen.len(),
            counts[index].max(1),
            "{} must stay connected",
            project.name
        );
    }
}

#[test]
fn running_tile_rises_and_settles_without_moving_other_tasks() {
    let mut app = App::new(World::demo(PathBuf::from(".")));
    app.world.tasks[0].activity = activity::Activity::demo(activity::Kind::Running);
    let ctx = UiContext::default();
    let low = frame_at(&ctx, &mut app, Vec::new(), Some(0.0));
    let high = frame_at(&ctx, &mut app, Vec::new(), Some(1.6));
    let low_again = frame_at(&ctx, &mut app, Vec::new(), Some(3.2));
    let height = |frame| text_position(frame, "Plan route").y;
    assert!(
        height(&low) - height(&high) >= 4.0,
        "the running face rises"
    );
    assert!(
        (height(&low) - height(&low_again)).abs() < 1.0,
        "the running face settles again"
    );
    assert_eq!(
        text_position(&low, "Build index"),
        text_position(&high, "Build index")
    );
    click_at(&ctx, &mut app, text_position(&low, "Plan route"));
    assert_eq!(app.selected, Some((0, 0)));
}
