//! Crosshair hit testing and non-modal focus for the direct Kitty demo.
use super::atlas::{Camera, Frame};
use super::display::{Viewport, transmit};
use super::ink::Palette;
use super::scene::TERRITORIES;
use super::sprite::{self, Sprite};
use std::io::{self, Write};

pub(super) const MARKS: u32 = 370301;
const SIDE: [usize; 2] = [5, 7];

#[derive(Clone, Copy)]
pub(super) enum Action {
    Enter(Camera),
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Task {
    pub project: usize,
    pub ordinal: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Focus {
    #[default]
    None,
    Project(usize),
    Task(Task),
}

impl Focus {
    fn project(self) -> Option<usize> {
        match self {
            Self::None => None,
            Self::Project(project) | Self::Task(Task { project, .. }) => Some(project),
        }
    }

    pub fn enter(self, hit: Option<Task>) -> Self {
        let Some(task) = hit else {
            return self;
        };
        if self.project() == Some(task.project) {
            Self::Task(task)
        } else {
            Self::Project(task.project)
        }
    }

    pub fn back(self) -> Self {
        match self {
            Self::Task(task) => Self::Project(task.project),
            Self::Project(_) | Self::None => Self::None,
        }
    }

    pub fn project_dim(self, project: usize) -> bool {
        self.project().is_some_and(|focused| focused != project)
    }

    pub fn task_dim(self, task: Task) -> bool {
        self.project_dim(task.project) || matches!(self, Self::Task(focused) if focused != task)
    }

    pub fn cell_dim(self, cell: (i32, i32)) -> bool {
        self != Self::None && found(cell).is_some_and(|task| self.task_dim(task))
    }

    pub fn breadcrumb(self) -> Option<String> {
        let project = &TERRITORIES[self.project()?];
        Some(match self {
            Self::Task(task) => format!("{} / {}", project.name, project.titles[task.ordinal]),
            _ => project.name.to_owned(),
        })
    }
}

fn found(cell: (i32, i32)) -> Option<Task> {
    TERRITORIES
        .iter()
        .enumerate()
        .find_map(|(project, territory)| {
            territory
                .cells
                .iter()
                .position(|&at| at == cell)
                .map(|ordinal| Task { project, ordinal })
        })
}

pub(super) fn hit(view: Viewport, frame: &Frame) -> Option<Task> {
    let origin = view.crosshair_origin();
    let cells = view.cells();
    let pixels = view.pixels();
    let center = origin.map(|p| f64::from(p) + 4.5);
    if (0..2).any(|i| center[i] >= f64::from(pixels[i])) {
        return None;
    }
    let [x, y] =
        [0, 1].map(|i| frame.world(i, center[i] * f64::from(cells[i]) / f64::from(pixels[i])));
    found(round_axial(x / 1.5, y / 3.0_f64.sqrt() - x / 3.0))
}

fn round_axial(q: f64, r: f64) -> (i32, i32) {
    let s = -q - r;
    let (mut q1, mut r1, s1) = (q.round(), r.round(), s.round());
    let [dq, dr, ds] = [(q1 - q).abs(), (r1 - r).abs(), (s1 - s).abs()];
    if dq > dr && dq > ds {
        q1 = -r1 - s1;
    } else if dr > ds {
        r1 = -q1 - s1;
    }
    (q1 as i32, r1 as i32)
}

pub(super) fn upload(out: &mut impl Write, color: [u8; 3]) -> io::Result<()> {
    let mut pixels = [0; 70];
    for y in 0..7 {
        if (1..=5).contains(&y) {
            pixels[y * 10 + 2] = if y == 1 || y == 5 { 100 } else { 202 };
        }
        for x in [6, 8] {
            pixels[y * 10 + x] = if y == 0 || y == 6 { 128 } else { 249 };
        }
    }
    transmit(out, MARKS, 10, 7, &pixels, Palette::Mono(color))
}

#[derive(Default)]
pub(super) struct Marks {
    active: Vec<usize>,
}

impl Marks {
    pub fn update(
        &mut self,
        out: &mut impl Write,
        view: Viewport,
        frame: &Frame,
        focus: Focus,
    ) -> io::Result<()> {
        let mut next = Vec::new();
        if let Some(project) = focus.project() {
            let offset: usize = TERRITORIES[..project].iter().map(|t| t.cells.len()).sum();
            let [w, h] = SIDE;
            // Leave more room for the same native mark when overview hexes shrink.
            let inset = if frame.detail() { 0.75 } else { 0.64 };
            for (ordinal, &(q, r)) in TERRITORIES[project].cells.iter().enumerate() {
                let world = [
                    1.5 * f64::from(q) + inset,
                    f64::from(2 * r + q) * 3.0_f64.sqrt() / 2.0 + 0.03,
                ];
                let center = view.screen(frame, world);
                let origin = [center[0] - (w / 2) as i64, center[1] - (h / 2) as i64];
                let selected = Focus::Task(Task { project, ordinal }) == focus;
                let src = [if selected { w } else { 0 }, 0, w, h];
                if let Some(pin) = Sprite::clip(view.pixels(), src, origin) {
                    let id = offset + ordinal + 1;
                    pin.put(out, view, MARKS, id, 0)?;
                    next.push(id);
                }
            }
        }
        for &old in &self.active {
            if next.binary_search(&old).is_err() {
                sprite::remove(out, MARKS, old)?;
            }
        }
        self.active = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_steps_through_projects_and_tasks_and_ignores_empty_cells() {
        let a = Task {
            project: 0,
            ordinal: 0,
        };
        let b = Task {
            project: 0,
            ordinal: 1,
        };
        let other = Task {
            project: 1,
            ordinal: 1,
        };
        let atlas = Focus::None.enter(Some(a));
        assert_eq!(atlas, Focus::Project(0));
        let task = atlas.enter(Some(a));
        assert_eq!(task, Focus::Task(a));
        assert_eq!(task.enter(Some(a)), task);
        assert_eq!(task.enter(None), task);
        assert_eq!(task.enter(Some(b)), Focus::Task(b));
        assert_eq!(task.enter(Some(other)), Focus::Project(1));
        assert_eq!(task.back().back(), Focus::None);
    }

    #[test]
    fn lattice_rounding_uses_the_containing_cell_and_not_the_nearest_occupied_one() {
        assert_eq!(round_axial(0.6, 0.6), (1, 0));
        assert_eq!(round_axial(-0.6, -0.6), (-1, 0));
        assert_eq!(found(round_axial(3.1, -1.0)), None);
        assert_eq!(
            found(round_axial(1.0, 0.0)),
            Some(Task {
                project: 0,
                ordinal: 1
            })
        );
    }
}
