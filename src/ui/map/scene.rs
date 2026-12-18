//! What is on the map: territories, tasks, status.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{Result, ensure};

use crate::core::geom::{
    HexCell, Occupant, Placement, in_bounds, neighbors, reserve_owner, task_may_take,
};
use crate::ipc::{Project, Task};

use crate::ui::task_feed::Activity;

/// The status shown on a map task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Status {
    Idle,
    Queued,
    Running,
    /// The lead reported an outcome without closing the task.
    Updated,
    /// Needs user input.
    Waiting,
    Blocked,
    Failed,
    Completed,
    Cancelling,
    Stopped,
}

impl Status {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Queued => "Queued",
            Self::Running => "Running",
            Self::Updated => "Updated",
            Self::Waiting => "Waiting on you",
            Self::Blocked => "Blocked",
            Self::Failed => "Failed",
            Self::Completed => "Completed",
            Self::Cancelling => "Cancelling",
            Self::Stopped => "Stopped",
        }
    }
}

/// A territory and its tasks on a caller-supplied map.
#[derive(Debug)]
pub struct SceneTerritory {
    /// The label shown on the map.
    pub name: String,
    /// The project hex in axial coordinates.
    pub anchor: HexCell,
    /// The workspace shown in task details.
    pub workspace: PathBuf,
    pub tasks: Vec<SceneTask>,
}

/// A task to place in a caller-supplied territory.
#[derive(Debug)]
pub struct SceneTask {
    /// The task hex in axial coordinates.
    pub cell: HexCell,
    pub title: String,
    /// The task objective shown in the details.
    pub objective: String,
    pub status: Status,
    /// An optional explanation of the status.
    pub detail: Option<String>,
    pub linked_from: Vec<HexCell>,
}

pub(crate) struct World {
    pub(crate) projects: Vec<Territory>,
    // Tasks in this vec are sorted by creation order, oldest first.
    pub(crate) tasks: Vec<MapTask>,
    pub(crate) tiles: HashMap<HexCell, Tile>,
    pub(crate) reserves: HashMap<HexCell, usize>,
    pub(crate) links: Vec<(HexCell, HexCell)>,
    pub(crate) scene_links: Vec<(HexCell, HexCell)>,
}

pub(crate) struct Territory {
    pub(crate) id: Option<String>,
    pub(crate) name: String,
    pub(crate) anchor: HexCell,
    pub(super) color: usize,
}

pub(crate) struct MapTask {
    pub(crate) id: Option<String>,
    project: usize,
    pub(crate) title: String,
    pub(crate) objective: String,
    pub(crate) workspace: PathBuf,
    pub(crate) activity: Activity,
    pub(crate) linked_from: Vec<String>,
}

impl MapTask {
    fn saved(task: Task, project: usize, workspace: PathBuf) -> Self {
        let activity = Activity::saved(&task);
        Self {
            id: Some(task.id),
            project,
            title: task.title,
            objective: task.objective,
            workspace,
            activity,
            linked_from: task.linked_from,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Tile {
    pub(crate) project: usize,
    pub(crate) task: Option<usize>,
}

impl World {
    pub(super) fn from_territories(territories: Vec<SceneTerritory>) -> Result<Self> {
        let mut world = Self::empty();
        for territory in territories {
            ensure!(
                in_bounds(territory.anchor),
                "map anchor is out of bounds: {:?}",
                territory.anchor
            );
            ensure!(
                !world.tiles.contains_key(&territory.anchor),
                "duplicate map hex: {:?}",
                territory.anchor
            );
            let project = world.add_project(None, territory.name, territory.anchor);
            for task in territory.tasks {
                ensure!(
                    in_bounds(task.cell),
                    "map task is out of bounds: {:?}",
                    task.cell
                );
                ensure!(
                    world
                        .tiles
                        .get(&task.cell)
                        .is_none_or(|tile| tile.project == project && tile.task.is_none()),
                    "duplicate map hex: {:?}",
                    task.cell
                );
                world
                    .scene_links
                    .extend(task.linked_from.iter().map(|&from| (from, task.cell)));
                world.add_task(
                    task.cell,
                    MapTask {
                        id: None,
                        project,
                        title: task.title,
                        objective: task.objective,
                        workspace: territory.workspace.clone(),
                        activity: Activity::new(task.status, task.detail),
                        linked_from: Vec::new(),
                    },
                );
            }
        }
        for &(from, to) in &world.scene_links {
            ensure!(from != to, "map task links to itself: {to:?}");
            ensure!(
                world.has_task(from),
                "map link starts at a hex without a task: {from:?}"
            );
        }
        world.refresh_reserves();
        world.refresh_links();
        Ok(world)
    }

    pub(crate) fn saved(
        projects: Vec<Project>,
        todos: Vec<Task>,
        placements: &[Placement],
    ) -> Self {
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
                world.add_task(cell, MapTask::saved(task, *project, workspace.clone()));
            }
        }
        world.refresh_reserves();
        world.refresh_links();
        world
    }

    pub(crate) fn insert_saved(&mut self, project: Project, task: Option<Task>, cell: HexCell) {
        if let Some(task) = task {
            // The status feed can add a created task before the form reads its reply.
            if self
                .tasks
                .iter()
                .any(|shown| shown.id.as_deref() == Some(task.id.as_str()))
            {
                return;
            }
            let Some(index) = self
                .projects
                .iter()
                .position(|entry| entry.id.as_deref() == Some(&project.id))
            else {
                return;
            };
            self.add_task(
                cell,
                MapTask::saved(task, index, PathBuf::from(project.repo_path)),
            );
        } else {
            self.add_project(Some(project.id), project.name, cell);
        }
        self.refresh_reserves();
        self.refresh_links();
    }

    // Also remaps the remaining tile indices, restores empty anchors, and
    // refreshes the links, which `keep` can change.
    pub(crate) fn sync_tasks(&mut self, mut keep: impl FnMut(&mut MapTask) -> bool) {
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
        self.refresh_links();
    }

    pub(super) fn can_move_task(&self, from: HexCell, to: HexCell) -> bool {
        let Some(&Tile {
            project,
            task: Some(_),
        }) = self.tiles.get(&from)
        else {
            return false;
        };
        let anchor = self.projects[project].anchor;
        let at = |cell| {
            let tile = self.tiles.get(&cell)?;
            if cell == from && cell != anchor {
                return None;
            }
            Some(Occupant {
                territory: tile.project,
                has_task: cell != from && tile.task.is_some(),
            })
        };
        to != from && task_may_take(to, project, anchor, at)
    }

    pub(crate) fn move_task(&mut self, from: HexCell, to: HexCell) -> bool {
        let Some(&tile) = self.tiles.get(&from) else {
            return false;
        };
        let anchor = self.projects[tile.project].anchor;
        let free = self
            .tiles
            .get(&to)
            .is_none_or(|other| to == anchor && other.task.is_none());
        if tile.task.is_none() || !free {
            return false;
        }
        if anchor == from {
            self.tiles.insert(from, Tile { task: None, ..tile });
        } else {
            self.tiles.remove(&from);
        }
        self.tiles.insert(to, tile);
        for end in self.scene_links.iter_mut().flat_map(|(a, b)| [a, b]) {
            if *end == from {
                *end = to;
            }
        }
        self.refresh_reserves();
        self.refresh_links();
        true
    }

    pub(super) fn task_cell(&self, index: usize) -> Option<HexCell> {
        self.tiles
            .iter()
            .find_map(|(&cell, tile)| (tile.task == Some(index)).then_some(cell))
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

    pub(super) fn has_task(&self, cell: HexCell) -> bool {
        self.tiles
            .get(&cell)
            .is_some_and(|tile| tile.task.is_some())
    }

    fn refresh_links(&mut self) {
        let mut cells = vec![None; self.tasks.len()];
        for (&cell, tile) in &self.tiles {
            if let Some(index) = tile.task {
                cells[index] = Some(cell);
            }
        }
        let by_id: HashMap<&str, HexCell> = self
            .tasks
            .iter()
            .zip(&cells)
            .filter_map(|(task, &cell)| Some((task.id.as_deref()?, cell?)))
            .collect();
        let mut links: Vec<_> = self
            .scene_links
            .iter()
            .copied()
            .filter(|&(from, to)| self.has_task(from) && self.has_task(to))
            .collect();
        for (task, to) in self.tasks.iter().zip(&cells) {
            let Some(to) = *to else { continue };
            links.extend(
                task.linked_from
                    .iter()
                    .filter_map(|from| Some((*by_id.get(from.as_str())?, to))),
            );
        }
        self.links = links;
    }

    fn empty() -> Self {
        Self {
            projects: Vec::new(),
            tasks: Vec::new(),
            tiles: HashMap::new(),
            reserves: HashMap::new(),
            links: Vec::new(),
            scene_links: Vec::new(),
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

    fn add_task(&mut self, cell: HexCell, task: MapTask) {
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

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::core::geom::Target;

    fn project(id: &str) -> Project {
        Project {
            id: id.into(),
            name: id.into(),
            repo_path: "/fixture".into(),
            created_at: 1,
            registration: None,
        }
    }

    fn task(id: &str, project_id: &str) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": id, "project_id": project_id, "title": id,
            "objective": "", "acceptance": "", "status": "todo", "revision": 1,
            "created_at": 1, "updated_at": 1,
        }))
        .expect("fixture task")
    }

    fn placed(target: Target, hex: HexCell) -> Placement {
        Placement {
            target,
            x: 0,
            y: 0,
            revision: 1,
            hex: Some(hex),
        }
    }

    fn ids(world: &World) -> Vec<&str> {
        world
            .tasks
            .iter()
            .filter_map(|task| task.id.as_deref())
            .collect()
    }

    #[test]
    fn tasks_keep_creation_order_across_projects_and_changes() {
        let placements = [
            ("west", (0, 0), false),
            ("east", (8, 0), false),
            ("c", (8, 1), true),
            ("b", (0, 1), true),
            ("a", (9, 0), true),
        ]
        .map(|(id, hex, is_task)| {
            let id = id.to_owned();
            placed(
                if is_task {
                    Target::Task { id }
                } else {
                    Target::Project { id }
                },
                hex,
            )
        });
        let mut world = World::saved(
            vec![project("west"), project("east")],
            vec![task("c", "east"), task("b", "west"), task("a", "east")],
            &placements,
        );
        assert_eq!(ids(&world), ["c", "b", "a"], "the load order, not ID order");

        world.insert_saved(project("west"), Some(task("new", "west")), (1, 0));
        world.insert_saved(project("west"), Some(task("new", "west")), (1, 0));
        assert_eq!(ids(&world), ["c", "b", "a", "new"]);

        world.sync_tasks(|task| task.id.as_deref() != Some("b"));
        assert_eq!(ids(&world), ["c", "a", "new"]);
        let at = |cell| world.tiles[&cell].task.map(|index| ids(&world)[index]);
        assert_eq!(at((1, 0)), Some("new"), "tiles follow the remaining tasks");
        assert_eq!(at((9, 0)), Some("a"));
    }

    #[test]
    fn links_join_tasks_in_any_arrival_order_and_leave_with_either_end() {
        let linked = |id: &str, from: &str| {
            let mut task = task(id, "p");
            task.linked_from = vec![from.into()];
            task
        };
        let placements = [
            placed(Target::Project { id: "p".into() }, (0, 0)),
            placed(Target::Task { id: "d".into() }, (2, 0)),
            placed(Target::Task { id: "c".into() }, (1, 1)),
        ];
        let mut world = World::saved(
            vec![project("p")],
            vec![linked("d", "c"), linked("c", "b")],
            &placements,
        );
        let links = |world: &World| {
            let links: HashSet<_> = world.links.iter().copied().collect();
            assert_eq!(world.links.len(), links.len(), "{:?}", world.links);
            links
        };
        assert_eq!(links(&world), HashSet::from([((1, 1), (2, 0))]));

        for (id, from, cell) in [
            ("e", "d", (3, 0)),
            ("b", "a", (1, 0)),
            ("a", "not-shown", (0, 0)),
        ] {
            world.insert_saved(project("p"), Some(linked(id, from)), cell);
        }
        assert_eq!(
            links(&world),
            HashSet::from([
                ((2, 0), (3, 0)),
                ((1, 1), (2, 0)),
                ((1, 0), (1, 1)),
                ((0, 0), (1, 0)),
            ])
        );

        world.sync_tasks(|task| task.id.as_deref() != Some("c"));
        assert_eq!(
            links(&world),
            HashSet::from([((2, 0), (3, 0)), ((0, 0), (1, 0))])
        );
    }

    fn scene_task(cell: HexCell, linked_from: Vec<HexCell>) -> SceneTask {
        SceneTask {
            cell,
            title: format!("{cell:?}"),
            objective: String::new(),
            status: Status::Idle,
            detail: None,
            linked_from,
        }
    }

    fn territory(anchor: HexCell, tasks: Vec<SceneTask>) -> SceneTerritory {
        SceneTerritory {
            name: format!("{anchor:?}"),
            anchor,
            workspace: "/fixture".into(),
            tasks,
        }
    }

    fn title_at(world: &World, cell: HexCell) -> Option<&str> {
        let index = world.tiles.get(&cell)?.task?;
        Some(&world.tasks[index].title)
    }

    #[test]
    fn a_task_can_move_only_to_a_free_hex_of_its_own_territory() {
        let mut world = World::from_territories(vec![
            territory(
                (0, 0),
                vec![
                    scene_task((-1, 0), Vec::new()),
                    scene_task((0, 1), Vec::new()),
                ],
            ),
            territory((2, -1), vec![scene_task((3, -1), Vec::new())]),
        ])
        .expect("two territories");
        let from = (-1, 0);
        for (to, allowed) in [
            ((-1, 1), true),
            ((0, 0), true),
            ((0, -1), true),
            ((1, -1), false),
            ((1, 0), false),
            ((2, -2), false),
            ((2, -1), false),
            ((3, -1), false),
            ((0, 1), false),
            ((-2, 0), false),
            ((1_000_001, 0), false),
            (from, false),
        ] {
            assert_eq!(world.can_move_task(from, to), allowed, "{from:?} to {to:?}");
        }
        assert!(
            !world.can_move_task((0, 0), (-1, 1)),
            "the anchor holds no task"
        );
        assert!(
            !world.can_move_task((-1, 1), (0, -1)),
            "a reserve holds no task"
        );

        assert!(world.move_task(from, (0, 0)));
        assert!(
            !world.can_move_task((0, 1), (0, 0)),
            "a task holds the anchor"
        );
        assert!(!world.move_task((0, 0), (2, -1)), "the other anchor stays");
        assert_eq!(world.tiles[&(2, -1)].task, None);
        assert!(world.can_move_task((0, 0), (-1, 0)), "the anchor stays");
        assert!(world.can_move_task((0, 0), (1, 1)));
        assert!(!world.can_move_task((0, 0), (1, -1)));
    }

    #[test]
    fn a_moved_saved_task_keeps_its_links_and_frees_its_old_hex() {
        let linked = |id: &str, from: &[&str]| {
            let mut task = task(id, "p");
            task.linked_from = from.iter().map(|&from| from.to_owned()).collect();
            task
        };
        let placements = [
            placed(Target::Project { id: "p".into() }, (0, 0)),
            placed(Target::Task { id: "a".into() }, (1, 0)),
            placed(Target::Task { id: "b".into() }, (0, 1)),
            placed(Target::Task { id: "z".into() }, (0, 0)),
        ];
        let mut world = World::saved(
            vec![project("p")],
            vec![linked("a", &["z"]), linked("b", &["a"]), linked("z", &[])],
            &placements,
        );
        let links = |world: &World| world.links.iter().copied().collect::<HashSet<_>>();
        assert_eq!(
            links(&world),
            HashSet::from([((0, 0), (1, 0)), ((1, 0), (0, 1))])
        );
        assert!(world.reserves.contains_key(&(2, 0)));

        assert!(world.move_task((1, 0), (-1, 1)));
        assert_eq!(title_at(&world, (-1, 1)), Some("a"));
        assert!(!world.tiles.contains_key(&(1, 0)), "the old hex is free");
        assert_eq!(
            links(&world),
            HashSet::from([((0, 0), (-1, 1)), ((-1, 1), (0, 1))])
        );
        assert!(
            !world.reserves.contains_key(&(2, 0)),
            "the old edge is open"
        );
        assert!(world.reserves.contains_key(&(1, 0)));
        assert!(world.reserves.contains_key(&(-2, 1)));
        assert_eq!(ids(&world), ["a", "b", "z"], "the order stays");

        assert!(world.move_task((0, 0), (1, -1)));
        let anchor = world.tiles[&(0, 0)];
        assert_eq!((anchor.project, anchor.task), (0, None), "a plain anchor");
        assert_eq!(title_at(&world, (1, -1)), Some("z"));
        assert_eq!(
            links(&world),
            HashSet::from([((1, -1), (-1, 1)), ((-1, 1), (0, 1))])
        );

        let before = links(&world);
        assert!(!world.move_task((-1, 1), (0, 1)), "a task holds the hex");
        assert!(!world.move_task((0, 0), (2, 2)), "the anchor holds no task");
        assert_eq!(title_at(&world, (-1, 1)), Some("a"));
        assert_eq!(title_at(&world, (0, 1)), Some("b"));
        assert_eq!(links(&world), before);
    }

    #[test]
    fn a_moved_scene_task_takes_its_cell_links_along() {
        let mut world = World::from_territories(vec![territory(
            (0, 0),
            vec![
                scene_task((0, 0), Vec::new()),
                scene_task((1, 0), vec![(0, 0)]),
                scene_task((0, 1), vec![(1, 0)]),
            ],
        )])
        .expect("linked scene");
        assert!(world.move_task((1, 0), (-1, 1)));
        assert!(world.move_task((0, 0), (1, -1)));
        let links: HashSet<_> = world.links.iter().copied().collect();
        assert_eq!(
            links,
            HashSet::from([((1, -1), (-1, 1)), ((-1, 1), (0, 1))])
        );
        assert_eq!(title_at(&world, (-1, 1)), Some("(1, 0)"));
        assert_eq!(world.tiles[&(0, 0)].task, None);
    }
}
