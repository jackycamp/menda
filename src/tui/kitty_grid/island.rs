//! Fictional three-cell island for the direct Kitty demo.
use crate::tui::spatial::HEX_VERTICES;

pub(super) const NAME: &str = "Atlas";
pub(super) const CELLS: [(i32, i32); 3] = [(0, 0), (1, 0), (2, -1)];
const NEIGHBORS: [(i32, i32); 3] = [(1, 0), (0, 1), (-1, 1)];
const EMPTY: u8 = 51;
const OUTLINE: u8 = 210;

fn edge(q: i32, r: i32, side: usize, island: bool) -> Option<u8> {
    let (dq, dr) = NEIGHBORS[side];
    match (
        island && CELLS.contains(&(q, r)),
        island && CELLS.contains(&(q + dq, r + dr)),
    ) {
        (true, true) => None,
        (false, false) => Some(EMPTY),
        _ => Some(OUTLINE),
    }
}

/// The empty pattern is one lattice period. The island patch covers three
/// periods on each axis, from -1 to +2, including every affected stroke.
pub(super) fn mask(period_x: usize, period_y: usize, stroke: f64, island: bool) -> Vec<u8> {
    let (periods, origin) = if island { (3, 1) } else { (1, 0) };
    let width = period_x * periods;
    let height = period_y * periods;
    let mut pixels = vec![0; width * height];
    for q in -3..=5 {
        for r in -5..=5 {
            let points = HEX_VERTICES.map(|(dx, dy)| {
                (
                    (origin as f64 + f64::from(3 * q + dx) / 6.0) * period_x as f64,
                    (origin as f64 + f64::from(2 * r + q + dy) / 2.0) * period_y as f64,
                )
            });
            for side in 0..3 {
                if let Some(alpha) = edge(q, r, side, island) {
                    line(
                        &mut pixels,
                        width,
                        points[side],
                        points[side + 1],
                        stroke,
                        alpha,
                    );
                }
            }
        }
    }
    pixels
}

fn line(pixels: &mut [u8], width: usize, a: (f64, f64), b: (f64, f64), stroke: f64, alpha: u8) {
    let reach = (stroke + 1.0) / 2.0;
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length_sq = dx * dx + dy * dy;
    let left = (a.0.min(b.0) - reach).floor() as usize;
    let right = ((a.0.max(b.0) + reach).ceil() as usize).min(width);
    let top = (a.1.min(b.1) - reach).floor() as usize;
    let bottom = ((a.1.max(b.1) + reach).ceil() as usize).min(pixels.len() / width);
    for y in top..bottom {
        for x in left..right {
            let (px, py) = (x as f64 + 0.5 - a.0, y as f64 + 0.5 - a.1);
            let t = ((px * dx + py * dy) / length_sq).clamp(0.0, 1.0);
            let distance = (px - t * dx).hypot(py - t * dy);
            let coverage = (f64::from(alpha) * (reach - distance).clamp(0.0, 1.0)).round() as u8;
            let pixel = &mut pixels[y * width + x];
            *pixel = (*pixel).max(coverage);
        }
    }
}

/// Continuous horizontal intervals inside the island over the full height of
/// a text row. Above y=0 the two outer lobes are separated by a notch.
pub(super) fn label_spans(top: f64, bottom: f64) -> impl Iterator<Item = (f64, f64)> {
    let root3 = 3.0_f64.sqrt();
    let half_height = root3 / 2.0;
    let lower_half_width = if bottom > half_height {
        1.0 - (bottom - half_height) / root3
    } else {
        2.5 - bottom.max(0.0) / root3
    };
    let lower = (1.5 - lower_half_width, 1.5 + lower_half_width);
    let mut spans = [None; 2];
    if top >= -half_height && bottom <= root3 {
        if top >= 0.0 {
            spans[0] = Some(lower);
        } else {
            let upper_half_width = 1.0 + top / root3;
            for (slot, center) in spans.iter_mut().zip([3.0, 0.0]) {
                let left = (center - upper_half_width).max(lower.0);
                let right = (center + upper_half_width).min(lower.1);
                if left < right {
                    *slot = Some((left, right));
                }
            }
        }
    }
    spans.into_iter().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_edges_are_transparent_in_the_pixel_mask() {
        let px = 90;
        let py = 52;
        let width = 3 * px;
        let patch = mask(px, py, 1.35, true);
        let peak_near = |x: usize, y: usize| {
            let center = (py + y) * width + px + x;
            (center - 1..=center + 1)
                .flat_map(|i| [patch[i - width], patch[i], patch[i + width]])
                .max()
                .unwrap()
        };
        // Midpoints of the two formerly shared diagonals, then a horizontal
        // perimeter edge at the bottom of the middle cell.
        assert_eq!(peak_near(22, 13), 0);
        assert_eq!(peak_near(67, 13), 0);
        assert!(peak_near(45, 52) > EMPTY);
    }

    #[test]
    fn chain_has_fourteen_outer_edges_and_two_absent_edges() {
        let mut outer = 0;
        let mut absent = 0;
        for q in -1..=3 {
            for r in -2..=1 {
                for side in 0..3 {
                    match edge(q, r, side, true) {
                        Some(OUTLINE) => outer += 1,
                        None => absent += 1,
                        Some(value) => assert_eq!(value, EMPTY),
                    }
                }
            }
        }
        assert_eq!((outer, absent), (14, 2));
    }
}
