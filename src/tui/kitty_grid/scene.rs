//! Data and geometry shared by the saved and demonstration Kitty maps.
use super::focus::Task;
use crate::core::layout::HexCell;
use crate::tui::source::TaskCache;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
};

pub(super) type Cell = HexCell;

pub(super) fn world((q, r): Cell) -> [f64; 2] {
    [
        1.5 * f64::from(q),
        f64::from(2 * r + q) * 3.0_f64.sqrt() / 2.0,
    ]
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Project {
    pub id: String,
    pub name: String,
    pub title: String,
    pub cells: Vec<Cell>,
    pub anchor: Cell,
    pub tasks: Vec<Tile>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Tile {
    pub id: String,
    pub title: String,
    pub caption: String,
    pub summary: String,
    pub status_text: &'static str,
    pub status: TaskState,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Scene {
    pub projects: Vec<Project>,
    pub demo: bool,
    occupied: HashMap<Cell, (usize, Option<usize>)>,
}

static DEMO: LazyLock<Arc<Scene>> = LazyLock::new(|| {
    Arc::new(Scene::new(
        TERRITORIES
            .iter()
            .map(|t| Project {
                id: t.name.into(),
                name: t.name.into(),
                title: t.name.into(),
                cells: t.cells.into(),
                anchor: t.cells[0],
                tasks: t
                    .cells
                    .iter()
                    .zip(t.titles)
                    .map(|(&cell, &title)| Tile {
                        id: String::new(),
                        title: title.into(),
                        caption: title.into(),
                        summary: String::new(),
                        status_text: task_state(cell).label(),
                        status: task_state(cell),
                    })
                    .collect(),
            })
            .collect(),
        true,
    ))
});

impl Scene {
    fn new(projects: Vec<Project>, demo: bool) -> Self {
        let occupied = projects
            .iter()
            .enumerate()
            .flat_map(|(project, p)| {
                p.cells.iter().enumerate().map(move |(ordinal, &cell)| {
                    (
                        cell,
                        (project, (ordinal < p.tasks.len()).then_some(ordinal)),
                    )
                })
            })
            .collect();
        Self {
            projects,
            demo,
            occupied,
        }
    }

    pub fn demo() -> Arc<Self> {
        Arc::clone(&DEMO)
    }

    pub fn saved(source: &TaskCache) -> Self {
        use crate::model::Status;
        let positions: HashMap<_, _> = source
            .placements
            .iter()
            .filter_map(|p| p.hex.map(|hex| ((p.target.kind(), p.target.id()), hex)))
            .collect();
        let mut projects = Vec::new();
        let mut records = source
            .tasks
            .iter()
            .filter_map(|tile| tile.record.as_ref().map(|record| (record, tile)))
            .collect::<Vec<_>>();
        records.sort_by_key(|(r, _)| (r.created_at, &r.id));
        for p in &source.projects {
            let Some(&anchor) = positions.get(&("project", p.id.as_str())) else {
                continue;
            };
            let mut project = Project {
                id: p.id.clone(),
                name: caption(&p.name, "PROJECT"),
                title: p.name.split_whitespace().collect::<Vec<_>>().join(" "),
                anchor,
                cells: vec![],
                tasks: vec![],
            };
            for (r, tile) in records
                .iter()
                .copied()
                .filter(|(r, _)| r.project_id == p.id)
            {
                let Some(&cell) = positions.get(&("task", r.id.as_str())) else {
                    continue;
                };
                let status = match tile.status {
                    Status::Queued | Status::Running | Status::Cancelling => TaskState::Running,
                    Status::Blocked | Status::NeedsReview => TaskState::Blocked,
                    Status::Paused => TaskState::Paused,
                    _ => TaskState::NotStarted,
                };
                project.cells.push(cell);
                project.tasks.push(Tile {
                    id: r.id.clone(),
                    title: r.title.split_whitespace().collect::<Vec<_>>().join(" "),
                    caption: caption(&r.title, "TASK"),
                    summary: r.objective.clone(),
                    status,
                    status_text: if tile.status == Status::Todo {
                        "Not started"
                    } else {
                        tile.status.label()
                    },
                });
            }
            if !project.cells.contains(&anchor) {
                project.cells.push(anchor);
            }
            projects.push(project);
        }
        Self::new(projects, false)
    }
    pub fn owner(&self, cell: Cell) -> Option<usize> {
        self.occupied.get(&cell).map(|&(project, _)| project)
    }
    pub fn task_at(&self, cell: Cell) -> Option<Task> {
        let &(project, ordinal) = self.occupied.get(&cell)?;
        Some(Task {
            project,
            ordinal: ordinal?,
        })
    }
    pub fn tile(&self, task: Task) -> &Tile {
        &self.projects[task.project].tasks[task.ordinal]
    }
    pub fn state(&self, cell: Cell) -> TaskState {
        self.task_at(cell)
            .map_or(TaskState::NotStarted, |task| self.tile(task).status)
    }
    pub fn running(&self) -> Vec<Cell> {
        if self.demo {
            return running_tasks().collect();
        }
        self.projects
            .iter()
            .flat_map(|p| p.cells.iter().copied().zip(&p.tasks))
            .filter_map(|(cell, tile)| (tile.status == TaskState::Running).then_some(cell))
            .collect()
    }
    pub fn tasks(&self) -> impl Iterator<Item = Task> + '_ {
        self.projects.iter().enumerate().flat_map(|(project, p)| {
            (0..p.tasks.len()).map(move |ordinal| Task { project, ordinal })
        })
    }
}

impl Project {
    pub fn status(&self) -> TaskState {
        self.tasks
            .iter()
            .map(|tile| tile.status)
            .max()
            .unwrap_or(TaskState::NotStarted)
    }
}

fn caption(text: &str, fallback: &str) -> String {
    let value: String = text
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' {
                ch.to_ascii_uppercase()
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(12)
        .collect();
    if value.is_empty() {
        fallback.to_owned()
    } else {
        value
    }
}

pub(super) struct Territory {
    pub name: &'static str,
    pub cells: &'static [(i32, i32)],
    pub titles: &'static [&'static str],
}

/// Every occupied hex has one task. Most have not started yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum TaskState {
    NotStarted,
    Paused,
    Running,
    Blocked,
}

impl TaskState {
    fn label(self) -> &'static str {
        match self {
            Self::NotStarted => "Not started",
            Self::Paused => "Paused",
            Self::Running => "Running",
            Self::Blocked => "Blocked",
        }
    }
}

pub(super) const BRANCH_TASK: (i32, i32) = (0, 0);

const TASK_STATES: [((i32, i32), TaskState); 6] = [
    ((0, 0), TaskState::Running),
    ((1, 0), TaskState::Running),
    ((6, 0), TaskState::Running),
    ((7, 0), TaskState::Blocked),
    ((8, -1), TaskState::Paused),
    ((-18, 8), TaskState::Paused),
];

pub(super) fn task_state(cell: (i32, i32)) -> TaskState {
    TASK_STATES
        .iter()
        .find_map(|&(at, state)| (at == cell).then_some(state))
        .unwrap_or(TaskState::NotStarted)
}

pub(super) fn running_tasks() -> impl Iterator<Item = (i32, i32)> {
    TASK_STATES
        .into_iter()
        .filter_map(|(cell, state)| (state == TaskState::Running).then_some(cell))
}

pub(super) const COUNT: usize = 20;
pub(super) const TERRITORIES: [Territory; COUNT] = [
    Territory {
        name: "Atlas",
        cells: &[(0, 0), (1, 0), (2, -1)],
        titles: &["PLAN ROUTE", "BUILD INDEX", "CHECK MAP"],
    },
    Territory {
        name: "Cairn",
        cells: &[(-6, 0), (-5, -1)],
        titles: &["MARK TRAIL", "STACK STONE"],
    },
    Territory {
        name: "Delta",
        cells: &[(6, 0), (7, 0), (7, -1), (8, -1)],
        titles: &["TRACE FLOW", "CLEAR LOCK", "MAP BANK", "CHECK GAUGE"],
    },
    Territory {
        name: "Tern",
        cells: &[(-14, 13), (-13, 13), (-12, 12), (-12, 13), (-11, 12)],
        titles: &[
            "TAG NEST",
            "COUNT BIRDS",
            "WATCH TIDE",
            "LOG FLIGHT",
            "MARK SHOAL",
        ],
    },
    Territory {
        name: "Vale",
        cells: &[
            (12, -13),
            (13, -14),
            (13, -13),
            (14, -14),
            (14, -13),
            (15, -14),
        ],
        titles: &[
            "WALK SLOPE",
            "MARK FORD",
            "TEST SOIL",
            "TRACE PATH",
            "LOG SPRING",
            "MAP RIDGE",
        ],
    },
    Territory {
        name: "Bay",
        cells: &[(-18, 8)],
        titles: &["CAST LINE"],
    },
    Territory {
        name: "Grove",
        cells: &[(3, -8), (4, -9)],
        titles: &["TAG OAK", "COUNT RINGS"],
    },
    Territory {
        name: "Dune",
        cells: &[(-20, 0), (-20, 1), (-19, 0)],
        titles: &["SIFT SAND", "MARK CREST", "TRACK WIND"],
    },
    Territory {
        name: "Flint",
        cells: &[(16, -1), (16, 0), (17, -1), (17, 0)],
        titles: &["CUT SPARK", "TEST EDGE", "SORT ROCK", "FIND VEIN"],
    },
    Territory {
        name: "Reed",
        cells: &[(-35, 8), (-35, 9), (-34, 8), (-34, 9), (-33, 8)],
        titles: &[
            "COUNT STEMS",
            "TRIM REED",
            "MARK POOL",
            "TEST MUD",
            "LOG HERON",
        ],
    },
    Territory {
        name: "Moss",
        cells: &[(29, -7), (29, -6), (29, -5), (30, -8), (30, -7), (30, -6)],
        titles: &[
            "TAG PATCH",
            "MIST BED",
            "TEST PH",
            "LOG SPORES",
            "SHADE ROCK",
            "MAP COVER",
        ],
    },
    Territory {
        name: "Lumen",
        cells: &[
            (30, -28),
            (30, -27),
            (30, -26),
            (31, -29),
            (31, -28),
            (31, -27),
            (31, -26),
        ],
        titles: &[
            "AIM BEAM",
            "CHECK LENS",
            "LOG LUX",
            "TUNE LAMP",
            "FLAG GLARE",
            "TEST POWER",
            "SEAL CASE",
        ],
    },
    Territory {
        name: "Quill",
        cells: &[
            (-34, 25),
            (-33, 24),
            (-33, 25),
            (-33, 26),
            (-32, 24),
            (-32, 25),
            (-31, 23),
            (-31, 24),
        ],
        titles: &[
            "TRIM NIB",
            "MIX INK",
            "SET LINES",
            "COPY NOTE",
            "DRY PAGE",
            "BIND FOLIO",
            "FILE DRAFT",
            "SEND COPY",
        ],
    },
    Territory {
        name: "Ember",
        cells: &[
            (-50, 25),
            (-50, 26),
            (-50, 27),
            (-49, 24),
            (-49, 25),
            (-49, 26),
            (-48, 23),
            (-48, 24),
            (-48, 25),
        ],
        titles: &[
            "BANK COALS",
            "STACK WOOD",
            "VENT STOVE",
            "TEST HEAT",
            "SIFT ASH",
            "LOG SMOKE",
            "TRIM WICK",
            "FIREFLY LOG",
            "SEAL FLUE",
        ],
    },
    Territory {
        name: "Fjord",
        cells: &[
            (46, -22),
            (46, -21),
            (47, -24),
            (47, -23),
            (47, -22),
            (47, -21),
            (48, -24),
            (48, -23),
            (48, -22),
            (48, -21),
        ],
        titles: &[
            "MARK INLET",
            "SCAN DEPTH",
            "CHECK BUOY",
            "SET ANCHOR",
            "LOG SWELL",
            "MAP REEF",
            "TRACE WAKE",
            "MEASURE ICE",
            "TAG SEAL",
            "PLOT BERTH",
        ],
    },
    Territory {
        name: "Stone",
        cells: &[
            (-46, 4),
            (-45, 2),
            (-45, 3),
            (-45, 4),
            (-44, 0),
            (-44, 1),
            (-44, 2),
            (-44, 3),
            (-44, 4),
            (-43, 2),
            (-43, 3),
        ],
        titles: &[
            "TEST HAUL",
            "MARK SCARP",
            "LOG FAULT",
            "SCAN SLAB",
            "SORT GRAVEL",
            "CHECK WEDGE",
            "TEST BEAM",
            "LABEL CORE",
            "MAP QUARRY",
            "SET BOLT",
            "COUNT LOAD",
        ],
    },
    Territory {
        name: "Iris",
        cells: &[
            (42, -4),
            (42, -3),
            (42, -2),
            (43, -5),
            (43, -4),
            (43, -3),
            (43, -2),
            (43, -1),
            (44, -5),
            (44, -4),
            (44, -3),
            (44, -2),
        ],
        titles: &[
            "TUNE FOCUS",
            "WIPE GLASS",
            "SCAN COLOR",
            "SET SHUTTER",
            "CHECK GAIN",
            "ALIGN CELL",
            "TEST MOTOR",
            "MOUNT PRISM",
            "LOG FLARE",
            "TRACE RAY",
            "CAP LENS",
            "PACK FILM",
        ],
    },
    Territory {
        name: "Cloud",
        cells: &[
            (3, -22),
            (3, -21),
            (3, -20),
            (4, -22),
            (4, -21),
            (4, -20),
            (5, -23),
            (5, -22),
            (5, -21),
            (5, -20),
            (6, -23),
            (6, -22),
            (6, -21),
        ],
        titles: &[
            "READ GAUGE",
            "LOG DRIFT",
            "TRACK HAIL",
            "TEST RADIO",
            "MARK FRONT",
            "TRACE VAPOR",
            "PLOT STORM",
            "LIFT PROBE",
            "MAP SHADOW",
            "SCAN SKIES",
            "CHECK MAST",
            "LOG FOG",
            "SAVE MODEL",
        ],
    },
    Territory {
        name: "Sable",
        cells: &[
            (-2, 19),
            (-2, 20),
            (-2, 21),
            (-2, 22),
            (-1, 18),
            (-1, 19),
            (-1, 20),
            (-1, 21),
            (-1, 22),
            (0, 18),
            (0, 19),
            (0, 20),
            (0, 21),
            (1, 20),
        ],
        titles: &[
            "TRACK HARE",
            "TAG PRINT",
            "SET BLIND",
            "FIX TRAP",
            "LOG DUSK",
            "SNAP TRACK",
            "MAP BURROW",
            "TEST SAMPLE",
            "COLLECT FUR",
            "PACK KIT",
            "NAME TRACK",
            "FLAG DEN",
            "LOG DAWN",
            "MARK RUN",
        ],
    },
    Territory {
        name: "Aster",
        cells: &[
            (44, -41),
            (44, -40),
            (44, -39),
            (44, -38),
            (45, -42),
            (45, -41),
            (45, -40),
            (45, -39),
            (45, -38),
            (46, -42),
            (46, -41),
            (46, -40),
            (46, -39),
            (47, -43),
            (47, -42),
        ],
        titles: &[
            "COUNT PETALS",
            "SOW BED",
            "TRIM STEM",
            "LABEL SEED",
            "MAP PLOT",
            "TEST SHADE",
            "LOG BLOOM",
            "DRY POD",
            "SAVE SEED",
            "WATER BED",
            "CHECK ROOT",
            "PRESS LEAF",
            "MIX MULCH",
            "FLAG BUD",
            "WEIGH SEED",
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        core::layout::{Placement, Target},
        ipc::{Project as SavedProject, ResponseBody},
    };
    use serde_json::json;

    #[test]
    fn empty_territory_border_has_real_gaps_until_its_first_task() {
        use super::super::{detail::Mode, ink, island};

        let scene = |tasks| {
            Scene::new(
                vec![Project {
                    id: "noli".into(),
                    name: "NOLI".into(),
                    title: "Noli".into(),
                    cells: vec![(0, 0)],
                    anchor: (0, 0),
                    tasks,
                }],
                false,
            )
        };
        let empty = scene(vec![]);
        let one_task = scene(vec![Tile {
            id: "task".into(),
            title: "First task".into(),
            caption: "FIRST TASK".into(),
            summary: String::new(),
            status_text: "Not started",
            status: TaskState::NotStarted,
        }]);

        let origin = [-40, -40];
        let size = [80, 80];
        let period = [90, 52];
        let stroke = 1.35;
        let bounds = island::stroke_bounds(period, stroke, &[(0, 0)]);
        let raster = |scene: &Scene, mode| {
            let mut pixels = vec![0; size[0] * size[1]];
            island::replace(
                &mut pixels,
                size[0],
                size,
                origin,
                &[bounds],
                scene,
                island::Style {
                    period,
                    stroke,
                    mode,
                },
            );
            pixels
        };
        let alpha = |pixels: &[u8], x: i64, y: i64| {
            ink::alpha(pixels[(y - origin[1]) as usize * size[0] + (x - origin[0]) as usize])
        };
        for mode in [Mode::Overview, Mode::Detail] {
            let dashed = raster(&empty, mode);
            let solid = raster(&one_task, mode);
            assert_eq!(
                alpha(&dashed, 0, 26),
                0,
                "the border has a fully transparent gap"
            );
            assert!(alpha(&dashed, -8, 26) > 51 && alpha(&dashed, 7, 26) > 51);
            assert!(alpha(&solid, 0, 26) > 51 && alpha(&solid, 7, 26) > 51);
            assert_eq!(alpha(&dashed, 0, 0), 0, "no paint inside the reserved hex");
        }
        assert_eq!(empty.projects[0].anchor, one_task.projects[0].anchor);
    }

    #[test]
    fn saved_grid_uses_task_ids_and_positions_without_fictional_nodes_or_projects() {
        let project = SavedProject {
            id: "noli".into(),
            name: "Noli".into(),
            repo_path: "/test/noli".into(),
            created_at: 1,
            registration: None,
        };
        let todo = |id, title, status, timestamp| {
            serde_json::from_value(json!({
            "id": id,"project_id":"noli","title":title,"objective":"Read the code","acceptance":"",
            "status":status,"revision":1,"created_at":timestamp,"updated_at":timestamp
        })).unwrap()
        };
        let placement = |target, x, y| Placement {
            target,
            x,
            y,
            revision: 1,
            hex: Some((x, y)),
        };
        let pos = [
            placement(Target::Project { id: "noli".into() }, 7, 2),
            placement(Target::Task { id: "first".into() }, 7, 2),
            placement(
                Target::Task {
                    id: "second".into(),
                },
                8,
                2,
            ),
        ];
        let snapshot = |todos, placements| ResponseBody::Snapshot {
            projects: vec![project.clone()],
            todos,
            placements,
            cursor: crate::ipc::Cursor {
                database_id: "test".into(),
                sequence: 1,
            },
        };
        let mut source = TaskCache::default();
        source.apply(snapshot(
            vec![todo("first", "Inspect EPUB state", "todo", 1)],
            pos[..2].to_vec(),
        ));
        let first = Scene::saved(&source);
        assert!(!first.demo);
        assert_eq!(first.projects.len(), 1);
        assert_eq!(first.projects[0].name, "NOLI");
        let cell = first.projects[0].cells[0];
        assert_eq!(first.tile(first.task_at(cell).unwrap()).id, "first");
        source.apply(snapshot(
            vec![
                todo("first", "Inspect EPUB state", "todo", 1),
                todo("second", "Check EPUB index", "running", 2),
            ],
            pos.to_vec(),
        ));
        let later = Scene::saved(&source);
        assert_eq!(later.projects[0].cells[0], cell);
        assert_eq!(
            later.tile(later.task_at(cell).unwrap()).title,
            "Inspect EPUB state"
        );
        assert_ne!(later.projects[0].cells[1], cell);
        assert_eq!(later.running(), vec![later.projects[0].cells[1]]);

        use super::super::atlas::{Sheet, Texture};
        let atlas =
            Sheet::for_scene([320, 224], [40, 14], Arc::new(later)).expect("grown map atlas");
        let patch = atlas.pixels(Texture::Patch);
        assert!(
            patch.iter().any(|&pixel| pixel != 0),
            "grown territory has rasterized edges"
        );
    }
}
