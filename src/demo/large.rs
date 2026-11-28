//! Deterministic, provider-free scale fixtures with explicitly fictional identities and output.
use super::graph::{Graph, Node};
use crate::{
    core::layout::{Placement, Target},
    model::{Draft, Status, Task},
};
const PROJECTS: [&str; 24] = [
    "Image cards",
    "Terminal sessions",
    "Search index",
    "Import pipeline",
    "Task scheduler",
    "Review console",
    "Workspace tools",
    "Event journal",
    "Preview service",
    "Graph explorer",
    "Storage engine",
    "Sync bridge",
    "CLI commands",
    "Agent registry",
    "Repository catalog",
    "Snapshot review",
    "Keyboard navigation",
    "Terminal renderer",
    "Build cache",
    "Test harness",
    "Approval flow",
    "Reconnect handling",
    "Output excerpts",
    "Release checklist",
];
const LABELS: [&str; 16] = [
    "Plan scope",
    "Inspect sources",
    "Design contracts",
    "Build storage",
    "Build commands",
    "Build map",
    "Check persistence",
    "Review interfaces",
    "Address findings",
    "Test reconnect",
    "Check ownership",
    "Gather evidence",
    "Inspect routes",
    "Verify excerpts",
    "Prepare handoff",
    "Final assessment",
];
pub(crate) fn fixtures() -> (Vec<Task>, Vec<Placement>) {
    let mut tasks = Vec::with_capacity(480);
    let mut placements = Vec::with_capacity(504);
    for (project, name) in PROJECTS.iter().enumerate() {
        let repo = format!("/demo/large/{name}");
        let project_id = format!("demo:{repo}");
        // Integer axial columns keep every new project center on the fixed base hex field.
        let row = project / 6;
        let column = project % 6;
        let q = column * 8 + (row % 2) * 4;
        let center_x = 384 * q as i32;
        let center_y = (256.0 * 3_f64.sqrt() * 6.0 * row as f64).round() as i32;
        placements.push(Placement {
            target: Target::Project { id: project_id },
            x: center_x - 110,
            y: center_y - 40,
            revision: 1,
            hex: None,
        });
        for work in 0..20 {
            let ordinal = project * 20 + work;
            let id = format!("demo-large-{project:02}-{work:02}");
            let status = [
                Status::Todo,
                Status::Queued,
                Status::Running,
                Status::Paused,
                Status::NeedsReview,
                Status::Blocked,
                Status::Completed,
            ][ordinal % 7];
            let count = 8 + ordinal % 9;
            let nodes=(0..count).map(|index|Node{id:(ordinal*32+index) as u32,label:LABELS[index].into(),status:if status==Status::Completed||index<count/2 {"Done"} else if index==count/2 {status.label()} else {"Queued"},session:format!("fictional-{project:02}-{work:02}-{index:02}"),output:format!("Fictional output for {} in {name}, work item {}. No provider or subprocess ran. I inspected the proposed change, compared the surrounding interfaces, and recorded the next check. Preserve task ownership and the user's original files. The next step checks reconnect behavior, readable output, and explicit human approval. This deliberately long fixture excerpt exercises wrapping across several lines, including Unicode e\u{301}, 👩‍💻 and 界. It is illustrative text rather than evidence that a command or verification completed.",LABELS[index],work+1),column:index%4,row:index/4}).collect();
            let mut edges: Vec<_> = (0..count - 1).map(|i| (i, i + 1)).collect();
            edges.extend([(0, 2), (1, 3), (count - 1, 4)]);
            tasks.push(Task {
                demo_id: id.clone(),
                demo_graph: Some(Graph { nodes, edges }),
                record: None,
                draft: Draft {
                    repo: repo.clone(),
                    title: format!("{name} / work {:02}", work + 1),
                    objective: "Explore a fictional workstream at scale".into(),
                    acceptance: "This fixture launches nothing and persists nothing".into(),
                },
                status,
                step: None,
                activity: "Fictional work only; no process",
                agent: "Fictional agent; not launched",
                elapsed: "Illustrative duration".into(),
                attention: if status == Status::Blocked {
                    "Which interface should this fictional change preserve?"
                } else {
                    "None"
                },
                history: vec![],
            });
            placements.push(Placement {
                target: Target::Task { id },
                x: 110 + (work % 5) as i32 * 320 - 640,
                y: 40 + (work / 5) as i32 * 288 - 432,
                revision: 1,
                hex: None,
            });
        }
    }
    (tasks, placements)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    #[test]
    fn fixture_has_stable_unique_entities_and_explicit_fictional_work() {
        let (tasks, positions) = fixtures();
        let (again, again_positions) = fixtures();
        assert_eq!(tasks.len(), 480);
        assert_eq!(positions, again_positions);
        assert_eq!(
            tasks.iter().map(Task::key).collect::<Vec<_>>(),
            again.iter().map(Task::key).collect::<Vec<_>>()
        );
        assert_eq!(
            tasks.iter().map(Task::key).collect::<HashSet<_>>().len(),
            480
        );
        assert_eq!(
            tasks
                .iter()
                .map(|t| t.draft.repo.as_str())
                .collect::<HashSet<_>>()
                .len(),
            24
        );
        assert_eq!(
            positions
                .iter()
                .filter(|p| matches!(p.target, Target::Project { .. }))
                .count(),
            24
        );
        assert!(
            tasks
                .iter()
                .all(|t| t.record.is_none() && t.history.is_empty())
        );
        assert!(
            tasks
                .iter()
                .any(|t| t.demo_graph.as_ref().expect("fixture graph").nodes.len() == 16)
        );
        for task in &tasks {
            let graph = task.demo_graph.as_ref().expect("explicit graph");
            assert!((8..=16).contains(&graph.nodes.len()));
            assert_eq!(
                graph
                    .nodes
                    .iter()
                    .map(|n| n.id)
                    .collect::<HashSet<_>>()
                    .len(),
                graph.nodes.len()
            );
            assert!(
                graph
                    .edges
                    .iter()
                    .all(|&(a, b)| a < graph.nodes.len() && b < graph.nodes.len())
            );
            assert!(
                graph.edges.contains(&(0, 2)) && graph.edges.contains(&(1, 3)),
                "branch and join"
            );
            assert!(
                graph.edges.contains(&(graph.nodes.len() - 1, 4)),
                "feedback cycle"
            );
            assert!(
                graph
                    .nodes
                    .iter()
                    .all(|node| node.output.contains("Fictional")
                        && node.session.starts_with("fictional-")
                        && node.output.len() > 400)
            );
        }
        assert_eq!(crate::demo::fixtures().len(), 7, "small demo remains small");
    }
    #[test]
    fn graph_routes_are_orthogonal_and_never_cross_card_interiors() {
        let (tasks, _) = fixtures();
        for task in tasks.iter().take(9) {
            let graph = task.demo_graph.as_ref().expect("graph");
            for path in graph.routes() {
                for pair in path.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    assert!(a.0 == b.0 || a.1 == b.1, "orthogonal segment");
                    for node in 0..graph.nodes.len() {
                        let (x, y, w, h) = graph.rectangle(node);
                        let crosses = if a.0 == b.0 {
                            a.0 > x && a.0 < x + w && a.1.min(b.1) < y + h && a.1.max(b.1) > y
                        } else {
                            a.1 > y && a.1 < y + h && a.0.min(b.0) < x + w && a.0.max(b.0) > x
                        };
                        assert!(!crosses, "route {a:?}->{b:?} crosses node{node}");
                    }
                }
            }
        }
    }
}
