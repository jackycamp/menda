//! Fictional three-cell island for the direct Kitty demo.
use crate::tui::spatial::{HEX_DIRECTIONS, HEX_VERTICES};

pub(super) const NAME: &str = "Atlas";
pub(super) const CELLS: [(i32, i32); 3] = [(0, 0), (1, 0), (2, -1)];
const EMPTY: u8 = 51;
const OUTLINE: u8 = 210;

pub(super) fn vertices(q: i32, r: i32) -> [(i32, i32); 6] {
    HEX_VERTICES.map(|(dx, dy)| (3 * q + dx, 2 * r + q + dy))
}

fn edge(q: i32, r: i32, side: usize, island: bool) -> Option<u8> {
    let (dq, dr) = HEX_DIRECTIONS[side];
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
            let points = vertices(q, r).map(|(x, y)| {
                (
                    (origin as f64 + f64::from(x) / 6.0) * period_x as f64,
                    (origin as f64 + f64::from(y) / 2.0) * period_y as f64,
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
