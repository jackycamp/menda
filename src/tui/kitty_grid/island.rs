//! Fictional territories and their shared-edge raster for the direct Kitty demo.
use crate::tui::spatial::{HEX_DIRECTIONS, HEX_VERTICES};

pub(super) struct Territory {
    pub name: &'static str,
    pub cells: &'static [(i32, i32)],
}

pub(super) const COUNT: usize = 5;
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
];
const EMPTY: u8 = 51;
const OUTLINE: u8 = 210;

pub(super) type Bounds = [[i64; 2]; 2];

pub(super) fn vertices(q: i32, r: i32) -> [(i32, i32); 6] {
    HEX_VERTICES.map(|(dx, dy)| (3 * q + dx, 2 * r + q + dy))
}

fn edge(q: i32, r: i32, side: usize, territories: &[Territory]) -> Option<u8> {
    let owner = |cell| {
        territories
            .iter()
            .position(|territory| territory.cells.contains(&cell))
    };
    let (dq, dr) = HEX_DIRECTIONS[side];
    match (owner((q, r)), owner((q + dq, r + dr))) {
        (None, None) => Some(EMPTY),
        (a, b) if a == b => None,
        _ => Some(OUTLINE),
    }
}

fn source_points(q: i32, r: i32, period: [usize; 2]) -> [(f64, f64); 6] {
    vertices(q, r).map(|(x, y)| {
        (
            f64::from(x) / 6.0 * period[0] as f64,
            f64::from(y) / 2.0 * period[1] as f64,
        )
    })
}

/// Bound every changed stroke and its texture-filtering neighborhood.
pub(super) fn stroke_bounds(period: [usize; 2], stroke: f64, territory: &Territory) -> Bounds {
    let reach = (stroke + 1.0) / 2.0 + 1.0;
    let mut bounds = [[i64::MAX, i64::MIN]; 2];
    for &(q, r) in territory.cells {
        for (x, y) in source_points(q, r, period) {
            for (extent, point) in bounds.iter_mut().zip([x, y]) {
                extent[0] = extent[0].min((point - reach).floor() as i64);
                extent[1] = extent[1].max((point + reach).ceil() as i64);
            }
        }
    }
    bounds
}

pub(super) fn tile(period: [usize; 2], stroke: f64) -> Vec<u8> {
    mask(period, stroke, [0, 0], period, &[])
}

/// Replace every changed region this stored patch touches. This also makes
/// overlapping patches interchangeable where several cover one screen tile.
pub(super) fn replace(
    pixels: &mut [u8],
    stride: usize,
    size: [usize; 2],
    origin: [i64; 2],
    changes: &[Bounds; COUNT],
    period: [usize; 2],
    stroke: f64,
) {
    for change in changes {
        let first = [0, 1].map(|i| change[i][0].max(origin[i]));
        let last = [0, 1].map(|i| change[i][1].min(origin[i] + size[i] as i64));
        if (0..2).any(|i| first[i] >= last[i]) {
            continue;
        }
        let size = [0, 1].map(|i| (last[i] - first[i]) as usize);
        let local = mask(period, stroke, first, size, &TERRITORIES);
        let offset = (first[0] - origin[0]) as usize + (first[1] - origin[1]) as usize * stride;
        for (y, row) in local.chunks_exact(size[0]).enumerate() {
            let start = offset + y * stride;
            pixels[start..start + size[0]].copy_from_slice(row);
        }
    }
}

fn mask(
    period: [usize; 2],
    stroke: f64,
    origin: [i64; 2],
    [width, height]: [usize; 2],
    territories: &[Territory],
) -> Vec<u8> {
    let mut pixels = vec![0; width * height];
    let axial = |axis: usize, pixel: i64| pixel as f64 / period[axis] as f64;
    // Axial centers project to x=q*period_x/2, y=(r+q/2)*period_y.
    // Three extra centers on each side cover the stroke and its feather.
    let q_min = (2.0 * axial(0, origin[0])).floor() as i32 - 3;
    let q_max = (2.0 * axial(0, origin[0] + width as i64)).ceil() as i32 + 3;
    for q in q_min..=q_max {
        let r_min = (axial(1, origin[1]) - f64::from(q) / 2.0).floor() as i32 - 3;
        let r_max = (axial(1, origin[1] + height as i64) - f64::from(q) / 2.0).ceil() as i32 + 3;
        for r in r_min..=r_max {
            let points = source_points(q, r, period);
            for side in 0..3 {
                if let Some(alpha) = edge(q, r, side, territories) {
                    line(
                        &mut pixels,
                        width,
                        origin,
                        [points[side], points[side + 1]],
                        stroke,
                        alpha,
                    );
                }
            }
        }
    }
    pixels
}

fn line(
    pixels: &mut [u8],
    width: usize,
    [ox, oy]: [i64; 2],
    [a, b]: [(f64, f64); 2],
    stroke: f64,
    alpha: u8,
) {
    let reach = (stroke + 1.0) / 2.0;
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length_sq = dx * dx + dy * dy;
    let left = (a.0.min(b.0) - reach - ox as f64).floor() as usize;
    let right = ((a.0.max(b.0) + reach - ox as f64).ceil() as usize).min(width);
    let top = (a.1.min(b.1) - reach - oy as f64).floor() as usize;
    let bottom = ((a.1.max(b.1) + reach - oy as f64).ceil() as usize).min(pixels.len() / width);
    for y in top..bottom {
        for x in left..right {
            let (px, py) = (
                (ox + x as i64) as f64 + 0.5 - a.0,
                (oy + y as i64) as f64 + 0.5 - a.1,
            );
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
    fn territories_have_distinct_names_sizes_and_connected_unshared_cells() {
        let mut cells = std::collections::HashSet::new();
        let mut sizes = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        for territory in &TERRITORIES {
            assert!(names.insert(territory.name) && territory.name.is_ascii());
            assert!(sizes.insert(territory.cells.len()));
            let mut frontier = vec![territory.cells[0]];
            let mut seen = std::collections::HashSet::new();
            while let Some((q, r)) = frontier.pop() {
                if !territory.cells.contains(&(q, r)) || !seen.insert((q, r)) {
                    continue;
                }
                frontier.extend(HEX_DIRECTIONS.map(|(dq, dr)| (q + dq, r + dr)));
            }
            assert_eq!(seen.len(), territory.cells.len(), "{}", territory.name);
            assert!(seen.into_iter().all(|cell| cells.insert(cell)));
        }
    }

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
            &TERRITORIES,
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
                    match edge(q, r, side, &TERRITORIES[..1]) {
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
