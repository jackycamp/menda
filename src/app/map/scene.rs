//! Desktop scene data from a local service snapshot or caller-supplied territories.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{Result, ensure};

use crate::core::layout::{HexCell, Placement, in_bounds, neighbors, reserve_owner};
use crate::ipc::{Project, Task};

use crate::app::task_feed::Activity;

/// The status shown on a map task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Status {
    /// Ready to start.
    Idle,
    /// Waiting to start.
    Queued,
    /// Work is in progress.
    Running,
    /// The lead reported an outcome without closing the task.
    Updated,
    /// Needs user input.
    Waiting,
    /// Cannot proceed.
    Blocked,
    /// The last run failed.
    Failed,
    /// Work is complete.
    Completed,
    /// Work is stopping.
    Cancelling,
    /// Work stopped before completion.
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
    /// The tasks to place in this territory.
    pub tasks: Vec<SceneTask>,
}

/// A task to place in a caller-supplied territory.
#[derive(Debug)]
pub struct SceneTask {
    /// The task hex in axial coordinates.
    pub cell: HexCell,
    /// The task label.
    pub title: String,
    /// The task objective shown in the details.
    pub objective: String,
    /// The current visual status.
    pub status: Status,
    /// An optional explanation of the status.
    pub detail: Option<String>,
}

pub(crate) struct World {
    pub(crate) projects: Vec<Territory>,
    pub(crate) tasks: Vec<MapTask>,
    pub(crate) tiles: HashMap<HexCell, Tile>,
    pub(crate) reserves: HashMap<HexCell, usize>,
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
                world.add_task(
                    task.cell,
                    MapTask {
                        id: None,
                        project,
                        title: task.title,
                        objective: task.objective,
                        workspace: territory.workspace.clone(),
                        activity: Activity::new(task.status, task.detail),
                    },
                );
            }
        }
        world.refresh_reserves();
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
        world
    }

    pub(crate) fn insert_saved(&mut self, project: Project, task: Option<Task>, cell: HexCell) {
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
                MapTask::saved(task, index, PathBuf::from(project.repo_path)),
            );
        } else {
            self.add_project(Some(project.id), project.name, cell);
        }
        self.refresh_reserves();
    }

    /// Remove missing tasks, remap the remaining tile indices, and restore empty anchors.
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
