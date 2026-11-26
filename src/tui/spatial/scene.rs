//! Stable project origins and project-local task positions from the daemon cache.
use super::super::source::TaskCache;
use super::hex::Hex;
use crate::core::layout::{Placement, Target};
use crate::model::Task;
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub(super) struct Island {
    pub id: String,
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub left: f64,
    pub top: f64,
    pub hex: Hex,
    pub width: f64,
    pub height: f64,
}
impl Island {
    fn new(id: String, name: String, x: f64, y: f64) -> Self {
        Self {
            id,
            name,
            x,
            y,
            hex: Hex {
                x: x + 110.0,
                y: y + 40.0,
                radius: 256.0,
            },
            left: 0.0,
            top: 0.0,
            width: 0.0,
            height: 0.0,
        }
    }
}
#[derive(Clone, Debug)]
pub(super) struct Tile {
    pub key: String,
    pub project: String,
    pub index: usize,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
#[derive(Debug, Default)]
pub(super) struct Scene {
    pub islands: Vec<Island>,
    pub tiles: Vec<Tile>,
}
impl Scene {
    pub fn new(source: &TaskCache) -> Self {
        let mut scene = Self::default();
        let mut indices = HashMap::new();
        let mut counts = Vec::new();
        let project_positions: HashMap<_, _> = source
            .placements
            .iter()
            .filter(|p| matches!(p.target, Target::Project { .. }))
            .map(|p| (p.target.id(), p))
            .collect();
        let task_positions: HashMap<_, _> = source
            .placements
            .iter()
            .filter(|p| matches!(p.target, Target::Task { .. }))
            .map(|p| (p.target.id(), p))
            .collect();
        for project in &source.projects {
            if let Some(p) = project_positions.get(project.id.as_str()) {
                indices.insert(project.id.clone(), scene.islands.len());
                scene.islands.push(Island::new(
                    project.id.clone(),
                    project.name.clone(),
                    f64::from(p.x),
                    f64::from(p.y),
                ));
                counts.push(0);
            }
        }
        for (index, task) in source.tasks.iter().enumerate() {
            let project = task
                .record
                .as_ref()
                .map(|record| record.project_id.clone())
                .unwrap_or_else(|| format!("demo:{}", task.draft.repo));
            if !indices.contains_key(&project) && task.record.is_none() {
                let n = scene.islands.len();
                let position = project_positions.get(project.as_str());
                indices.insert(project.clone(), n);
                scene.islands.push(Island::new(
                    project.clone(),
                    task.draft.repo.rsplit('/').next().unwrap_or("Demo").into(),
                    position
                        .map(|p| f64::from(p.x))
                        .unwrap_or((n % 3) as f64 * 520.0),
                    position
                        .map(|p| f64::from(p.y))
                        .unwrap_or((n / 3) as f64 * 320.0),
                ));
                counts.push(0);
            }
            let Some(&parent) = indices.get(&project) else {
                continue;
            };
            let position = task_positions.get(task.key());
            if task.record.is_some() && position.is_none() {
                continue;
            }
            let n = counts[parent];
            counts[parent] += 1;
            let local_x = position
                .map(|p| f64::from(p.x))
                .unwrap_or((n % 3) as f64 * 110.0);
            let local_y = position
                .map(|p| f64::from(p.y))
                .unwrap_or((n / 3) as f64 * 80.0);
            let (width, height) = task.footprint();
            let island = &scene.islands[parent];
            scene.tiles.push(Tile {
                key: task.key().into(),
                project,
                index,
                x: island.x + local_x,
                y: island.y + local_y,
                width,
                height,
            });
        }
        scene.resize_islands();
        scene
    }
    fn resize_islands(&mut self) {
        let indices: HashMap<_, _> = self
            .islands
            .iter()
            .enumerate()
            .map(|(i, p)| (p.id.as_str(), i))
            .collect();
        let mut bounds: Vec<_> = self
            .islands
            .iter()
            .map(|p| (p.x - 58.0, p.y - 40.0, p.x + 58.0, p.y + 40.0))
            .collect();
        for tile in &self.tiles {
            if let Some(&index) = indices.get(tile.project.as_str()) {
                let b = &mut bounds[index];
                b.0 = b.0.min(tile.x - tile.width / 2.0 - 16.0);
                b.1 = b.1.min(tile.y - tile.height / 2.0 - 16.0);
                b.2 = b.2.max(tile.x + tile.width / 2.0 + 16.0);
                b.3 = b.3.max(tile.y + tile.height / 2.0 + 16.0);
            }
        }
        for (island, bounds) in self.islands.iter_mut().zip(bounds) {
            island.hex = Hex::enclosing((island.x + 110.0, island.y + 40.0), bounds);
            island.left = island.hex.x - island.hex.radius - island.x;
            island.top = island.hex.y - island.hex.half_height() - island.y;
            island.width = 2.0 * island.hex.radius;
            island.height = 2.0 * island.hex.half_height();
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

#[cfg(test)]
mod hex_tests {
    use super::*;
    #[test]
    fn growing_project_contains_full_task_cards_without_moving_its_saved_origin() {
        let source = TaskCache::demo();
        let mut scene = Scene::new(&source);
        let first = scene.tiles[0].clone();
        let parent = scene
            .islands
            .iter()
            .find(|p| p.id == first.project)
            .expect("project")
            .clone();
        scene.placement(&Placement {
            target: Target::Task {
                id: first.key.clone(),
            },
            x: -1_000_000,
            y: 1_000_000,
            revision: 2,
        });
        let grown = scene
            .islands
            .iter()
            .find(|p| p.id == first.project)
            .expect("grown project");
        assert_eq!((grown.x, grown.y), (parent.x, parent.y));
        assert_eq!((grown.hex.x, grown.hex.y), (parent.hex.x, parent.hex.y));
        assert!(grown.hex.radius > parent.hex.radius);
        for tile in scene
            .tiles
            .iter()
            .filter(|tile| tile.project == first.project)
        {
            for dx in [-42.0, 42.0] {
                for dy in [-24.0, 24.0] {
                    assert!(
                        grown.hex.contains(tile.x + dx, tile.y + dy),
                        "complete card corner inside project hex"
                    );
                }
            }
        }
    }
}
