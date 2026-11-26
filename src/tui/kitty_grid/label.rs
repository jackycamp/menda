//! Find a snapped text rectangle inside the island's exterior edges.
use super::island::{CELLS, NAME, vertices};
use crate::tui::spatial::HEX_DIRECTIONS;
use std::sync::LazyLock;

type Point = (f64, f64);
type Segment = [Point; 2];

struct Outline {
    edges: Vec<Segment>,
    min: Point,
    max: Point,
}

static OUTLINE: LazyLock<Outline> = LazyLock::new(|| Outline::from_cells(&CELLS));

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

    fn position(&self, left: f64, top: f64, cw: f64, ch: f64) -> Option<Point> {
        let letters = NAME.len() as f64;
        if letters * cw > self.max.0 - self.min.0 || ch > self.max.1 - self.min.1 {
            return None;
        }
        let col_center = (((self.min.0 + self.max.0) / 2.0 - left) / cw - letters / 2.0).round();
        let row_center = (((self.min.1 + self.max.1) / 2.0 - top) / ch - 0.5).round();
        let best_on_row = |row: f64| {
            let y = top + row * ch;
            self.spans(y, y + ch)
                .into_iter()
                .filter_map(|(a, b)| {
                    let first = ((a - left) / cw).ceil();
                    let last = ((b - left) / cw - letters).floor();
                    (first <= last).then(|| col_center.clamp(first, last))
                })
                .min_by(|a, b| (a - col_center).abs().total_cmp(&(b - col_center).abs()))
        };
        if best_on_row(row_center) == Some(col_center) {
            return Some((row_center, col_center));
        }
        // No column scan: try only the nearest fitting column in each span.
        // A centered fit above takes constant work as the island grows on screen.
        let first = ((self.min.1 - top) / ch).ceil();
        let last = ((self.max.1 - top) / ch - 1.0).floor();
        (0..=(last - first) as i64)
            .filter_map(|offset| {
                let row = first + offset as f64;
                let col = best_on_row(row)?;
                let distance = ((row - row_center) * ch).hypot((col - col_center) * cw);
                Some((distance, (row, col)))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, p)| p)
    }
}

pub(super) fn position(left: f64, top: f64, cw: f64, ch: f64) -> Option<Point> {
    OUTLINE.position(left, top, cw, ch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_tracks_a_different_set_of_axial_cells() {
        let original = Outline::from_cells(&[(0, 0)]);
        let shifted = Outline::from_cells(&[(2, 1)]);
        let cell_h = 3.0_f64.sqrt() / 8.0;
        let (r, c) = original.position(-8.0, -8.0, 0.25, cell_h).unwrap();
        let (rr, cc) = shifted.position(-8.0, -8.0, 0.25, cell_h).unwrap();
        assert_eq!((rr - r, cc - c), (16.0, 12.0));
    }
}
