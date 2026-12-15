//! Open a fictional scene with task links with `cargo run --example map_with_links`.

mod map_window;

use std::path::Path;

use anyhow::Result;
use menda::ui::map::{HexCell, SceneTask, SceneTerritory, Status};

type Task = (HexCell, &'static str, Status, &'static [HexCell]);

const TERRITORIES: [(&str, HexCell, &[Task]); 4] = [
    (
        "Harbor",
        (0, 0),
        &[
            ((0, 0), "Plan release", Status::Completed, &[]),
            ((1, -1), "Split work", Status::Completed, &[(0, 0)]),
            ((1, 0), "Write parser", Status::Running, &[(1, -1)]),
            ((0, 1), "Add tests", Status::Waiting, &[(1, 0)]),
            ((-1, 1), "Fix lint", Status::Blocked, &[(0, 1)]),
            ((0, -1), "Update docs", Status::Idle, &[(1, -1)]),
        ],
    ),
    (
        "Ridge",
        (4, -2),
        &[
            ((4, -2), "Survey site", Status::Completed, &[]),
            ((5, -3), "Draft schema", Status::Running, &[(4, -2)]),
            ((5, -2), "Seed data", Status::Idle, &[]),
            ((4, -1), "Load data", Status::Completed, &[]),
            ((4, 0), "Report gaps", Status::Waiting, &[(5, -3)]),
            ((3, 1), "Check load", Status::Blocked, &[(4, 0)]),
        ],
    ),
    (
        "Lagoon",
        (-4, 1),
        &[
            ((-4, 1), "Map coast", Status::Completed, &[]),
            ((-4, 2), "Chart reef", Status::Completed, &[(-4, 1)]),
            ((-5, 2), "Mark buoys", Status::Idle, &[(-4, 2)]),
        ],
    ),
    (
        "Mesa",
        (-1, 4),
        &[
            ((-1, 4), "Read logs", Status::Completed, &[]),
            ((0, 4), "Find leak", Status::Completed, &[(-1, 4)]),
            ((-1, 5), "Patch leak", Status::Running, &[(0, 4)]),
        ],
    ),
];

fn main() -> Result<()> {
    map_window::run(scene)
}

fn scene(workspace: &Path) -> Vec<SceneTerritory> {
    TERRITORIES
        .iter()
        .map(|&(name, anchor, tasks)| SceneTerritory {
            name: name.into(),
            anchor,
            workspace: workspace.to_owned(),
            tasks: tasks
                .iter()
                .map(|&(cell, title, status, linked_from)| SceneTask {
                    cell,
                    title: title.into(),
                    objective: "Fictional task in the task link demo.".into(),
                    status,
                    detail: None,
                    linked_from: linked_from.to_vec(),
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
    fn every_link_starts_at_a_task_on_the_map() {
        Map::new(scene(Path::new("/fixture"))).expect("the linked scene fits the production map");
    }
}
