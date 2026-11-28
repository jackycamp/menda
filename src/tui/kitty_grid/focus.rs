//! Crosshair hit testing and non-modal focus for the direct Kitty demo.
use super::atlas::{Camera, Frame};
use super::display::Viewport;
use super::scene::Scene;

#[derive(Clone, Copy)]
pub(super) enum Action {
    Enter(Camera),
    Open(Camera),
    StartSession(Camera),
    NextTask,
    NextProject,
    NewTask(Camera),
    NewProject(Camera),
    DeleteTask(Camera),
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
    pub fn project(self) -> Option<usize> {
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

    pub fn cell_dim(self, cell: (i32, i32), scene: &Scene) -> bool {
        self != Self::None && scene.task_at(cell).is_some_and(|task| self.task_dim(task))
    }

    pub fn breadcrumb(self, scene: &Scene) -> Option<String> {
        let project = scene.projects.get(self.project()?)?;
        Some(match self {
            Self::Task(task) => format!(
                "{} / {}",
                project.title,
                project.tasks.get(task.ordinal)?.title
            ),
            _ => project.title.clone(),
        })
    }
}

#[cfg(test)]
fn found(cell: (i32, i32)) -> Option<Task> {
    Scene::demo().task_at(cell)
}

pub(super) fn crosshair_cell(view: Viewport, frame: &Frame) -> Option<super::scene::Cell> {
    let origin = view.crosshair_origin();
    let cells = view.cells();
    let pixels = view.pixels();
    let center = origin.map(|p| f64::from(p) + 4.5);
    if (0..2).any(|i| center[i] >= f64::from(pixels[i])) {
        return None;
    }
    let [x, y] =
        [0, 1].map(|i| frame.world(i, center[i] * f64::from(cells[i]) / f64::from(pixels[i])));
    Some(round_axial(x / 1.5, y / 3.0_f64.sqrt() - x / 3.0))
}

pub(super) fn round_axial(q: f64, r: f64) -> (i32, i32) {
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
