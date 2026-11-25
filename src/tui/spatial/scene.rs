//! Stable project origins and project-local task positions from the daemon cache.
use super::super::source::TaskCache;
use crate::core::layout::{Placement, Target};
use crate::model::Task;

#[derive(Clone, Debug)]
pub(super) struct Island {
    pub id: String,
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}
#[derive(Clone, Debug)]
pub(super) struct Tile {
    pub key: String,
    pub project: String,
    pub index: usize,
    pub x: f64,
    pub y: f64,
}
#[derive(Debug, Default)]
pub(super) struct Scene {
    pub islands: Vec<Island>,
    pub tiles: Vec<Tile>,
}
impl Scene {
    pub fn new(source: &TaskCache) -> Self {
        let mut scene = Self::default();
        for project in &source.projects {
            if let Some(p) = source.placements.iter().find(|p| {
                p.target
                    == Target::Project {
                        id: project.id.clone(),
                    }
            }) {
                scene.islands.push(Island {
                    id: project.id.clone(),
                    name: project.name.clone(),
                    x: f64::from(p.x),
                    y: f64::from(p.y),
                    left: -50.0,
                    top: -40.0,
                    width: 340.0,
                    height: 180.0,
                });
            }
        }
        for (index, task) in source.tasks.iter().enumerate() {
            let (project, x, y) = if let Some(record) = &task.record {
                let target = Target::Task {
                    id: record.id.clone(),
                };
                let Some(p) = source.placements.iter().find(|p| p.target == target) else {
                    continue;
                };
                (record.project_id.clone(), f64::from(p.x), f64::from(p.y))
            } else {
                let project = format!("demo:{}", task.draft.repo);
                if !scene.islands.iter().any(|p| p.id == project) {
                    let n = scene.islands.len();
                    let saved = source.placements.iter().find(|p| {
                        p.target
                            == Target::Project {
                                id: project.clone(),
                            }
                    });
                    scene.islands.push(Island {
                        id: project.clone(),
                        name: task.draft.repo.rsplit('/').next().unwrap_or("Demo").into(),
                        x: saved
                            .map(|p| f64::from(p.x))
                            .unwrap_or((n % 3) as f64 * 520.0),
                        y: saved
                            .map(|p| f64::from(p.y))
                            .unwrap_or((n / 3) as f64 * 320.0),
                        left: -50.0,
                        top: -40.0,
                        width: 340.0,
                        height: 180.0,
                    });
                }
                let n = scene
                    .tiles
                    .iter()
                    .filter(|tile| tile.project == project)
                    .count();
                let saved = source.placements.iter().find(|p| {
                    p.target
                        == Target::Task {
                            id: task.key().into(),
                        }
                });
                (
                    project,
                    saved
                        .map(|p| f64::from(p.x))
                        .unwrap_or((n % 3) as f64 * 110.0),
                    saved
                        .map(|p| f64::from(p.y))
                        .unwrap_or((n / 3) as f64 * 80.0),
                )
            };
            let Some(island) = scene.islands.iter_mut().find(|p| p.id == project) else {
                continue;
            };
            scene.tiles.push(Tile {
                key: task.key().into(),
                project,
                index,
                x: island.x + x,
                y: island.y + y,
            });
        }
        scene.resize_islands();
        scene
    }
    fn resize_islands(&mut self) {
        for island in &mut self.islands {
            let (mut left, mut top, mut right, mut bottom) =
                (-50.0_f64, -40.0_f64, 290.0_f64, 140.0_f64);
            for tile in self.tiles.iter().filter(|tile| tile.project == island.id) {
                left = left.min(tile.x - island.x - 12.0);
                top = top.min(tile.y - island.y - 12.0);
                right = right.max(tile.x - island.x + 100.0);
                bottom = bottom.max(tile.y - island.y + 80.0);
            }
            island.left = left;
            island.top = top;
            island.width = right - left;
            island.height = bottom - top;
        }
    }
    pub fn placement(&mut self, p: &Placement) {
        match &p.target {
            Target::Project { id } => {
                if let Some(island) = self.islands.iter_mut().find(|p| &p.id == id) {
                    let dx = f64::from(p.x) - island.x;
                    let dy = f64::from(p.y) - island.y;
                    island.x += dx;
                    island.y += dy;
                    for tile in &mut self.tiles {
                        if &tile.project == id {
                            tile.x += dx;
                            tile.y += dy;
                        }
                    }
                }
            }
            Target::Task { id } => {
                if let Some(tile) = self.tiles.iter_mut().find(|p| &p.key == id)
                    && let Some(parent) =
                        self.islands.iter().find(|parent| parent.id == tile.project)
                {
                    tile.x = parent.x + f64::from(p.x);
                    tile.y = parent.y + f64::from(p.y);
                }
            }
        }
        self.resize_islands();
    }
    pub fn nearest_task(&self, x: f64, y: f64) -> Option<&Tile> {
        self.tiles
            .iter()
            .min_by(|a, b| distance(a.x, a.y, x, y).total_cmp(&distance(b.x, b.y, x, y)))
    }
    pub fn nearest_project(&self, x: f64, y: f64) -> Option<&Island> {
        self.islands.iter().min_by(|a, b| {
            distance(a.x + 100.0, a.y + 50.0, x, y).total_cmp(&distance(
                b.x + 100.0,
                b.y + 50.0,
                x,
                y,
            ))
        })
    }
}
fn distance(ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    (ax - bx).hypot((ay - by) * 0.5)
}
pub(super) fn task_graph(app: &super::super::App, task: &Task) -> super::super::task_graph::Graph {
    let id = task.record.as_ref().map(|r| r.id.as_str()).unwrap_or("");
    super::super::task_graph::Graph::recorded(
        task,
        app.executions.get(id).map(Vec::as_slice).unwrap_or(&[]),
        app.histories.get(id).map(Vec::as_slice).unwrap_or(&[]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn island_bounds_follow_negative_task_positions_without_moving_its_origin() {
        let mut scene = Scene::new(&TaskCache::demo());
        let tile = scene.tiles[0].clone();
        let origin = scene
            .islands
            .iter()
            .find(|p| p.id == tile.project)
            .expect("parent")
            .clone();
        scene.placement(&Placement {
            target: Target::Task {
                id: tile.key.clone(),
            },
            x: -220,
            y: -160,
            revision: 2,
        });
        let parent = scene
            .islands
            .iter()
            .find(|p| p.id == tile.project)
            .expect("parent");
        let moved = scene
            .tiles
            .iter()
            .find(|p| p.key == tile.key)
            .expect("tile");
        assert_eq!((parent.x, parent.y), (origin.x, origin.y));
        assert_eq!((moved.x, moved.y), (parent.x - 220.0, parent.y - 160.0));
        assert!(parent.left < -220.0 && parent.top < -160.0);
        assert!(parent.left + parent.width >= 290.0);
    }
}
