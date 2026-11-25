use super::*;

#[test]
fn wide_and_compact_layouts_use_spatial_cards() {
    let wide = Cards::new(Rect::new(0, 0, 94, 17), 4, 0);
    assert_eq!(wide.boxes.len(), 4);
    assert_eq!(wide.boxes[0].1.y, wide.boxes[2].1.y);
    assert!(wide.boxes[3].1.y > wide.boxes[2].1.y);
    assert_eq!(wide.boxes[3].1.x, wide.boxes[2].1.x);
    let compact = Cards::new(Rect::new(0, 0, 70, 12), 4, 0);
    assert_eq!(compact.boxes.len(), 4);
    assert_eq!(compact.boxes[1].1.x, compact.boxes[2].1.x);
    assert_eq!(compact.boxes[0].1.x, compact.boxes[3].1.x);
}

fn graph() -> Graph {
    let mut graph = Graph::default();
    let mut previous = None;
    for step in [
        Step::Plan,
        Step::Implement,
        Step::Review,
        Step::Assess,
        Step::Implement,
    ] {
        graph.visit(
            step,
            if step == Step::Review {
                "Changes requested"
            } else {
                "Done"
            },
            &mut previous,
        );
    }
    graph
}

fn cells(route: &Route) -> Vec<(u16, u16)> {
    let mut points = vec![];
    for pair in route.points.windows(2) {
        assert!(
            pair[0].0 == pair[1].0 || pair[0].1 == pair[1].1,
            "connectors must be orthogonal"
        );
        let mut at = pair[0];
        points.push(at);
        while at != pair[1] {
            at = (
                if at.0 < pair[1].0 {
                    at.0 + 1
                } else if at.0 > pair[1].0 {
                    at.0 - 1
                } else {
                    at.0
                },
                if at.1 < pair[1].1 {
                    at.1 + 1
                } else if at.1 > pair[1].1 {
                    at.1 - 1
                } else {
                    at.1
                },
            );
            points.push(at);
        }
    }
    points
}

#[test]
fn actual_edges_and_self_loops_have_destination_arrows_outside_every_box() {
    let mut graph = graph();
    graph.edges.extend([(0, 0), (1, 1), (2, 2), (3, 3), (3, 2)]);
    for area in [Rect::new(0, 0, 94, 15), Rect::new(0, 0, 70, 12)] {
        let cards = Cards::new(area, 4, 1);
        let routes = routes(&graph, &cards);
        assert_eq!(routes.len(), graph.edges.len());
        let mut destinations = std::collections::HashMap::new();
        for ((_, target), route) in graph.edges.iter().zip(routes) {
            for point in cells(&route) {
                assert!(
                    area.contains(Position::new(point.0, point.1)),
                    "connector must fit graph area: {point:?}"
                );
                assert!(
                    cards
                        .boxes
                        .iter()
                        .all(|(_, rect)| !rect.contains(Position::new(point.0, point.1))),
                    "connector must not enter a node: {point:?}"
                );
            }
            let last = route.points.last().copied().expect("route destination");
            if let Some(previous) = destinations.insert(last, route.arrow) {
                assert_eq!(
                    previous, route.arrow,
                    "opposite arrowheads must not overlap"
                );
            }
            let next = match route.arrow {
                "→" => (last.0 + 1, last.1),
                "←" => (last.0 - 1, last.1),
                "↓" => (last.0, last.1 + 1),
                "↑" => (last.0, last.1 - 1),
                _ => panic!("unexpected arrow"),
            };
            assert!(
                cards.boxes[*target]
                    .1
                    .contains(Position::new(next.0, next.1)),
                "arrow must point into its destination"
            );
        }
    }
}

#[test]
fn arrows_follow_spatial_positions_at_wide_and_standard_sizes() {
    let graph = graph();
    let compact = Rect::new(0, 0, 70, 12);
    for (from, key, to) in [
        (0, KeyCode::Right, 1),
        (1, KeyCode::Down, 2),
        (2, KeyCode::Left, 3),
        (3, KeyCode::Up, 0),
    ] {
        assert_eq!(move_selection(compact, &graph, from, key), to);
    }
    let wide = Rect::new(0, 0, 94, 15);
    for (from, key, to) in [
        (0, KeyCode::Right, 1),
        (1, KeyCode::Right, 2),
        (2, KeyCode::Down, 3),
        (3, KeyCode::Up, 2),
    ] {
        assert_eq!(move_selection(wide, &graph, from, key), to);
    }
}

#[test]
fn boxed_nodes_show_complete_labels_and_status_at_standard_sizes() {
    use ratatui::{Terminal, backend::TestBackend};
    let graph = graph();
    for (width, height) in [(94, 15), (70, 12)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        terminal
            .draw(|frame| render(frame, frame.area(), &graph, 1))
            .expect("spatial graph");
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        for label in [
            "Plan",
            "Implement",
            "Review",
            "Assess findings",
            "Changes requested",
        ] {
            assert!(
                text.contains(label),
                "complete label must fit {width}x{height}: {label}"
            );
        }
        assert!(text.matches('┌').count() >= 4, "each node must have a box");
    }
}

#[test]
fn a_single_recorded_role_keeps_its_self_loop_visible_when_space_allows() {
    use ratatui::{Terminal, backend::TestBackend};
    let mut graph = Graph::default();
    let mut previous = None;
    graph.visit(Step::Plan, "Done", &mut previous);
    graph.visit(Step::Plan, "Running", &mut previous);
    let mut terminal = Terminal::new(TestBackend::new(70, 12)).expect("terminal");
    terminal
        .draw(|frame| render(frame, frame.area(), &graph, 0))
        .expect("self loop");
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(
        text.contains("←"),
        "a single role retry still needs its recorded loop"
    );
}

#[test]
fn orthogonal_turns_have_clean_corners_without_invented_strokes() {
    use ratatui::{Terminal, backend::TestBackend};
    let mut terminal = Terminal::new(TestBackend::new(8, 6)).expect("terminal");
    let route = Route {
        points: vec![(2, 1), (4, 1), (4, 4), (1, 4)],
        arrow: "←",
    };
    terminal
        .draw(|frame| draw_routes(frame, frame.area(), &[route]))
        .expect("route");
    let buffer = terminal.backend().buffer();
    assert_eq!(buffer[(4, 1)].symbol(), "┐");
    assert_eq!(buffer[(4, 4)].symbol(), "┘");
    assert_eq!(buffer[(1, 4)].symbol(), "←");
}
