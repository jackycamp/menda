//! Fixed, fictional project territories for the direct Kitty demo.

pub(super) struct Territory {
    pub name: &'static str,
    pub cells: &'static [(i32, i32)],
}

/// Every occupied hex has one task. Most have not started yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum TaskState {
    NotStarted,
    Paused,
    Running,
    Blocked,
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

impl Territory {
    pub fn status(&self) -> TaskState {
        // The enum order gives blocked tasks precedence over running tasks.
        self.cells
            .iter()
            .copied()
            .map(task_state)
            .max()
            .unwrap_or(TaskState::NotStarted)
    }
}

pub(super) const COUNT: usize = 20;
pub(super) const TERRITORIES: [Territory; COUNT] = [
    Territory {
        name: "Atlas",
        cells: &[(0, 0), (1, 0), (2, -1)],
    },
    Territory {
        name: "Cairn",
        cells: &[(-6, 0), (-5, -1)],
    },
    Territory {
        name: "Delta",
        cells: &[(6, 0), (7, 0), (7, -1), (8, -1)],
    },
    Territory {
        name: "Tern",
        cells: &[(-14, 13), (-13, 13), (-12, 12), (-12, 13), (-11, 12)],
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
    },
    Territory {
        name: "Bay",
        cells: &[(-18, 8)],
    },
    Territory {
        name: "Grove",
        cells: &[(3, -8), (4, -9)],
    },
    Territory {
        name: "Dune",
        cells: &[(-20, 0), (-20, 1), (-19, 0)],
    },
    Territory {
        name: "Flint",
        cells: &[(16, -1), (16, 0), (17, -1), (17, 0)],
    },
    Territory {
        name: "Reed",
        cells: &[(-35, 8), (-35, 9), (-34, 8), (-34, 9), (-33, 8)],
    },
    Territory {
        name: "Moss",
        cells: &[(29, -7), (29, -6), (29, -5), (30, -8), (30, -7), (30, -6)],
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
    },
];
