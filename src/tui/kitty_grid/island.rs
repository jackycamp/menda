//! Draw shared-edge territory masks for the direct Kitty map.
use super::detail::Mode;
use super::ink::{self, Line};
#[cfg(test)]
use super::scene::TERRITORIES;
use super::scene::{Cell, Scene, TaskState};
use crate::tui::spatial::{HEX_DIRECTIONS, HEX_VERTICES};

#[cfg(test)]
fn owner(cell: Cell) -> Option<usize> {
    Scene::demo().task_at(cell).map(|task| task.project)
}

#[derive(Clone, Copy)]
pub(super) struct Style {
    pub period: [usize; 2],
    pub stroke: f64,
    pub mode: Mode,
}

pub(super) type Bounds = [[i64; 2]; 2];

pub(super) fn vertices(q: i32, r: i32) -> [(i32, i32); 6] {
    HEX_VERTICES.map(|(dx, dy)| (3 * q + dx, 2 * r + q + dy))
}

// A populated neighbor keeps its solid shared boundary. The other sides
// still identify the empty territory, and two empty neighbors share dashes.
fn reserved_edge(scene: &Scene, owners: [Option<usize>; 2]) -> bool {
    owners != [None, None]
        && owners
            .into_iter()
            .flatten()
            .all(|i| scene.projects[i].tasks.is_empty())
}

fn edge(
    scene: &Scene,
    q: i32,
    r: i32,
    side: usize,
    owner: impl Fn((i32, i32)) -> Option<usize>,
) -> Line {
    let (dq, dr) = HEX_DIRECTIONS[side];
    match (owner((q, r)), owner((q + dq, r + dr))) {
        (None, None) => Line::Grid,
        (a, b) if a == b => Line::Seam,
        (a, b) if reserved_edge(scene, [a, b]) => Line::Reserved,
        (a, b) => Line::Outline(
            a.into_iter()
                .chain(b)
                .map(|i| scene.projects[i].status())
                .max()
                .unwrap_or(TaskState::NotStarted),
        ),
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
pub(super) fn stroke_bounds(period: [usize; 2], stroke: f64, cells: &[Cell]) -> Bounds {
    let reach = (stroke + 1.0) / 2.0 + 1.0;
    let mut bounds = [[i64::MAX, i64::MIN]; 2];
    for &(q, r) in cells {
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
    mask(
        None,
        Style {
            period,
            stroke,
            mode: Mode::Overview,
        },
        [0, 0],
        period,
        |_| None,
    )
}

/// Replace every changed region this stored patch touches. This also makes
/// overlapping patches interchangeable where several cover one screen tile.
pub(super) fn replace(
    pixels: &mut [u8],
    stride: usize,
    size: [usize; 2],
    origin: [i64; 2],
    changes: &[Bounds],
    scene: &Scene,
    style: Style,
) {
    for change in changes {
        let first = [0, 1].map(|i| change[i][0].max(origin[i]));
        let last = [0, 1].map(|i| change[i][1].min(origin[i] + size[i] as i64));
        if (0..2).any(|i| first[i] >= last[i]) {
            continue;
        }
        let size = [0, 1].map(|i| (last[i] - first[i]) as usize);
        let local = mask(Some(scene), style, first, size, |cell| scene.owner(cell));
        let offset = (first[0] - origin[0]) as usize + (first[1] - origin[1]) as usize * stride;
        for (y, row) in local.chunks_exact(size[0]).enumerate() {
            let start = offset + y * stride;
            pixels[start..start + size[0]].copy_from_slice(row);
        }
    }
}

fn mask(
    scene: Option<&Scene>,
    Style {
        period,
        stroke,
        mode,
    }: Style,
    origin: [i64; 2],
    [width, height]: [usize; 2],
    owner: impl Fn((i32, i32)) -> Option<usize>,
) -> Vec<u8> {
    let mut pixels = vec![0; width * height];
    let mut edges = Vec::new();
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
            let overlaps = points[0].0 >= origin[0] as f64
                && points[3].0 < origin[0] as f64 + width as f64
                && points[1].1 >= origin[1] as f64
                && points[4].1 < origin[1] as f64 + height as f64;
            if mode == Mode::Overview
                && overlaps
                && owner((q, r)).is_some()
                && let Some(scene) = scene
                && scene.task_at((q, r)).is_some()
            {
                paint_cell(
                    &mut pixels,
                    width,
                    origin,
                    period,
                    (q, r),
                    scene.state((q, r)),
                );
            }
            for side in 0..3 {
                let ink = match (scene, mode) {
                    (Some(scene), Mode::Overview) => edge(scene, q, r, side, &owner),
                    (Some(scene), Mode::Detail) => detail_edge(scene, q, r, side, &owner),
                    (None, _) => Line::Grid,
                };
                edges.push(([points[side], points[side + 1]], ink));
            }
        }
    }
    for (points, ink) in edges {
        draw_edge(&mut pixels, width, origin, points, stroke, mode, ink);
    }
    pixels
}

fn detail_edge(
    scene: &Scene,
    q: i32,
    r: i32,
    side: usize,
    owner: impl Fn((i32, i32)) -> Option<usize>,
) -> Line {
    let (dq, dr) = HEX_DIRECTIONS[side];
    let cells = [(q, r), (q + dq, r + dr)];
    if reserved_edge(scene, cells.map(&owner)) {
        return Line::Reserved;
    }
    cells
        .into_iter()
        .filter(|&cell| owner(cell).is_some())
        .map(|cell| scene.state(cell))
        .max()
        .map_or(Line::Grid, Line::Outline)
}

fn draw_edge(
    pixels: &mut [u8],
    width: usize,
    origin: [i64; 2],
    [a, b]: [(f64, f64); 2],
    stroke: f64,
    mode: Mode,
    ink: Line,
) {
    let (width_factor, strength) = match (mode, ink) {
        (Mode::Overview, Line::Seam) => (0.72, 1.0),
        (_, Line::Reserved) => (1.0, 0.85),
        (Mode::Detail, Line::Outline(TaskState::NotStarted)) => (1.0, 0.70),
        (Mode::Detail, Line::Outline(TaskState::Paused)) => (1.12, 0.86),
        (Mode::Detail, Line::Outline(_)) => (1.14, 1.0),
        _ => (1.0, 1.0),
    };
    let sample = |coverage| ink.sample(coverage * strength);
    let stroke = stroke * width_factor;
    if ink == Line::Reserved || (mode == Mode::Detail && ink == Line::Outline(TaskState::Paused)) {
        let at = |t: f64| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        let (count, start, end) = if ink == Line::Reserved {
            // Two broad strokes keep a visible gap even in the smallest band.
            (2, 0.16, 0.74)
        } else {
            (4, 0.10, 0.76)
        };
        for dash in 0..count {
            let t = f64::from(dash);
            line(
                pixels,
                width,
                origin,
                [
                    at((t + start) / f64::from(count)),
                    at((t + end) / f64::from(count)),
                ],
                stroke,
                sample,
            );
        }
    } else {
        line(pixels, width, origin, [a, b], stroke, sample);
    }
}

fn paint_cell(
    pixels: &mut [u8],
    width: usize,
    [ox, oy]: [i64; 2],
    period: [usize; 2],
    (q, r): (i32, i32),
    state: TaskState,
) {
    let [rx, ry] = [period[0] as f64 / 3.0, period[1] as f64 / 2.0];
    let cx = f64::from(q) * period[0] as f64 / 2.0;
    let cy = f64::from(2 * r + q) * ry;
    let x_index = |x: f64| ((x - ox as f64 - 0.5).ceil() as usize).min(width);
    let height = pixels.len() / width;
    let y_index = |y: f64| ((y - oy as f64 - 0.5).ceil() as usize).min(height);
    for y in y_index(cy - ry)..y_index(cy + ry) {
        let offset = ((oy + y as i64) as f64 + 0.5 - cy).abs();
        let extent = rx * (1.0 - 0.5 * offset / ry);
        let row = y * width;
        pixels[row + x_index(cx - extent)..row + x_index(cx + extent)].fill(ink::fill(state));
    }
    if state == TaskState::Paused {
        paint_pause(pixels, width, [ox, oy], [cx, cy], [rx, ry]);
    }
}

fn paint_pause(
    pixels: &mut [u8],
    width: usize,
    [ox, oy]: [i64; 2],
    [cx, cy]: [f64; 2],
    [rx, ry]: [f64; 2],
) {
    // Snap once in world-source coordinates, before clipping to a patch.
    // Keep two source pixels between the bars for scaled-down sampling.
    let snap = |x: f64| (x - 0.5).ceil() as i64;
    let left = snap(cx + 0.23 * rx);
    let bar = (0.06 * rx).round().max(1.0) as i64;
    let gap = (0.07 * rx).round().max(2.0) as i64;
    let right = left + bar + gap;
    let top = snap(cy - 0.52 * ry);
    let bottom = snap(cy - 0.28 * ry);
    if right + bar > snap(cx + 0.65 * rx) || bottom - top < 2 {
        return;
    }
    let height = pixels.len() / width;
    let clip_x = |x: i64| (x - ox).clamp(0, width as i64) as usize;
    let clip_y = |y: i64| (y - oy).clamp(0, height as i64) as usize;
    for y in clip_y(top)..clip_y(bottom) {
        for x in [left, right] {
            let row = y * width;
            pixels[row + clip_x(x)..row + clip_x(x + bar)].fill(ink::pause_mark());
        }
    }
}

pub(super) fn line(
    pixels: &mut [u8],
    width: usize,
    [ox, oy]: [i64; 2],
    [a, b]: [(f64, f64); 2],
    stroke: f64,
    sample: impl Fn(f64) -> u8,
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
            let t = if length_sq > 0.0 {
                ((px * dx + py * dy) / length_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let distance = (px - t * dx).hypot(py - t * dy);
            ink::plot(
                &mut pixels[y * width + x],
                sample((reach - distance).clamp(0.0, 1.0)),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twenty_territories_have_distinct_names_and_connected_unshared_cells() {
        let mut cells = std::collections::HashSet::new();
        let mut sizes = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        for territory in &TERRITORIES {
            assert!(names.insert(territory.name) && territory.name.is_ascii());
            sizes.insert(territory.cells.len());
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
        assert_eq!(names.len(), 20);
        assert_eq!(sizes.into_iter().max(), Some(15));
        assert!(
            TERRITORIES
                .iter()
                .any(|territory| territory.cells.len() == 1)
        );
    }

    #[test]
    fn task_boundaries_are_faint_beside_the_colored_outline() {
        let px = 90;
        let py = 52;
        let width = 3 * px;
        let patch = mask(
            Some(&Scene::demo()),
            Style {
                period: [px, py],
                stroke: 1.35,
                mode: Mode::Overview,
            },
            [-(px as i64), -(py as i64)],
            [width, 3 * py],
            owner,
        );
        let peak_near = |x: usize, y: usize| {
            let center = (py + y) * width + px + x;
            (center - 1..=center + 1)
                .flat_map(|i| [patch[i - width], patch[i], patch[i + width]])
                .map(ink::alpha)
                .max()
                .unwrap()
        };
        // Shared strokes stay below the colored perimeter in actual alpha.
        for peak in [peak_near(22, 13), peak_near(67, 13)] {
            assert!((37..=57).contains(&peak), "unexpected seam alpha {peak}");
        }
        assert!(peak_near(45, 52) > 100);
    }

    #[test]
    fn atlas_has_fourteen_teal_outer_edges_and_two_faint_boundaries() {
        let mut outer = 0;
        let mut absent = 0;
        for q in -1..=3 {
            for r in -2..=1 {
                for side in 0..3 {
                    match edge(&Scene::demo(), q, r, side, |cell| {
                        TERRITORIES[0].cells.contains(&cell).then_some(0)
                    }) {
                        Line::Outline(TaskState::Running) => outer += 1,
                        Line::Seam => absent += 1,
                        other => assert_eq!(other, Line::Grid),
                    }
                }
            }
        }
        assert_eq!((outer, absent), (14, 2));
    }

    #[test]
    fn task_fills_and_project_outline_use_independent_status_colors() {
        let [width, height] = [180, 140];
        let [left, top] = [240, 100];
        let pixels = mask(
            Some(&Scene::demo()),
            Style {
                period: [90, 52],
                stroke: 1.35,
                mode: Mode::Overview,
            },
            [left, top],
            [width, height],
            owner,
        );
        let foreground = [221; 3];
        let palette = ink::Palette::Tasks(foreground);
        for ((q, r), expected) in [
            ((6, 0), (ink::TEAL, 36)),
            ((7, 0), (ink::AMBER, 44)),
            ((7, -1), (foreground, 12)),
            ((8, -1), (foreground, 23)),
        ] {
            let x = q * 45 - left;
            let y = (2 * r + q) * 26 - top;
            assert_eq!(
                palette.rgba(pixels[y as usize * width + x as usize]),
                expected
            );
        }
        assert_eq!(
            edge(&Scene::demo(), 6, 0, 3, owner),
            Line::Outline(TaskState::Blocked)
        );
        assert_eq!(
            edge(&Scene::demo(), -18, 8, 0, owner),
            Line::Outline(TaskState::Paused)
        );
        assert_eq!(
            palette.rgba(Line::Outline(TaskState::Paused).sample(1.0)),
            palette.rgba(Line::Outline(TaskState::NotStarted).sample(1.0)),
        );
    }

    #[test]
    fn detail_keeps_one_status_edge_on_the_lattice_without_fill_or_inset() {
        let period = [90, 52];
        let origin = [-40, -40];
        let [w, h] = [130, 120];
        let pixels = mask(
            Some(&Scene::demo()),
            Style {
                period,
                stroke: 1.35,
                mode: Mode::Detail,
            },
            origin,
            [w, h],
            owner,
        );
        let at = |x: i64, y: i64| pixels[(y - origin[1]) as usize * w + (x - origin[0]) as usize];
        let palette = ink::Palette::Tasks([221; 3]);
        let (rgb, alpha) = palette.rgba(at(0, -26));
        assert_eq!(rgb, ink::TEAL);
        assert!(alpha > 100);
        assert_eq!(at(0, -23), 0, "no inset edge");
        assert_eq!(at(0, 0), 0, "no fill or graph in the map patch");
        assert_eq!(palette.rgba(at(22, 12)).0, ink::TEAL);
        // The blocked Delta cell wins on the shared edge in either direction.
        assert_eq!(
            detail_edge(&Scene::demo(), 6, 0, 0, owner),
            Line::Outline(TaskState::Blocked)
        );
        assert_eq!(
            detail_edge(&Scene::demo(), 7, 0, 3, owner),
            Line::Outline(TaskState::Blocked)
        );
        assert_eq!(detail_edge(&Scene::demo(), 100, 100, 0, owner), Line::Grid);
    }

    #[test]
    fn pause_bars_stay_separate_and_clip_without_shifting() {
        for [rx, ry] in [[11.0, 9.5], [30.0, 26.0]] {
            let mut full = vec![0; 60 * 60];
            paint_pause(&mut full, 60, [-30, -30], [0.0, 0.0], [rx, ry]);
            let (y, row) = full
                .chunks_exact(60)
                .enumerate()
                .find(|(_, row)| row.contains(&ink::pause_mark()))
                .unwrap();
            let bars: Vec<_> = row
                .iter()
                .enumerate()
                .filter_map(|(x, &ink)| (ink == ink::pause_mark()).then_some(x))
                .collect();
            let gaps: Vec<_> = bars
                .windows(2)
                .filter(|pair| pair[1] - pair[0] > 1)
                .collect();
            assert_eq!(gaps.len(), 1);
            assert!(gaps[0][1] - gaps[0][0] >= 3);
            let left = gaps[0][0] + 1;
            let mut clipped = [0; 15];
            paint_pause(
                &mut clipped,
                15,
                [left as i64 - 30, y as i64 - 30],
                [0.0, 0.0],
                [rx, ry],
            );
            assert_eq!(clipped, row[left..left + 15]);
        }
        let mut too_small = [0; 20 * 20];
        paint_pause(&mut too_small, 20, [-10, -10], [0.0, 0.0], [7.0, 6.0]);
        assert!(too_small.iter().all(|&index| index == 0));
    }
}
