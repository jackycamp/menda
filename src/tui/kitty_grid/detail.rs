//! Retained workflow sprites drawn at native terminal pixel size.
use super::atlas::Frame;
use super::display::{Label, Viewport, transmit};
use super::ink::{self, Line, Palette};
use super::island;
use super::scene::{BRANCH_TASK, TERRITORIES, TaskState, task_state};
use std::io::{self, Write};
use std::ops::Range;

type Point = [f64; 2];
const NODE: Point = [0.145, 0.17];
pub(super) const IMAGES: [u32; 2] = [370297, 370298];

struct Profile {
    size: [usize; 2],
    radii: Point,
    row: usize,
}

const PROFILES: [Profile; 3] = [
    Profile {
        size: [120, 84],
        radii: [84.0, 70.0],
        row: 0,
    },
    Profile {
        size: [172, 112],
        radii: [118.0, 96.0],
        row: 84,
    },
    Profile {
        size: [236, 154],
        radii: [164.0, 135.0],
        row: 196,
    },
];
const ATLAS: [usize; 2] = [1180, 350];
pub(super) const DECODED_BYTES: usize = 4 * ATLAS[0] * ATLAS[1];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Overview,
    Detail,
}

impl Mode {
    pub fn from_min_radius([rx, ry]: Point) -> Self {
        // A small native graph and an ordinary caption row need this much room.
        if rx >= 80.0 && ry >= 68.0 {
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

#[derive(Clone, Copy)]
struct Node {
    at: Point,
    title: &'static str,
    state: Step,
    caption_side: bool,
}

#[derive(Clone, Copy)]
enum Shape {
    Chain(TaskState),
    Branch,
}

const SHAPES: [Shape; 5] = [
    Shape::Chain(TaskState::NotStarted),
    Shape::Chain(TaskState::Paused),
    Shape::Chain(TaskState::Running),
    Shape::Chain(TaskState::Blocked),
    Shape::Branch,
];

impl Shape {
    fn index(self) -> usize {
        match self {
            Self::Chain(state) => state as usize,
            Self::Branch => SHAPES.len() - 1,
        }
    }

    fn graph(self) -> ([Node; 4], usize, &'static [[usize; 2]]) {
        let node = |at, title, state| Node {
            at,
            title,
            state,
            caption_side: false,
        };
        if let Self::Branch = self {
            let mut top = node([0.0, -0.29], "RUN", Step::Running);
            top.caption_side = true;
            return (
                [
                    node([-0.53, 0.04], "SET", Step::Done),
                    top,
                    node([0.0, 0.35], "CHK", Step::Paused),
                    node([0.53, 0.04], "END", Step::NotStarted),
                ],
                4,
                &[[0, 1], [0, 2], [1, 3], [2, 3]],
            );
        }
        let Self::Chain(state) = self else {
            unreachable!("branch has its own nodes")
        };
        let (first, middle) = match state {
            TaskState::NotStarted => (Step::NotStarted, Step::NotStarted),
            TaskState::Running => (Step::Done, Step::Running),
            TaskState::Paused => (Step::Done, Step::Paused),
            TaskState::Blocked => (Step::Done, Step::Blocked),
        };
        let end = node([0.53, 0.04], "END", Step::NotStarted);
        (
            [
                node([-0.53, 0.04], "SET", first),
                node([0.0, 0.04], "RUN", middle),
                end,
                end,
            ],
            3,
            &[[0, 1], [1, 2]],
        )
    }
}

pub(super) fn upload(out: &mut impl Write, slot: usize, foreground: [u8; 3]) -> io::Result<()> {
    let [width, height] = ATLAS;
    let mut pixels = vec![0; width * height];
    for profile in &PROFILES {
        let [w, h] = profile.size;
        for shape in SHAPES {
            let mut sprite = vec![0; w * h];
            let (nodes, count, links) = shape.graph();
            Canvas {
                pixels: &mut sprite,
                width: w,
                origin: [0, 0],
                center: [w as f64 / 2.0, h as f64 / 2.0],
                radii: profile.radii,
                stroke: 1.35,
            }
            .graph(&nodes[..count], links);
            let left = shape.index() * w;
            for (y, row) in sprite.chunks_exact(w).enumerate() {
                let start = (profile.row + y) * width + left;
                pixels[start..start + w].copy_from_slice(row);
            }
        }
    }
    transmit(
        out,
        IMAGES[slot],
        width,
        height,
        &pixels,
        Palette::Tasks(foreground),
    )
}

#[derive(Clone, Copy)]
struct Sprite {
    id: usize,
    source: [usize; 4],
    at: [u32; 2],
}

impl Sprite {
    fn put(self, out: &mut impl Write, view: Viewport, slot: usize) -> io::Result<()> {
        let [x, y, w, h] = self.source;
        let [col, row, dx, dy] = view.anchor(self.at[0], self.at[1]);
        let id = self.id;
        let image = IMAGES[slot];
        write!(
            out,
            "\x1b[{row};{col}H\x1b_Ga=p,i={image},p={id},x={x},y={y},w={w},h={h},X={dx},Y={dy},z=-1,C=1,q=2\x1b\\"
        )
    }
}

#[derive(Default)]
pub(super) struct Workflow {
    slot: Option<usize>,
    active: Vec<usize>,
}

impl Workflow {
    pub fn update(
        &mut self,
        out: &mut impl Write,
        view: Viewport,
        frame: &Frame,
        slot: usize,
    ) -> io::Result<Vec<Label>> {
        let mut active = Vec::new();
        let mut captions = Vec::new();
        if let Some(profile) = frame.graph_profile().map(|i| &PROFILES[i]) {
            let cells = TERRITORIES.iter().flat_map(|p| p.cells.iter().copied());
            for (i, cell) in cells.enumerate() {
                let shape = if cell == BRANCH_TASK {
                    Shape::Branch
                } else {
                    Shape::Chain(task_state(cell))
                };
                let projection = Projection::new(view, frame, cell);
                if let Some(sprite) = projection.sprite(profile, shape, i + 1) {
                    sprite.put(out, view, slot)?;
                    active.push(i + 1);
                    let (nodes, count, _) = shape.graph();
                    captions.extend(
                        nodes[..count]
                            .iter()
                            .filter_map(|node| projection.caption(frame, profile, node)),
                    );
                }
            }
        }
        if let Some(old) = self.slot {
            let image = IMAGES[old];
            for &id in &self.active {
                if old != slot || active.binary_search(&id).is_err() {
                    write!(out, "\x1b_Ga=d,d=i,i={image},p={id},q=2\x1b\\")?;
                }
            }
        }
        self.slot = Some(slot);
        self.active = active;
        Ok(captions)
    }
}

struct Projection {
    world: Point,
    center: [i64; 2],
    pixels: [u32; 2],
    cells: [u16; 2],
    cell_pixels: Point,
}

impl Projection {
    fn new(view: Viewport, frame: &Frame, (q, r): (i32, i32)) -> Self {
        let world = [
            1.5 * f64::from(q),
            f64::from(2 * r + q) * 3.0_f64.sqrt() / 2.0,
        ];
        let (pixels, cells) = (view.pixels(), view.cells());
        let cell_pixels = [0, 1].map(|i| f64::from(pixels[i]) / f64::from(cells[i]));
        let center = [0, 1].map(|i| (frame.cell(i, world[i]) * cell_pixels[i]).round() as i64);
        Self {
            world,
            center,
            pixels,
            cells,
            cell_pixels,
        }
    }

    fn sprite(&self, profile: &Profile, shape: Shape, id: usize) -> Option<Sprite> {
        let origin = [0, 1].map(|i| self.center[i] - profile.size[i] as i64 / 2);
        let first = [0, 1].map(|i| origin[i].max(0));
        let last =
            [0, 1].map(|i| (origin[i] + profile.size[i] as i64).min(i64::from(self.pixels[i])));
        if (0..2).any(|i| first[i] >= last[i]) {
            return None;
        }
        Some(Sprite {
            id,
            source: [
                shape.index() * profile.size[0] + (first[0] - origin[0]) as usize,
                profile.row + (first[1] - origin[1]) as usize,
                (last[0] - first[0]) as usize,
                (last[1] - first[1]) as usize,
            ],
            at: first.map(|px| px as u32),
        })
    }

    fn caption(&self, frame: &Frame, profile: &Profile, node: &Node) -> Option<Label> {
        let [x, y] = [0, 1].map(|i| self.center[i] as f64 + node.at[i] * profile.radii[i]);
        let [cw, ch] = self.cell_pixels;
        let letters = node.title.len() as f64;
        let (row, col) = if node.caption_side {
            (
                (y / ch - 0.5).round(),
                ((x + NODE[0] * profile.radii[0] + 4.0) / cw).ceil(),
            )
        } else {
            (
                ((y + NODE[1] * profile.radii[1] + 2.0) / ch).ceil(),
                (x / cw - letters / 2.0).round(),
            )
        };
        if row < 0.0
            || col < 0.0
            || row + 1.0 > f64::from(self.cells[1])
            || col + letters > f64::from(self.cells[0])
        {
            return None;
        }
        let half_y = 3.0_f64.sqrt() / 2.0;
        let dy = ((frame.world(1, row) - self.world[1]).abs())
            .max((frame.world(1, row + 1.0) - self.world[1]).abs())
            / half_y;
        let dx = ((frame.world(0, col) - self.world[0]).abs())
            .max((frame.world(0, col + letters) - self.world[0]).abs());
        if dy > 0.96 || dx + 0.5 * dy > 0.96 {
            return None;
        }
        Some(Label::at(row as u16 + 1, col as u16 + 1, node.title))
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
}

fn mix(a: Point, b: Point, t: f64) -> Point {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_sprite_clips_both_screen_and_source_by_the_same_amount() {
        let projection = Projection {
            world: [0.0; 2],
            center: [50, 155],
            pixels: [100, 160],
            cells: [10, 10],
            cell_pixels: [10.0, 16.0],
        };
        let sprite = projection.sprite(&PROFILES[0], Shape::Branch, 1).unwrap();
        assert_eq!(sprite.at, [0, 113]);
        assert_eq!(sprite.source, [490, 0, 100, 47]);
    }
}
