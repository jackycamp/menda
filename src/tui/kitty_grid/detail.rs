//! Raster geometry for the close-zoom task outlines and example workflow graphs.
use super::ink::{self, Line};
use super::island;
use super::scene::{BRANCH_TASK, TaskState};
use crate::tui::spatial::HEX_VERTICES;
use std::ops::Range;

type Point = [f64; 2];
const INSET: f64 = 0.88;
const NODE: Point = [0.145, 0.17];
const GLYPH_UNIT: f64 = 0.017;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Overview,
    Detail,
}

impl Mode {
    pub fn from_min_radius([rx, ry]: Point) -> Self {
        if 2.0 * (rx * NODE[0]).min(ry * NODE[1]) >= 24.0 && 7.0 * ry * GLYPH_UNIT >= 8.0 {
            Self::Detail
        } else {
            Self::Overview
        }
    }
}

#[derive(Clone, Copy)]
enum Step {
    NotStarted,
    Done,
    Running,
    Paused,
    Blocked,
}

impl Step {
    fn ink(self) -> (Line, f64) {
        let (state, strength) = match self {
            Self::NotStarted => (TaskState::NotStarted, 0.57),
            Self::Done => (TaskState::NotStarted, 0.93),
            Self::Running => (TaskState::Running, 1.0),
            Self::Paused => (TaskState::Paused, 0.74),
            Self::Blocked => (TaskState::Blocked, 1.0),
        };
        (Line::Outline(state), strength)
    }
}

struct Node {
    at: Point,
    caption: Point,
    title: &'static [u8; 3],
    state: Step,
}

pub(super) fn paint(
    pixels: &mut [u8],
    width: usize,
    origin: [i64; 2],
    period: [usize; 2],
    stroke: f64,
    (q, r): (i32, i32),
    state: TaskState,
) {
    let rx = period[0] as f64 / 3.0;
    let ry = period[1] as f64 / 2.0;
    let mut canvas = Canvas {
        pixels,
        width,
        origin,
        center: [
            f64::from(q) * period[0] as f64 / 2.0,
            f64::from(2 * r + q) * ry,
        ],
        radii: [rx, ry],
        stroke,
    };
    canvas.outline(state);
    if (q, r) == BRANCH_TASK {
        // Offset both branch nodes vertically so the crosshair lies between them.
        let nodes = [
            Node {
                at: [-0.53, 0.04],
                caption: [-0.53, 0.30],
                title: b"SET",
                state: Step::Done,
            },
            Node {
                at: [0.0, -0.29],
                caption: [0.38, -0.29],
                title: b"RUN",
                state: Step::Running,
            },
            Node {
                at: [0.0, 0.35],
                caption: [0.0, 0.61],
                title: b"CHK",
                state: Step::Paused,
            },
            Node {
                at: [0.53, 0.04],
                caption: [0.53, 0.30],
                title: b"END",
                state: Step::NotStarted,
            },
        ];
        canvas.graph(&nodes, &[[0, 1], [0, 2], [1, 3], [2, 3]]);
    } else {
        let (first, middle) = match state {
            TaskState::NotStarted => (Step::NotStarted, Step::NotStarted),
            TaskState::Running => (Step::Done, Step::Running),
            TaskState::Paused => (Step::Done, Step::Paused),
            TaskState::Blocked => (Step::Done, Step::Blocked),
        };
        let nodes = [
            Node {
                at: [-0.53, 0.04],
                caption: [-0.53, 0.30],
                title: b"SET",
                state: first,
            },
            Node {
                at: [0.0, 0.04],
                caption: [0.0, 0.30],
                title: b"RUN",
                state: middle,
            },
            Node {
                at: [0.53, 0.04],
                caption: [0.53, 0.30],
                title: b"END",
                state: Step::NotStarted,
            },
        ];
        canvas.graph(&nodes, &[[0, 1], [1, 2]]);
    }
}

struct Canvas<'a> {
    pixels: &'a mut [u8],
    width: usize,
    origin: [i64; 2],
    center: Point,
    radii: Point,
    stroke: f64,
}

impl Canvas<'_> {
    fn source(&self, [x, y]: Point) -> Point {
        [
            self.center[0] + x * self.radii[0],
            self.center[1] + y * self.radii[1],
        ]
    }

    fn span(&self, axis: usize, a: f64, b: f64) -> Range<usize> {
        let extent = [self.width, self.pixels.len() / self.width][axis];
        let clip = |p: f64| ((p - self.origin[axis] as f64 - 0.5).ceil() as usize).min(extent);
        clip(a)..clip(b)
    }

    fn segment(&mut self, points: [Point; 2], style: (Line, f64), weight: f64) {
        let endpoints = points.map(|p| {
            let [x, y] = self.source(p);
            (x, y)
        });
        island::line(
            self.pixels,
            self.width,
            self.origin,
            endpoints,
            self.stroke.max(0.65) * weight,
            |coverage| style.0.sample(coverage * style.1),
        );
    }

    fn outline(&mut self, state: TaskState) {
        let corners = HEX_VERTICES.map(|(x, y)| [f64::from(x) * INSET / 2.0, f64::from(y) * INSET]);
        let strength = match state {
            TaskState::NotStarted => 0.68,
            TaskState::Paused => 0.87,
            _ => 1.0,
        };
        let style = (Line::Outline(state), strength);
        for i in 0..6 {
            let [a, b] = [corners[i], corners[(i + 1) % 6]];
            if state == TaskState::Paused {
                for n in 0..4 {
                    let t = f64::from(n) / 4.0;
                    self.segment([mix(a, b, t + 0.025), mix(a, b, t + 0.19)], style, 1.32);
                }
            } else {
                self.segment([a, b], style, 1.32);
            }
        }
    }

    fn graph(&mut self, nodes: &[Node], links: &[[usize; 2]]) {
        for &[from, to] in links {
            let (a, b) = (nodes[from].at, nodes[to].at);
            let trim = ((b[0] - a[0]) / NODE[0])
                .hypot((b[1] - a[1]) / NODE[1])
                .recip();
            let style = (Line::Outline(TaskState::NotStarted), 0.52);
            self.segment([mix(a, b, trim), mix(a, b, 1.0 - trim)], style, 1.05);
        }
        for node in nodes {
            let style = node.state.ink();
            self.ring(node.at, style);
            self.symbol(node, style);
            self.caption(node.caption, node.title);
        }
    }

    fn ring(&mut self, at: Point, style: (Line, f64)) {
        let [cx, cy] = self.source(at);
        let [rx, ry] = [self.radii[0] * NODE[0], self.radii[1] * NODE[1]];
        let reach = (self.stroke.max(0.65) * 1.2 + 1.0) / 2.0;
        let xs = self.span(0, cx - rx - reach, cx + rx + reach);
        let ys = self.span(1, cy - ry - reach, cy + ry + reach);
        for y in ys {
            for x in xs.clone() {
                let dx = ((self.origin[0] + x as i64) as f64 + 0.5 - cx) / rx;
                let dy = ((self.origin[1] + y as i64) as f64 + 0.5 - cy) / ry;
                let distance = (dx.hypot(dy) - 1.0).abs() * rx.min(ry);
                let coverage = (reach - distance).clamp(0.0, 1.0) * style.1;
                ink::plot(
                    &mut self.pixels[y * self.width + x],
                    style.0.sample(coverage),
                );
            }
        }
    }

    fn symbol(&mut self, node: &Node, style: (Line, f64)) {
        let strokes: &[[Point; 2]] = match node.state {
            Step::NotStarted => &[],
            Step::Done => &[
                [[-0.067, 0.0], [-0.02, 0.048]],
                [[-0.02, 0.048], [0.069, -0.055]],
            ],
            Step::Running => &[
                [[-0.047, -0.061], [-0.047, 0.061]],
                [[-0.047, 0.061], [0.061, 0.0]],
                [[0.061, 0.0], [-0.047, -0.061]],
            ],
            Step::Paused => &[
                [[-0.029, -0.058], [-0.029, 0.058]],
                [[0.029, -0.058], [0.029, 0.058]],
            ],
            Step::Blocked => &[[[0.0, -0.069], [0.0, 0.018]], [[0.0, 0.065], [0.0, 0.065]]],
        };
        for &stroke in strokes {
            self.segment(
                stroke.map(|p| [node.at[0] + p[0], node.at[1] + p[1]]),
                style,
                1.48,
            );
        }
    }

    fn caption(&mut self, at: Point, text: &[u8; 3]) {
        let [cx, cy] = self.source(at);
        let unit = (self.radii[1] * GLYPH_UNIT).round().max(1.0);
        if 17.0 * unit > self.radii[0] * 0.44 {
            return;
        }
        let ink = Line::Outline(TaskState::NotStarted).sample(0.83);
        // Three five-column glyphs and two one-column gaps.
        let left = cx - 8.5 * unit;
        let top = cy - 3.5 * unit;
        for (i, &letter) in text.iter().enumerate() {
            for (y, row) in glyph(letter).into_iter().enumerate() {
                for x in 0..5 {
                    if row & (1 << (4 - x)) == 0 {
                        continue;
                    }
                    let x0 = left + (6 * i + x) as f64 * unit;
                    let y0 = top + y as f64 * unit;
                    for yy in self.span(1, y0, y0 + unit) {
                        for xx in self.span(0, x0, x0 + unit) {
                            ink::plot(&mut self.pixels[yy * self.width + xx], ink);
                        }
                    }
                }
            }
        }
    }
}

fn mix(a: Point, b: Point, t: f64) -> Point {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn glyph(letter: u8) -> [u8; 7] {
    match letter {
        b'C' => [14, 17, 16, 16, 16, 17, 14],
        b'D' => [30, 17, 17, 17, 17, 17, 30],
        b'E' => [31, 16, 16, 30, 16, 16, 31],
        b'H' => [17, 17, 17, 31, 17, 17, 17],
        b'K' => [17, 18, 20, 24, 20, 18, 17],
        b'N' => [17, 25, 25, 21, 19, 19, 17],
        b'R' => [30, 17, 17, 30, 20, 18, 17],
        b'S' => [15, 16, 16, 14, 1, 1, 30],
        b'T' => [31, 4, 4, 4, 4, 4, 4],
        b'U' => [17, 17, 17, 17, 17, 17, 14],
        _ => [0; 7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::kitty_grid::ink::Palette;

    #[test]
    fn offset_branch_has_readable_caption_and_leaves_the_crosshair_clear() {
        for period in [[156, 90], [252, 146]] {
            let width = period[0];
            let height = period[1];
            let [rx, ry] = [width as f64 / 3.0, height as f64 / 2.0];
            let origin = [-(width as i64) / 2, -(height as i64) / 2];
            let mut pixels = vec![0; width * height];
            paint(
                &mut pixels,
                width,
                origin,
                period,
                1.1,
                (0, 0),
                TaskState::Running,
            );
            // Convert a 9-pixel screen crosshair plus rounding reserve to source texels.
            let half = (rx * 5.0 / 84.0).ceil() as i64;
            for y in -half..=half {
                for x in -half..=half {
                    let at = (y - origin[1]) as usize * width + (x - origin[0]) as usize;
                    assert_eq!(pixels[at], 0, "diagram under crosshair at {x},{y}");
                }
            }
            let palette = Palette::Tasks([221; 3]);
            let center = [-0.53 * rx, 0.30 * ry];
            let unit = (ry * GLYPH_UNIT).round().max(1.0);
            let left = (center[0] - 8.5 * unit - origin[0] as f64 - 0.5).ceil() as usize;
            let top = (center[1] - 3.5 * unit - origin[1] as f64 - 0.5).ceil() as usize;
            // SET's first row includes a blank first column, then four lit columns.
            assert_eq!(pixels[top * width + left], 0);
            for x in 1..=4 {
                assert!(
                    palette
                        .rgba(pixels[top * width + left + x * unit as usize])
                        .1
                        > 100
                );
            }
        }
    }
    #[test]
    fn paused_outline_is_dashed_but_not_started_is_solid() {
        let period = [252, 146];
        let [width, height] = period;
        let origin = [0, 0];
        let draw = |state| {
            let mut pixels = vec![0; width * height];
            paint(&mut pixels, width, origin, period, 1.1, (1, 0), state);
            pixels
        };
        let paused = draw(TaskState::Paused);
        let idle = draw(TaskState::NotStarted);
        // Upper edge midpoint of (1,0), near the gap between the second and third dash.
        let ink_at = |pixels: &[u8], [x, y]: [usize; 2]| ink::alpha(pixels[y * width + x]);
        let corner_gap = [126, 8];
        assert!(ink_at(&idle, corner_gap) > 0);
        assert_eq!(ink_at(&paused, corner_gap), 0);
    }
}
