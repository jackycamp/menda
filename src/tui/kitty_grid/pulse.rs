//! Update running task marks independently of the retained map textures.
use super::atlas::Frame;
use super::detail::RunningNodes;
use super::display::{Viewport, transmit};
use super::focus::Focus;
use super::ink::{Palette, TEAL};
use super::sprite::{self, Sprite};
use std::io::{self, Write};
use std::time::Duration;

pub(super) const ID: u32 = 370296;
pub(super) const TICK: Duration = Duration::from_millis(100);
const DOT: usize = 7;
const HALO: usize = 41;
const PHASES: usize = 6;
const WIDTH: usize = HALO * PHASES;
const HEIGHT: usize = DOT + HALO;

pub(super) fn phase(elapsed: Duration) -> usize {
    let tick = (elapsed.as_millis() / TICK.as_millis()) % (2 * PHASES) as u128;
    let tick = tick as usize;
    tick.min(2 * PHASES - 1 - tick)
}

fn pixels() -> [u8; WIDTH * HEIGHT] {
    let mut pixels = [0; WIDTH * HEIGHT];
    for phase in 0..PHASES {
        let radius = 1.55 + phase as f64 * 0.34;
        let opacity = 122.0 + phase as f64 * 8.0;
        for y in 0..DOT {
            for x in 0..DOT {
                let distance = (x as f64 - 3.0).hypot(y as f64 - 3.0);
                let fade = (1.0 - distance / radius).clamp(0.0, 1.0);
                pixels[y * WIDTH + phase * DOT + x] = (opacity * fade.sqrt()).round() as u8;
            }
        }
        let radius = 13.75 + phase as f64 * 0.58;
        let opacity = 27.0 + phase as f64 * 6.5;
        for y in 0..HALO {
            for x in 0..HALO {
                let distance = (x as f64 - 20.0).hypot(y as f64 - 20.0);
                let ring = (-0.5 * ((distance - radius) / 1.5).powi(2)).exp();
                let feather = ((20.0 - distance) / 1.7).clamp(0.0, 1.0);
                pixels[(DOT + y) * WIDTH + phase * HALO + x] =
                    (opacity * ring * feather).round() as u8;
            }
        }
    }
    pixels
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Dot(Sprite),
    Halo(Sprite),
    LiveDot(Sprite),
}

impl Mark {
    fn halo(view: Viewport, center: [i64; 2]) -> Option<Self> {
        let origin = center.map(|p| p - (HALO / 2) as i64);
        Sprite::clip(view.pixels(), [0, DOT, HALO, HALO], origin).map(Self::Halo)
    }

    fn dot(view: Viewport, frame: &Frame, (q, r): (i32, i32)) -> Option<Self> {
        let world = [
            f64::from(q) * 1.5 + 0.32,
            f64::from(2 * r + q) * 3.0_f64.sqrt() / 2.0 - 0.36,
        ];
        let size = view.pixels();
        let cells = view.cells();
        let [x, y] = [0, 1].map(|i| {
            let center = frame.cell(i, world[i]) * f64::from(size[i]) / f64::from(cells[i]);
            center.round() as i64 - (DOT / 2) as i64
        });
        // Keep the existing overview mark's all-or-nothing clipping.
        if x < 0
            || y < 0
            || x + DOT as i64 > i64::from(size[0])
            || y + DOT as i64 > i64::from(size[1])
        {
            return None;
        }
        Sprite::clip(size, [0, 0, DOT, DOT], [x, y]).map(if frame.scene.demo {
            Self::Dot
        } else {
            Self::LiveDot
        })
    }

    fn put(self, out: &mut impl Write, view: Viewport, id: usize, phase: usize) -> io::Result<()> {
        let (mut sprite, stride, z) = match self {
            Self::Dot(sprite) => (sprite, DOT, -1),
            Self::LiveDot(sprite) => (sprite, DOT, super::display::LIVE_MAP_Z + 1),
            Self::Halo(sprite) => (sprite, HALO, -2),
        };
        sprite.source[0] += phase * stride;
        sprite.put(out, view, ID, id, z)
    }
}

#[derive(Default)]
pub(super) struct Pulse {
    uploaded: bool,
    positions: Vec<Option<Mark>>,
    view: Option<Viewport>,
    phase: usize,
}

impl Pulse {
    pub fn load(&mut self, out: &mut impl Write) -> io::Result<()> {
        if !self.uploaded {
            transmit(out, ID, WIDTH, HEIGHT, &pixels(), Palette::Mono(TEAL))?;
            self.uploaded = true;
        }
        Ok(())
    }

    pub fn update(
        &mut self,
        out: &mut impl Write,
        view: Viewport,
        frame: &Frame,
        running: &RunningNodes,
        phase: usize,
        focus: Focus,
    ) -> io::Result<()> {
        let positions: Vec<_> = frame
            .scene
            .running()
            .into_iter()
            .map(|cell| {
                if frame.detail() && frame.scene.demo {
                    running
                        .iter()
                        .find(|&&(at, _)| at == cell)
                        .and_then(|&(_, center)| Mark::halo(view, center))
                } else if focus.cell_dim(cell, &frame.scene) {
                    None
                } else {
                    Mark::dot(view, frame, cell)
                }
            })
            .collect();
        for (i, &position) in positions.iter().enumerate() {
            let previous = self.positions.get(i).copied().flatten();
            match position {
                Some(mark)
                    if position != previous || phase != self.phase || self.view != Some(view) =>
                {
                    mark.put(out, view, i + 1, phase)?;
                }
                None if previous.is_some() => sprite::remove(out, ID, i + 1)?,
                _ => {}
            }
        }
        for i in positions.len()..self.positions.len() {
            if self.positions[i].is_some() {
                sprite::remove(out, ID, i + 1)?;
            }
        }
        self.positions = positions;
        self.view = Some(view);
        self.phase = phase;
        Ok(())
    }

    pub fn tick(&mut self, out: &mut impl Write, phase: usize) -> io::Result<()> {
        let Some(view) = self
            .view
            .filter(|_| self.phase != phase && self.positions.iter().any(Option::is_some))
        else {
            return Ok(());
        };
        out.write_all(b"\x1b[?2026h")?;
        for (i, &mark) in self.positions.iter().enumerate() {
            if let Some(mark) = mark {
                mark.put(out, view, i + 1, phase)?;
            }
        }
        self.phase = phase;
        out.write_all(b"\x1b[?2026l")?;
        out.flush()
    }
}
