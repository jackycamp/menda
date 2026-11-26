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

fn source_points(q: i32, r: i32, period: [usize; 2], origin: [i64; 2]) -> [(f64, f64); 6] {
    vertices(q, r).map(|(x, y)| {
        (
            f64::from(x) / 6.0 * period[0] as f64 - origin[0] as f64,
            f64::from(y) / 2.0 * period[1] as f64 - origin[1] as f64,
        )
    })
}

/// Bound every changed stroke and its texture-filtering neighborhood.
pub(super) fn stroke_bounds(period: [usize; 2], stroke: f64) -> [[i64; 2]; 2] {
    let reach = (stroke + 1.0) / 2.0 + 1.0;
    let mut bounds = [[0; 2]; 2];
    for (q, r) in CELLS {
        for (x, y) in source_points(q, r, period, [0, 0]) {
            for (extent, point) in bounds.iter_mut().zip([x, y]) {
                extent[0] = extent[0].min((point - reach).floor() as i64);
                extent[1] = extent[1].max((point + reach).ceil() as i64);
            }
        }
    }
    bounds
}

pub(super) fn tile(period: [usize; 2], stroke: f64) -> Vec<u8> {
    mask(period, stroke, [0, 0], period, false)
}

/// Replace the local grid pixels, including with zero alpha on shared edges.
/// Leave the surrounding apron byte-identical to the repeating grid.
pub(super) fn replace(
    pixels: &mut [u8],
    stride: usize,
    [x, y]: [[i64; 2]; 2],
    origin: [i64; 2],
    period: [usize; 2],
    stroke: f64,
) {
    let size = [(x[1] - x[0]) as usize, (y[1] - y[0]) as usize];
    let local = mask(period, stroke, [x[0], y[0]], size, true);
    let offset = (x[0] - origin[0]) as usize + (y[0] - origin[1]) as usize * stride;
    for (y, row) in local.chunks_exact(size[0]).enumerate() {
        let start = offset + y * stride;
        pixels[start..start + size[0]].copy_from_slice(row);
    }
}

fn mask(
    period: [usize; 2],
    stroke: f64,
    origin: [i64; 2],
    [width, height]: [usize; 2],
    island: bool,
) -> Vec<u8> {
    let mut pixels = vec![0; width * height];
    // The raster covers only the island stroke bounds or one grid period.
    // Extra cells supply neighboring strokes and antialiasing at the edges.
    for q in -5..=7 {
        for r in -8..=8 {
            let points = source_points(q, r, period, origin);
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
        let patch = mask(
            [px, py],
            1.35,
            [-(px as i64), -(py as i64)],
            [width, 3 * py],
            true,
        );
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
