//! Retained workflow sprites drawn at native terminal pixel size.
use super::atlas::Frame;
use super::detail_text::{self, Caption, Face, Kind};
use super::display::{Viewport, transmit};
use super::focus::{Focus, Task};
use super::ink::{self, Line, Palette};
use super::island;
use super::scene::{BRANCH_TASK, Scene, TaskState};
use super::sprite::{self, Sprite};
use std::io::{self, Write};
use std::ops::Range;
use std::sync::Arc;

type Point = [f64; 2];
const NODE: Point = [0.145, 0.17];
pub(super) const IMAGE: u32 = 370297;

const SIZE: [usize; 2] = [120, 84];
const RADII: Point = [84.0, 70.0];
const ATLAS: [usize; 2] = [SIZE[0] * SHAPES.len(), 2 * SIZE[1]];
pub(super) const DECODED_BYTES: usize = 4 * ATLAS[0] * ATLAS[1];
const TEXT_PER_TASK: usize = 6;

pub(super) type RunningNodes = Vec<((i32, i32), [i64; 2])>;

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
    caption: Caption,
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
        let node = |at, caption, state| Node {
            at,
            caption,
            state,
            caption_side: false,
        };
        if let Self::Branch = self {
            let mut top = node([0.0, -0.34], Caption::Run, Step::Running);
            top.caption_side = true;
            return (
                [
                    node([-0.53, 0.04], Caption::Set, Step::Done),
                    top,
                    node([0.0, 0.35], Caption::Check, Step::Paused),
                    node([0.53, 0.04], Caption::End, Step::NotStarted),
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
        let end = node([0.53, 0.04], Caption::End, Step::NotStarted);
        (
            [
                node([-0.53, 0.04], Caption::Set, first),
                node([0.0, 0.04], Caption::Run, middle),
                end,
                end,
            ],
            3,
            &[[0, 1], [1, 2]],
        )
    }
}

fn upload(out: &mut impl Write, foreground: [u8; 3]) -> io::Result<()> {
    let [width, height] = ATLAS;
    let mut pixels = vec![0; width * height];
    let [w, h] = SIZE;
    for shape in SHAPES {
        let mut sprite = vec![0; w * h];
        let (nodes, count, links) = shape.graph();
        Canvas {
            pixels: &mut sprite,
            width: w,
            origin: [0, 0],
            center: [w as f64 / 2.0, h as f64 / 2.0],
            radii: RADII,
            stroke: 1.35,
        }
        .graph(&nodes[..count], links);
        let left = shape.index() * w;
        for (y, row) in sprite.chunks_exact(w).enumerate() {
            let start = y * width + left;
            for (x, &index) in row.iter().enumerate() {
                pixels[start + x] = ink::graph_index(index, false);
                pixels[start + x + h * width] = ink::graph_index(index, true);
            }
        }
    }
    transmit(
        out,
        IMAGE,
        width,
        height,
        &pixels,
        Palette::Graphs(foreground),
    )
}

#[derive(Default)]
pub(super) struct Workflow {
    graph_color: Option<[u8; 3]>,
    text_style: Option<(Face, [u8; 3], Arc<Scene>)>,
    graphs: Vec<usize>,
    text: Vec<usize>,
}

impl Workflow {
    /// Replace shared assets inside the same synchronized update as their placements.
    pub fn load(
        &mut self,
        out: &mut impl Write,
        view: Viewport,
        color: [u8; 3],
        scene: &Arc<Scene>,
    ) -> io::Result<()> {
        if scene.demo && self.graph_color != Some(color) {
            if self.graph_color.is_some() {
                sprite::free_image(out, IMAGE)?;
                self.graphs.clear();
            }
            upload(out, color)?;
            self.graph_color = Some(color);
        }
        let face = Face::for_scene(view, scene);
        if !self
            .text_style
            .as_ref()
            .is_some_and(|(f, c, s)| *f == face && *c == color && Arc::ptr_eq(s, scene))
        {
            if self.text_style.is_some() {
                sprite::free_image(out, detail_text::IMAGE)?;
                self.text.clear();
            }
            face.upload(out, color, scene)?;
            self.text_style = Some((face, color, Arc::clone(scene)));
        }
        Ok(())
    }

    pub fn update(
        &mut self,
        out: &mut impl Write,
        view: Viewport,
        frame: &Frame,
        focus: Focus,
    ) -> io::Result<RunningNodes> {
        let scene = &frame.scene;
        let mut graphs = Vec::new();
        let mut text = Vec::new();
        let mut running = Vec::new();
        if frame.detail() {
            let face = Face::for_scene(view, scene);
            let mut task = 0;
            for (project, territory) in scene.projects.iter().enumerate() {
                for (ordinal, (&cell, tile)) in
                    territory.cells.iter().zip(&territory.tasks).enumerate()
                {
                    let shape = if cell == BRANCH_TASK {
                        Shape::Branch
                    } else {
                        Shape::Chain(tile.status)
                    };
                    let projection = Projection::new(view, frame, cell);
                    let base = task * TEXT_PER_TASK;
                    task += 1;
                    if !projection.nearby() {
                        continue;
                    }
                    let dim = focus.task_dim(Task { project, ordinal });
                    if scene.demo
                        && let Some(graph) = projection.graph(shape, dim)
                    {
                        graph.put(out, view, IMAGE, task, -1)?;
                        graphs.push(task);
                    }
                    let mut place_text = |id, kind, word, origin, center_x| -> io::Result<()> {
                        let dim = if matches!(kind, Kind::Project(_)) {
                            focus.project_dim(project)
                        } else {
                            dim
                        };
                        let source = face.source(kind, word, dim);
                        if let Some(sprite) = projection.text(frame, source, origin, center_x) {
                            let z = if scene.demo {
                                0
                            } else {
                                super::display::LIVE_MAP_Z + 2
                            };
                            sprite.put(out, view, detail_text::IMAGE, id, z)?;
                            text.push(id);
                        }
                        Ok(())
                    };
                    let [cx, cy] = projection.center;
                    if cell == territory.anchor {
                        place_text(
                            base + 1,
                            Kind::Project(project),
                            &territory.name,
                            [cx, cy - 54],
                            true,
                        )?;
                    }
                    place_text(
                        base + 2,
                        Kind::Task(task - 1),
                        &tile.caption,
                        [cx, cy + if scene.demo { 52 } else { -4 }],
                        true,
                    )?;
                    if !scene.demo {
                        continue;
                    }
                    let (nodes, count, _) = shape.graph();
                    for (i, node) in nodes[..count].iter().enumerate() {
                        let [x, y] = projection.node(node.at);
                        let (origin, center_x) = if node.caption_side {
                            ([x + 16, y - 5], false)
                        } else {
                            ([x, y + 16], true)
                        };
                        place_text(
                            base + i + 3,
                            Kind::Caption(node.caption),
                            node.caption.text(),
                            origin,
                            center_x,
                        )?;
                        if !dim && matches!(node.state, Step::Running) {
                            running.push((cell, [x, y]));
                        }
                    }
                }
            }
        }
        for (image, previous, next) in [
            (IMAGE, &self.graphs, &graphs),
            (detail_text::IMAGE, &self.text, &text),
        ] {
            for &id in previous {
                if next.binary_search(&id).is_err() {
                    sprite::remove(out, image, id)?;
                }
            }
        }
        self.graphs = graphs;
        self.text = text;
        Ok(running)
    }
}

struct Projection {
    world: Point,
    center: [i64; 2],
    pixels: [u32; 2],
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
            cell_pixels,
        }
    }

    fn nearby(&self) -> bool {
        // Includes the graph, kicker, title, and complete halo at both text sizes.
        let [x, y] = self.center;
        x + 60 > 0
            && x - 60 < i64::from(self.pixels[0])
            && y + 64 > 0
            && y - 55 < i64::from(self.pixels[1])
    }

    fn graph(&self, shape: Shape, dim: bool) -> Option<Sprite> {
        let [w, h] = SIZE;
        let origin = [self.center[0] - w as i64 / 2, self.center[1] - h as i64 / 2];
        Sprite::clip(
            self.pixels,
            [shape.index() * w, usize::from(dim) * h, w, h],
            origin,
        )
    }

    fn node(&self, at: Point) -> [i64; 2] {
        [0, 1].map(|i| self.center[i] + (at[i] * RADII[i]).round() as i64)
    }

    fn text(
        &self,
        frame: &Frame,
        source: [usize; 4],
        mut origin: [i64; 2],
        center_x: bool,
    ) -> Option<Sprite> {
        let [_, _, w, h] = source;
        if center_x {
            origin[0] -= w as i64 / 2;
        }
        let [dx, dy] = [0, 1].map(|i| {
            let size = [w, h][i] as i64;
            let distance =
                |p: i64| (frame.world(i, p as f64 / self.cell_pixels[i]) - self.world[i]).abs();
            distance(origin[i]).max(distance(origin[i] + size))
        });
        let dy = dy / (3.0_f64.sqrt() / 2.0);
        if dy > 0.97 || dx + 0.5 * dy > 0.97 {
            return None;
        }
        Sprite::clip(self.pixels, source, origin)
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
