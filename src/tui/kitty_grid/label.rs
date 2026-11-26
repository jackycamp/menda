//! Find a snapped text rectangle inside the territories' exterior edges.
use super::atlas::Frame;
use super::island::vertices;
use super::scene::{COUNT, TERRITORIES};
use crate::tui::spatial::HEX_DIRECTIONS;
use std::sync::LazyLock;

type Point = (f64, f64);
type Segment = [Point; 2];

struct Outline {
    edges: Vec<Segment>,
    min: Point,
    max: Point,
}

static OUTLINES: LazyLock<[Outline; COUNT]> =
    LazyLock::new(|| TERRITORIES.each_ref().map(|t| Outline::from_cells(t.cells)));

impl Outline {
    fn from_cells(cells: &[(i32, i32)]) -> Self {
        let mut edges = Vec::new();
        let mut min = (f64::INFINITY, f64::INFINITY);
        let mut max = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for &(q, r) in cells {
            let points = vertices(q, r)
                .map(|(x, y)| (f64::from(x) / 2.0, f64::from(y) * 3.0_f64.sqrt() / 2.0));
            for (side, (dq, dr)) in HEX_DIRECTIONS.into_iter().enumerate() {
                let (x, y) = points[side];
                min = (min.0.min(x), min.1.min(y));
                max = (max.0.max(x), max.1.max(y));
                if !cells.contains(&(q + dq, r + dr)) {
                    edges.push([points[side], points[(side + 1) % 6]]);
                }
            }
        }
        Self { edges, min, max }
    }

    fn contains(&self, (x, y): Point) -> bool {
        self.edges
            .iter()
            .filter(|&&[(ax, ay), (bx, by)]| {
                (ay > y) != (by > y) && x < ax + (bx - ax) * (y - ay) / (by - ay)
            })
            .count()
            % 2
            == 1
    }

    /// Each exterior edge cuts out a horizontal interval across the text row.
    /// The gaps between those cuts are wholly inside or wholly outside.
    fn spans(&self, top: f64, bottom: f64) -> Vec<(f64, f64)> {
        let mut cuts: Vec<_> = self
            .edges
            .iter()
            .filter_map(|&[a, b]| {
                let ((ax, ay), (bx, by)) = if a.1 <= b.1 { (a, b) } else { (b, a) };
                if ay >= bottom || by <= top {
                    return None;
                }
                let (x1, x2) = if ay == by {
                    (ax, bx)
                } else {
                    let at = |y| ax + (bx - ax) * (y - ay) / (by - ay);
                    (at(ay.max(top)), at(by.min(bottom)))
                };
                Some((x1.min(x2), x1.max(x2)))
            })
            .collect();
        cuts.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut spans = Vec::new();
        let mut last = f64::NEG_INFINITY;
        for (left, right) in cuts {
            if last.is_finite()
                && left > last
                && self.contains(((last + left) / 2.0, (top + bottom) / 2.0))
            {
                spans.push((last, left));
            }
            last = last.max(right);
        }
        spans
    }

    fn position(
        &self,
        letters: usize,
        world: impl Fn(usize, f64) -> f64,
        cell: impl Fn(usize, f64) -> f64,
    ) -> Option<Point> {
        let letters = letters as f64;
        let first = cell(1, self.min.1).ceil();
        let last = (cell(1, self.max.1) - 1.0).floor();
        if cell(0, self.max.0) - cell(0, self.min.0) < letters || first > last {
            return None;
        }
        let col_center = (cell(0, (self.min.0 + self.max.0) / 2.0) - letters / 2.0).round();
        let row_center = (cell(1, (self.min.1 + self.max.1) / 2.0) - 0.5).round();
        let best_on_row = |row: f64| {
            self.spans(world(1, row), world(1, row + 1.0))
                .into_iter()
                .filter_map(|(a, b)| {
                    let first = cell(0, a).ceil();
                    let last = (cell(0, b) - letters).floor();
                    (first <= last).then(|| col_center.clamp(first, last))
                })
                .min_by(|a, b| (a - col_center).abs().total_cmp(&(b - col_center).abs()))
        };
        if (first..=last).contains(&row_center) && best_on_row(row_center) == Some(col_center) {
            return Some((row_center, col_center));
        }
        // No column scan: try only the nearest fitting column in each span.
        (0..=(last - first) as i64)
            .filter_map(|offset| {
                let row = first + offset as f64;
                let col = best_on_row(row)?;
                let distance = (world(1, row) - world(1, row_center))
                    .hypot(world(0, col) - world(0, col_center));
                Some((distance, (row, col)))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, p)| p)
    }
}

pub(super) fn position(frame: &Frame, territory: usize) -> Option<Point> {
    if frame.detail() {
        return detail_title(frame, territory);
    }
    OUTLINES[territory].position(
        TERRITORIES[territory].name.len(),
        |axis, cell| frame.world(axis, cell),
        |axis, world| frame.cell(axis, world),
    )
}

fn detail_title(frame: &Frame, territory: usize) -> Option<Point> {
    let project = &TERRITORIES[territory];
    let (q, r) = *project.cells.first()?;
    let ry = 3.0_f64.sqrt() / 2.0;
    let cx = f64::from(q) * 1.5;
    let cy = f64::from(2 * r + q) * ry;
    let letters = project.name.len() as f64;
    let col = (frame.cell(0, cx) - letters / 2.0).round();
    let row = (frame.cell(1, cy - 0.665 * ry) - 0.5).round();
    for row in [row, row - 1.0, row + 1.0] {
        let top = (frame.world(1, row) - cy) / ry;
        let bottom = (frame.world(1, row + 1.0) - cy) / ry;
        let half_width = 0.88 + top / 2.0;
        if top >= -0.85
            && bottom <= -0.48
            && frame.world(0, col) >= cx - half_width
            && frame.world(0, col + letters) <= cx + half_width
        {
            return Some((row, col));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_tracks_a_different_set_of_axial_cells() {
        let original = Outline::from_cells(&[(0, 0)]);
        let shifted = Outline::from_cells(&[(2, 1)]);
        let cell_h = 3.0_f64.sqrt() / 8.0;
        let size = [0.25, cell_h];
        let world = |axis: usize, cell: f64| cell * size[axis] - 8.0;
        let cell = |axis: usize, world: f64| (world + 8.0) / size[axis];
        let (r, c) = original.position(5, world, cell).unwrap();
        let (rr, cc) = shifted.position(5, world, cell).unwrap();
        assert_eq!((rr - r, cc - c), (16.0, 12.0));
    }
}
