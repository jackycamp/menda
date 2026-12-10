//! The keyboard cursor and how it moves.

use super::keys::{Direction, TaskStep};
use super::scene::World;
use crate::core::geom::HexCell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Cursor {
    pub(super) cell: HexCell,
    pub(super) shown: bool,
}

impl Cursor {
    pub(super) fn shown_cell(self) -> Option<HexCell> {
        self.shown.then_some(self.cell)
    }
}

// A side neighbor is half a row up or down. Even columns step down and odd
// columns step up, so side steps stay on one screen row and Left undoes Right.
pub(super) fn step((q, r): HexCell, direction: Direction) -> HexCell {
    let even = q.rem_euclid(2) == 0;
    let (dq, dr) = match direction {
        Direction::Up => (0, -1),
        Direction::Down => (0, 1),
        Direction::Left if even => (-1, 1),
        Direction::Left => (-1, 0),
        Direction::Right if even => (1, 0),
        Direction::Right => (1, -1),
    };
    (q.saturating_add(dq), r.saturating_add(dr))
}

pub(super) fn task_step(world: &World, from: HexCell, step: TaskStep) -> Option<HexCell> {
    let newest = world.tasks.len().checked_sub(1)?;
    let index = match (world.tiles.get(&from).and_then(|tile| tile.task), step) {
        (Some(index), TaskStep::Older) => index.saturating_sub(1),
        (Some(index), TaskStep::Newer) => (index + 1).min(newest),
        (None, _) => newest,
    };
    world.task_cell(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::geom::neighbors;
    use crate::ui::map::scene::{SceneTask, SceneTerritory, Status};
    use crate::ui::map::{ROOT_3, TILT, basis};

    const DIRECTIONS: [Direction; 4] = [
        Direction::Up,
        Direction::Down,
        Direction::Left,
        Direction::Right,
    ];
    const CELLS: [HexCell; 6] = [(0, 0), (1, 0), (-1, 3), (-2, 0), (7, -4), (-9, -9)];

    fn scene(territories: &[(HexCell, &[HexCell])]) -> World {
        World::from_territories(
            territories
                .iter()
                .map(|&(anchor, cells)| SceneTerritory {
                    name: format!("{anchor:?}"),
                    anchor,
                    workspace: "/fixture".into(),
                    tasks: cells
                        .iter()
                        .map(|&cell| SceneTask {
                            cell,
                            title: format!("{cell:?}"),
                            objective: String::new(),
                            status: Status::Idle,
                            detail: None,
                            linked_from: Vec::new(),
                        })
                        .collect(),
                })
                .collect(),
        )
        .expect("fixture world")
    }

    #[test]
    fn each_direction_reaches_the_expected_neighbor_in_even_and_odd_columns() {
        let cases = [
            ((0, 0), [(0, -1), (0, 1), (-1, 1), (1, 0)]),
            ((1, 0), [(1, -1), (1, 1), (0, 0), (2, -1)]),
            ((-1, 3), [(-1, 2), (-1, 4), (-2, 3), (0, 2)]),
            ((-2, 0), [(-2, -1), (-2, 1), (-3, 1), (-1, 0)]),
        ];
        for (cell, expected) in cases {
            for (direction, next) in DIRECTIONS.into_iter().zip(expected) {
                assert_eq!(step(cell, direction), next, "{direction:?} from {cell:?}");
            }
        }
    }

    #[test]
    fn each_step_is_an_adjacent_hex_in_the_pressed_screen_direction() {
        let half_row = ROOT_3 * TILT * 0.5;
        for cell in CELLS {
            for direction in DIRECTIONS {
                let next = step(cell, direction);
                assert!(
                    neighbors(cell).any(|neighbor| neighbor == next),
                    "{direction:?} from {cell:?} gives {next:?}"
                );
                let moved = basis(next) - basis(cell);
                let expected = match direction {
                    Direction::Up => moved.x == 0.0 && moved.y < 0.0,
                    Direction::Down => moved.x == 0.0 && moved.y > 0.0,
                    Direction::Left => moved.x < 0.0 && (moved.y.abs() - half_row).abs() < 1e-4,
                    Direction::Right => moved.x > 0.0 && (moved.y.abs() - half_row).abs() < 1e-4,
                };
                assert!(expected, "{direction:?} from {cell:?} moves by {moved:?}");
            }
        }
    }

    #[test]
    fn opposite_steps_return_and_two_side_steps_keep_the_row() {
        let opposite = [
            (Direction::Up, Direction::Down),
            (Direction::Down, Direction::Up),
            (Direction::Left, Direction::Right),
            (Direction::Right, Direction::Left),
        ];
        for cell in CELLS {
            for (there, back) in opposite {
                assert_eq!(
                    step(step(cell, there), back),
                    cell,
                    "{there:?} from {cell:?}"
                );
            }
            for side in [Direction::Left, Direction::Right] {
                let twice = step(step(cell, side), side);
                assert!(
                    (basis(twice).y - basis(cell).y).abs() < 1e-4,
                    "two {side:?} steps from {cell:?} end at {twice:?}"
                );
            }
        }
    }

    #[test]
    fn brackets_follow_declaration_order_and_stop_at_each_end() {
        let world = scene(&[((6, 0), &[(6, 0)]), ((0, 0), &[(1, 0), (0, 0)])]);
        let older = |from| task_step(&world, from, TaskStep::Older);
        let newer = |from| task_step(&world, from, TaskStep::Newer);
        assert_eq!(newer((6, 0)), Some((1, 0)));
        assert_eq!(newer((1, 0)), Some((0, 0)));
        assert_eq!(newer((0, 0)), Some((0, 0)), "no wrap to the oldest");
        assert_eq!(older((0, 0)), Some((1, 0)));
        assert_eq!(older((1, 0)), Some((6, 0)));
        assert_eq!(older((6, 0)), Some((6, 0)), "no wrap to the newest");
    }

    #[test]
    fn brackets_off_a_task_go_to_the_newest_task() {
        let world = scene(&[((6, 0), &[(6, 0)]), ((0, 0), &[(1, 0)])]);
        for from in [(0, 0), (0, 1), (20, -3)] {
            assert_eq!(task_step(&world, from, TaskStep::Older), Some((1, 0)));
            assert_eq!(task_step(&world, from, TaskStep::Newer), Some((1, 0)));
        }
        let empty = scene(&[((0, 0), &[])]);
        assert_eq!(task_step(&empty, (0, 0), TaskStep::Older), None);
        assert_eq!(task_step(&empty, (0, 0), TaskStep::Newer), None);
    }

    #[test]
    fn brackets_skip_a_removed_task() {
        let mut world = scene(&[((0, 0), &[(0, 0), (1, 0), (0, 1)])]);
        world.sync_tasks(|task| task.title != "(1, 0)");
        assert_eq!(task_step(&world, (0, 0), TaskStep::Newer), Some((0, 1)));
        assert_eq!(task_step(&world, (0, 1), TaskStep::Older), Some((0, 0)));
    }

    #[test]
    fn steps_at_the_coordinate_limit_do_not_overflow() {
        assert_eq!(
            step((i32::MAX, i32::MIN), Direction::Up),
            (i32::MAX, i32::MIN)
        );
        assert_eq!(step((i32::MAX, 0), Direction::Right), (i32::MAX, -1));
    }
}
