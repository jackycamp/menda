//! Derived neighboring-cell claims. Persistent task and project coordinates remain authoritative.
use super::{
    hex::{self, Bounds, Cell},
    scene::Scene,
};
use std::collections::BTreeSet;
#[derive(Clone, Copy, Debug)]
pub(super) struct Run {
    pub start: Cell,
    pub end: Cell,
}
impl Run {
    pub fn contains(self, cell: Cell) -> bool {
        let dq = self.end.q - self.start.q;
        let dr = self.end.r - self.start.r;
        let q = cell.q - self.start.q;
        let r = cell.r - self.start.r;
        let within = |value: i32, end: i32| value >= 0.min(end) && value <= 0.max(end);
        within(q, dq)
            && within(r, dr)
            && if dq == 0 {
                q == 0
            } else if dr == 0 {
                r == 0
            } else {
                q == -r
            }
    }
}
/// Each destination has a shortest deterministic path independent of all other claims.
pub(super) fn connector(seed: Cell, target: Cell) -> Vec<Run> {
    let dq = target.q - seed.q;
    let dr = target.r - seed.r;
    let mut pivot = seed;
    if dq.signum() != dr.signum() && dq != 0 && dr != 0 {
        let diagonal = dq.abs().min(dr.abs());
        pivot.q += dq.signum() * diagonal;
        pivot.r += dr.signum() * diagonal;
    } else {
        pivot.q = target.q;
    }
    let mut runs = Vec::new();
    if seed != pivot {
        runs.push(Run {
            start: seed,
            end: pivot,
        });
    }
    if pivot != target {
        runs.push(Run {
            start: pivot,
            end: target,
        });
    }
    runs
}
#[derive(Debug)]
pub(super) struct Project {
    pub id: String,
    pub name: String,
    pub seed: Cell,
    pub cells: BTreeSet<Cell>,
    pub runs: Vec<Run>,
    pub bounds: Bounds,
}
impl Project {
    fn owns(&self, cell: Cell) -> bool {
        let b = cell.bounds();
        if b.right < self.bounds.left
            || b.left > self.bounds.right
            || b.bottom < self.bounds.top
            || b.top > self.bounds.bottom
        {
            return false;
        }
        self.cells.contains(&cell) || self.runs.iter().any(|run| run.contains(cell))
    }
}
#[derive(Debug)]
struct Anchor {
    id: String,
    x: f64,
    y: f64,
}
#[derive(Debug)]
struct Footprint {
    id: String,
    project: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}
#[derive(Debug)]
pub(super) struct Territories {
    pub projects: Vec<Project>,
    anchors: Vec<Anchor>,
    footprints: Vec<Footprint>,
}
impl Territories {
    pub fn new(scene: &Scene) -> Self {
        let mut projects: Vec<_> = scene
            .islands
            .iter()
            .map(|p| {
                let seed = Cell::at(p.x + 110.0, p.y + 40.0);
                Project {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    seed,
                    cells: BTreeSet::from([seed]),
                    runs: vec![],
                    bounds: seed.bounds(),
                }
            })
            .collect();
        let indices: std::collections::HashMap<_, _> = scene
            .islands
            .iter()
            .enumerate()
            .map(|(i, p)| (p.id.as_str(), i))
            .collect();
        for tile in &scene.tiles {
            if let Some(&index) = indices.get(tile.project.as_str()) {
                let b = Bounds {
                    left: tile.x - tile.width / 2.0 - 16.0,
                    top: tile.y - tile.height / 2.0 - 16.0,
                    right: tile.x + tile.width / 2.0 + 16.0,
                    bottom: tile.y + tile.height / 2.0 + 16.0,
                };
                projects[index].cells.extend(hex::intersecting(b));
            }
        }
        for project in &mut projects {
            for &cell in &project.cells {
                project.bounds.include(cell.bounds());
                project.runs.extend(connector(project.seed, cell));
            }
            for run in &project.runs {
                project.bounds.include(run.start.bounds());
                project.bounds.include(run.end.bounds());
            }
        }
        Self {
            projects,
            anchors: scene
                .islands
                .iter()
                .map(|p| Anchor {
                    id: p.id.clone(),
                    x: p.x,
                    y: p.y,
                })
                .collect(),
            footprints: scene
                .tiles
                .iter()
                .map(|t| Footprint {
                    id: t.key.clone(),
                    project: t.project.clone(),
                    x: t.x,
                    y: t.y,
                    width: t.width,
                    height: t.height,
                })
                .collect(),
        }
    }
    pub fn matches(&self, scene: &Scene) -> bool {
        self.anchors.len() == scene.islands.len()
            && self.footprints.len() == scene.tiles.len()
            && self
                .anchors
                .iter()
                .zip(&scene.islands)
                .all(|(a, b)| a.id == b.id && a.x == b.x && a.y == b.y)
            && self.footprints.iter().zip(&scene.tiles).all(|(a, b)| {
                a.id == b.key
                    && a.project == b.project
                    && a.x == b.x
                    && a.y == b.y
                    && a.width == b.width
                    && a.height == b.height
            })
    }
    pub fn owners(&self, cell: Cell) -> Vec<usize> {
        self.projects
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.owns(cell).then_some(i))
            .collect()
    }
    pub fn apply_bounds(&self, scene: &mut Scene) {
        for (island, project) in scene.islands.iter_mut().zip(&self.projects) {
            island.left = project.bounds.left - island.x;
            island.top = project.bounds.top - island.y;
            island.width = project.bounds.right - project.bounds.left;
            island.height = project.bounds.bottom - project.bounds.top;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        core::layout::{Placement, Target},
        model::{Draft, Task},
        tui::source::TaskCache,
    };
    fn requested(project: &Project) -> BTreeSet<Cell> {
        let mut cells = project.cells.clone();
        for run in &project.runs {
            let dq = run.end.q - run.start.q;
            let dr = run.end.r - run.start.r;
            let length = dq.abs().max(dr.abs());
            assert!(
                length < 100,
                "test-only expansion is for short fixture paths"
            );
            for i in 0..=length {
                cells.insert(Cell {
                    q: run.start.q + dq.signum() * i,
                    r: run.start.r + dr.signum() * i,
                });
            }
        }
        cells
    }
    #[test]
    fn neighboring_task_adds_connected_cells_without_rerouting_or_repacking() {
        let mut source = TaskCache::demo();
        source.tasks.truncate(1);
        let before = Territories::new(&Scene::new(&source));
        let old = requested(&before.projects[0]);
        let mut task = Task::todo(Draft {
            repo: source.tasks[0].draft.repo.clone(),
            title: "Neighbor".into(),
            objective: "Claim a neighboring cell".into(),
            acceptance: String::new(),
        });
        task.demo_id = "neighbor".into();
        source.tasks.push(task);
        source.placements.push(Placement {
            target: Target::Task {
                id: "neighbor".into(),
            },
            x: 384,
            y: 222,
            revision: 1,
            hex: None,
        });
        let positions = source.placements.clone();
        let scene = Scene::new(&source);
        let after = Territories::new(&scene);
        let cells = requested(&after.projects[0]);
        assert!(old.is_subset(&cells));
        assert!(cells.contains(&Cell { q: 1, r: 0 }));
        assert_eq!(source.placements, positions);
        let mut reached = BTreeSet::from([after.projects[0].seed]);
        let mut pending = vec![after.projects[0].seed];
        while let Some(cell) = pending.pop() {
            for side in 0..6 {
                let n = cell.neighbor(side);
                if cells.contains(&n) && reached.insert(n) {
                    pending.push(n);
                }
            }
        }
        assert_eq!(reached, cells, "every claim connects to the fixed seed");
        for tile in &scene.tiles {
            let bounds = Bounds {
                left: tile.x - tile.width / 2.0 - 16.0,
                top: tile.y - tile.height / 2.0 - 16.0,
                right: tile.x + tile.width / 2.0 + 16.0,
                bottom: tile.y + tile.height / 2.0 + 16.0,
            };
            assert!(
                hex::intersecting(bounds)
                    .iter()
                    .all(|&cell| after.owners(cell) == [0])
            );
        }
    }
    #[test]
    fn distant_negative_positions_use_compact_runs_and_preserve_coordinates() {
        let mut source = TaskCache::demo();
        source.tasks.truncate(1);
        source.placements.push(Placement {
            target: Target::Task {
                id: source.tasks[0].key().into(),
            },
            x: -1_000_000,
            y: 1_000_000,
            revision: 2,
            hex: None,
        });
        let scene = Scene::new(&source);
        let territory = Territories::new(&scene);
        let project = &territory.projects[0];
        assert!(
            project.cells.len() < 12 && project.runs.len() < 24,
            "no expanded long path or area-sized allocation"
        );
        assert!(project.runs.iter().any(|run| {
            (run.end.q - run.start.q)
                .abs()
                .max((run.end.r - run.start.r).abs())
                > 1000
        }));
        let tile = &scene.tiles[0];
        assert_eq!((tile.x, tile.y), (-1_000_000.0, 1_000_000.0));
        assert_eq!(territory.owners(Cell::at(tile.x, tile.y)), vec![0]);
        assert_eq!(territory.owners(project.seed), vec![0]);
        for run in &project.runs {
            let dq = run.end.q - run.start.q;
            let dr = run.end.r - run.start.r;
            let steps = dq.abs().max(dr.abs()) / 2;
            let midpoint = Cell {
                q: run.start.q + dq.signum() * steps,
                r: run.start.r + dr.signum() * steps,
            };
            assert!(run.contains(midpoint));
            assert_eq!(territory.owners(midpoint), vec![0]);
        }
    }
    #[test]
    fn large_fixtures_have_no_contested_claims() {
        let source = TaskCache::demo_large();
        let territory = Territories::new(&Scene::new(&source));
        assert_eq!(territory.projects.len(), 24);
        for project in &territory.projects {
            for cell in requested(project) {
                assert_eq!(
                    territory.owners(cell).len(),
                    1,
                    "fixture cell {cell:?} must have one owner"
                );
            }
        }
    }
    #[test]
    fn connector_axis_preference_is_shortest_and_independent() {
        let seed = Cell { q: 5, r: -4 };
        for dq in -5_i32..=5 {
            for dr in -5_i32..=5 {
                let end = Cell {
                    q: seed.q + dq,
                    r: seed.r + dr,
                };
                let runs = connector(seed, end);
                assert!(runs.len() <= 2);
                let length: i32 = runs
                    .iter()
                    .map(|run| {
                        (run.end.q - run.start.q)
                            .abs()
                            .max((run.end.r - run.start.r).abs())
                    })
                    .sum();
                assert_eq!(length, dq.abs().max(dr.abs()).max((dq + dr).abs()));
                assert_eq!(
                    connector(seed, end)
                        .iter()
                        .map(|r| (r.start, r.end))
                        .collect::<Vec<_>>(),
                    runs.iter().map(|r| (r.start, r.end)).collect::<Vec<_>>()
                );
            }
        }
    }
}
