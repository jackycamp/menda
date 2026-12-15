//! Open the small fictional scene with `cargo run --example simple_map`.

mod map_window;

use std::path::Path;

use anyhow::Result;
use menda::ui::map::{SceneTask, SceneTerritory, Status};

fn main() -> Result<()> {
    map_window::run(scene)
}

fn scene(workspace: &Path) -> Vec<SceneTerritory> {
    [
        (
            "Atlas",
            (0, 0),
            [
                (
                    (0, 0),
                    "Plan route",
                    "Read the repository and suggest a plan.",
                ),
                ((1, -1), "Build index", "Inspect how the index is built."),
                ((1, 0), "Check map", "Review navigation and task selection."),
            ],
        ),
        (
            "Delta",
            (3, -1),
            [
                ((3, -1), "Trace flow", "Follow data from input to output."),
                ((4, -2), "Check gauge", "Find a useful progress signal."),
                ((4, -1), "Map bank", "Identify the boundary of the system."),
            ],
        ),
        (
            "Orchard",
            (-3, 1),
            [
                (
                    (-3, 1),
                    "Survey orchard",
                    "List the important entry points.",
                ),
                (
                    (-2, 0),
                    "Review tests",
                    "Find the tests for the main behavior.",
                ),
                (
                    (-2, 1),
                    "Document setup",
                    "Describe how to run the project.",
                ),
            ],
        ),
    ]
    .into_iter()
    .map(|(name, anchor, cells)| SceneTerritory {
        name: name.into(),
        anchor,
        workspace: workspace.to_owned(),
        tasks: cells
            .into_iter()
            .map(|(cell, title, objective)| SceneTask {
                cell,
                title: title.into(),
                objective: objective.into(),
                status: Status::Idle,
                detail: None,
                linked_from: Vec::new(),
            })
            .collect(),
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use menda::ui::map::Map;

    #[test]
    fn small_scene_keeps_its_territories_tasks_and_anchors() {
        let territories = scene(Path::new("/fixture"));
        let locations: Vec<_> = territories
            .iter()
            .map(|territory| {
                (
                    territory.name.as_str(),
                    territory.anchor,
                    territory.tasks.len(),
                )
            })
            .collect();
        assert_eq!(
            locations,
            [
                ("Atlas", (0, 0), 3),
                ("Delta", (3, -1), 3),
                ("Orchard", (-3, 1), 3)
            ]
        );
        assert_eq!(territories[0].tasks[0].title, "Plan route");
        assert!(
            territories
                .iter()
                .flat_map(|territory| &territory.tasks)
                .all(|task| task.status == Status::Idle)
        );
        Map::new(territories).expect("the small scene fits the production map");
    }
}
