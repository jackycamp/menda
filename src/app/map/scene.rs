//! Desktop scene data from either a daemon snapshot or the in-memory demo.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::core::layout::{HexCell, Placement, neighbors, reserve_owner};
use crate::ipc::{Project, Todo};

use crate::app::activity::{Activity, Kind};

pub(in crate::app) struct World {
    pub projects: Vec<Territory>,
    pub tasks: Vec<Task>,
    pub tiles: HashMap<HexCell, Tile>,
    pub reserves: HashMap<HexCell, usize>,
}

pub(in crate::app) struct Territory {
    pub id: Option<String>,
    pub name: String,
    pub anchor: HexCell,
    pub color: usize,
}

pub(in crate::app) struct Task {
    pub id: Option<String>,
    pub project: usize,
    pub title: String,
    pub objective: String,
    pub workspace: PathBuf,
    pub activity: Activity,
}

impl Task {
    fn saved(task: Todo, project: usize, workspace: PathBuf) -> Self {
        let activity = Activity::saved(&task);
        Self {
            id: Some(task.id),
            project,
            title: task.title,
            objective: task.objective,
            workspace,
            activity,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(in crate::app) struct Tile {
    pub project: usize,
    pub task: Option<usize>,
}

impl World {
    pub fn saved(projects: Vec<Project>, todos: Vec<Todo>, placements: &[Placement]) -> Self {
        let positions: HashMap<_, _> = placements
            .iter()
            .filter_map(|p| Some(((p.target.kind(), p.target.id()), p.hex?)))
            .collect();
        let mut world = Self::empty();
        let mut ids = HashMap::new();
        for project in projects {
            if let Some(&anchor) = positions.get(&("project", project.id.as_str())) {
                let index = world.add_project(Some(project.id.clone()), project.name, anchor);
                ids.insert(project.id, (index, PathBuf::from(project.repo_path)));
            }
        }
        for task in todos {
            if let (Some((project, workspace)), Some(&cell)) = (
                ids.get(&task.project_id),
                positions.get(&("task", task.id.as_str())),
            ) {
                world.add_task(cell, Task::saved(task, *project, workspace.clone()));
            }
        }
        world.refresh_reserves();
        world
    }

    pub fn demo(workspace: PathBuf) -> Self {
        let mut world = Self::empty();
        let atlas = world.add_project(None, "Atlas".into(), (0, 0));
        let delta = world.add_project(None, "Delta".into(), (3, -1));
        let orchard = world.add_project(None, "Orchard".into(), (-3, 1));
        for (project, cells) in [
            (
                atlas,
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
                delta,
                [
                    ((3, -1), "Trace flow", "Follow data from input to output."),
                    ((4, -2), "Check gauge", "Find a useful progress signal."),
                    ((4, -1), "Map bank", "Identify the boundary of the system."),
                ],
            ),
            (
                orchard,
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
        ] {
            for (cell, title, objective) in cells {
                world.add_task(
                    cell,
                    Task {
                        id: None,
                        project,
                        title: title.into(),
                        objective: objective.into(),
                        workspace: workspace.clone(),
                        activity: Activity::demo(Kind::Idle),
                    },
                );
            }
        }
        world.refresh_reserves();
        world
    }

    pub fn demo_large(workspace: PathBuf, seed: u64) -> Self {
        const NAMES: [&str; 20] = [
            "Atlas",
            "Birch",
            "Cairn",
            "Delta",
            "Ember",
            "Fjord",
            "Grove",
            "Harbor",
            "Isle",
            "Juniper",
            "Kestrel",
            "Lagoon",
            "Mesa",
            "Northwind",
            "Orchard",
            "Pine",
            "Quarry",
            "Ridge",
            "Summit",
            "Tern",
        ];
        const EXAMPLES: [Kind; 9] = [
            Kind::Idle,
            Kind::Completed,
            Kind::Running,
            Kind::Waiting,
            Kind::Blocked,
            Kind::Failed,
            Kind::Queued,
            Kind::Cancelling,
            Kind::Stopped,
        ];
        let mut world = Self::empty();
        let mut random = DemoRandom(seed);
        let mut counts: [usize; NAMES.len()] = std::array::from_fn(|_| random.below(201));
        counts[0] = 0;
        counts[1] = 200;
        for i in (1..counts.len()).rev() {
            let j = random.below(i + 1);
            counts.swap(i, j);
        }
        for (i, name) in NAMES.into_iter().enumerate() {
            let col = (i % 5) as i32;
            let row = (i / 5) as i32;
            let anchor = (
                col * 24 + random.below(5) as i32,
                row * 24 - col * 12 + random.below(5) as i32,
            );
            let project = world.add_project(None, name.into(), anchor);
            let mut frontier = vec![anchor];
            let mut seen = HashSet::from([anchor]);
            for number in 1..=counts[i] {
                let cell = frontier.swap_remove(random.below(frontier.len()));
                let kind = if counts[i] == 200 && number <= EXAMPLES.len() {
                    EXAMPLES[number - 1]
                } else {
                    match random.below(30) {
                        0..=2 => Kind::Running,
                        3..=4 => Kind::Waiting,
                        5 => Kind::Blocked,
                        6 => Kind::Failed,
                        7 => Kind::Queued,
                        8 => Kind::Stopped,
                        9..=15 => Kind::Completed,
                        _ => Kind::Idle,
                    }
                };
                world.add_task(
                    cell,
                    Task {
                        id: None,
                        project,
                        title: format!("{name} task {number}"),
                        objective: "Fictional task in the large map demo.".into(),
                        workspace: workspace.clone(),
                        activity: Activity::demo(kind),
                    },
                );
                for next in neighbors(cell) {
                    // A radius of 8 contains 217 cells, enough for 200 tasks.
                    let (q, r) = (next.0 - anchor.0, next.1 - anchor.1);
                    if q.abs().max(r.abs()).max((q + r).abs()) <= 8 && seen.insert(next) {
                        frontier.push(next);
                    }
                }
            }
        }
        world.refresh_reserves();
        world
    }

    pub fn insert_saved(&mut self, project: Project, task: Option<Todo>, cell: HexCell) {
        if let Some(task) = task {
            let Some(index) = self
                .projects
                .iter()
                .position(|entry| entry.id.as_deref() == Some(&project.id))
            else {
                return;
            };
            self.add_task(
                cell,
                Task::saved(task, index, PathBuf::from(project.repo_path)),
            );
        } else {
            self.add_project(Some(project.id), project.name, cell);
        }
        self.refresh_reserves();
    }

    /// Remove missing tasks, remap the remaining tile indices, and restore empty anchors.
    pub fn sync_tasks(&mut self, mut keep: impl FnMut(&mut Task) -> bool) {
        let mut indices = Vec::with_capacity(self.tasks.len());
        let mut next = 0;
        self.tasks.retain_mut(|task| {
            let index = keep(task).then(|| {
                let index = next;
                next += 1;
                index
            });
            indices.push(index);
            index.is_some()
        });
        if indices.len() != self.tasks.len() {
            self.tiles.retain(|&cell, tile| {
                if let Some(index) = tile.task {
                    tile.task = indices[index];
                }
                tile.task.is_some() || self.projects[tile.project].anchor == cell
            });
            self.refresh_reserves();
        }
    }

    fn refresh_reserves(&mut self) {
        self.reserves = self
            .tiles
            .keys()
            .copied()
            .flat_map(neighbors)
            .filter_map(|cell| {
                reserve_owner(cell, |at| self.tiles.get(&at).map(|tile| tile.project))
                    .map(|owner| (cell, owner))
            })
            .collect();
    }

    fn empty() -> Self {
        Self {
            projects: Vec::new(),
            tasks: Vec::new(),
            tiles: HashMap::new(),
            reserves: HashMap::new(),
        }
    }

    fn add_project(&mut self, id: Option<String>, name: String, anchor: HexCell) -> usize {
        let project = self.projects.len();
        self.projects.push(Territory {
            id,
            name,
            anchor,
            color: project % 4,
        });
        self.tiles.insert(
            anchor,
            Tile {
                project,
                task: None,
            },
        );
        project
    }

    fn add_task(&mut self, cell: HexCell, task: Task) {
        self.tiles.insert(
            cell,
            Tile {
                project: task.project,
                task: Some(self.tasks.len()),
            },
        );
        self.tasks.push(task);
    }
}

// A reproducible, dependency-free generator for fictional layout data.
struct DemoRandom(u64);

impl DemoRandom {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((value ^ (value >> 31)) % limit as u64) as usize
    }
}
