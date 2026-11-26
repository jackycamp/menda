use super::task_graph::{Graph, NodeKey};
use super::*;
use ratatui::{Terminal, backend::TestBackend};
#[test]
fn fictional_nodes_have_distinct_selection_and_never_override_a_real_record() {
    let mut app = App::demo_large();
    app.screen = Screen::Details;
    let graph = Graph::recorded(&app.source.tasks[0], &[], &[]);
    assert_eq!(graph.nodes.len(), 8);
    assert!(graph.nodes.iter().all(|node| node.step.is_none()));
    app.graph_area = ratatui::layout::Rect::new(0, 0, 100, 26);
    let first = graph.nodes[0].key;
    let second = graph.nodes[1].key;
    app.graph_node = Some(first);
    app.move_graph(KeyCode::Right);
    assert_eq!(
        app.graph_node,
        Some(second),
        "no-Step nodes have separate identities"
    );
    let task = &app.source.tasks[0];
    let output = spatial::node_text(&app, task, Some(second));
    let node = &task.demo_graph.as_ref().expect("fictional graph").nodes[1];
    assert_eq!(
        output,
        (
            format!("Fictional session: {}", node.session),
            "Fictional output".into(),
            node.output.clone()
        )
    );
    assert_ne!(
        spatial::node_text(&app, task, Some(first)),
        output,
        "node navigation changes exact session and output"
    );
    let mut task = app.source.tasks.remove(0);
    task.record=Some(serde_json::from_value(serde_json::json!({"id":"real","project_id":"project","title":"Real task","objective":"Real history only","acceptance":"","status":"todo","revision":1,"created_at":1,"updated_at":1})).expect("persistent task"));
    let recorded = Graph::recorded(&task, &[], &[]);
    assert_eq!(recorded.nodes.len(), 1);
    assert_eq!(recorded.nodes[0].key, NodeKey::Task);
    assert_eq!(task.footprint(), (84.0, 48.0));
    assert!(
        !spatial::node_text(&app, &task, Some(second))
            .0
            .contains("Fictional")
    );
}
#[test]
fn large_demo_details_render_and_select_later_nodes_at_ordinary_sizes() {
    let mut app = App::demo_large();
    app.spatial.selection = Some(app.source.tasks[8].key().into());
    app.screen = Screen::Details;
    for (width, height) in [(80, 24), (110, 38), (140, 40)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        app.graph_node = Some(Graph::recorded(&app.source.tasks[8], &[], &[]).nodes[15].key);
        terminal
            .draw(|f| view::render(f, &mut app))
            .expect("large details");
        assert_eq!(app.graph_node, Some(NodeKey::Demo(8 * 32 + 15)));
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("Results:") && text.contains("Image cards"));
    }
}
