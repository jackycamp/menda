//! Update running task marks independently of the retained map textures.
use super::atlas::Frame;
use super::display::{Viewport, transmit};
use super::ink::{Palette, TEAL};
use super::scene::running_tasks;
use std::io::{self, Write};
use std::time::Duration;

pub(super) const ID: u32 = 370296;
pub(super) const TICK: Duration = Duration::from_millis(100);
const SIDE: usize = 7;
const PHASES: usize = 6;

pub(super) fn phase(elapsed: Duration) -> usize {
    let tick = (elapsed.as_millis() / TICK.as_millis()) % (2 * PHASES) as u128;
    let tick = tick as usize;
    tick.min(2 * PHASES - 1 - tick)
}

fn sprite() -> [u8; SIDE * SIDE * PHASES] {
    let mut pixels = [0; SIDE * SIDE * PHASES];
    for phase in 0..PHASES {
        let radius = 1.55 + phase as f64 * 0.34;
        let opacity = 122.0 + phase as f64 * 8.0;
        for y in 0..SIDE {
            for x in 0..SIDE {
                let distance = (x as f64 - 3.0).hypot(y as f64 - 3.0);
                let fade = (1.0 - distance / radius).clamp(0.0, 1.0);
                pixels[y * SIDE * PHASES + phase * SIDE + x] =
                    (opacity * fade.sqrt()).round() as u8;
            }
        }
    }
    pixels
}

type Mark = [u64; 4];

#[derive(Default)]
pub(super) struct Pulse {
    uploaded: bool,
    positions: Vec<Option<Mark>>,
    phase: usize,
}

impl Pulse {
    pub fn load(&mut self, out: &mut impl Write) -> io::Result<()> {
        if !self.uploaded {
            transmit(out, ID, SIDE * PHASES, SIDE, &sprite(), Palette::Mono(TEAL))?;
            self.uploaded = true;
        }
        Ok(())
    }

    pub fn update(
        &mut self,
        out: &mut impl Write,
        view: Viewport,
        frame: &Frame,
        phase: usize,
    ) -> io::Result<()> {
        let positions: Vec<_> = running_tasks()
            .map(|cell| {
                if frame.detail() {
                    None
                } else {
                    project(view, frame, cell)
                }
            })
            .collect();
        for (i, &position) in positions.iter().enumerate() {
            let previous = self.positions.get(i).copied().flatten();
            match position {
                Some(mark) if position != previous || phase != self.phase => {
                    put(out, i + 1, mark, phase)?;
                }
                None if previous.is_some() => {
                    let id = i + 1;
                    write!(out, "\x1b_Ga=d,d=i,i={ID},p={id},q=2\x1b\\")?;
                }
                _ => {}
            }
        }
        self.positions = positions;
        self.phase = phase;
        Ok(())
    }

    pub fn tick(&mut self, out: &mut impl Write, phase: usize) -> io::Result<()> {
        if self.phase == phase || !self.positions.iter().any(Option::is_some) {
            return Ok(());
        }
        out.write_all(b"\x1b[?2026h")?;
        for (i, &mark) in self.positions.iter().enumerate() {
            if let Some(mark) = mark {
                put(out, i + 1, mark, phase)?;
            }
        }
        self.phase = phase;
        out.write_all(b"\x1b[?2026l")?;
        out.flush()
    }
}

fn project(view: Viewport, frame: &Frame, (q, r): (i32, i32)) -> Option<Mark> {
    let world = [
        f64::from(q) * 1.5 + 0.32,
        f64::from(2 * r + q) * 3.0_f64.sqrt() / 2.0 - 0.36,
    ];
    let size = view.pixels();
    let cells = view.cells();
    let [x, y] = [0, 1].map(|i| {
        let center = frame.cell(i, world[i]) * f64::from(size[i]) / f64::from(cells[i]);
        center.round() as i64 - (SIDE / 2) as i64
    });
    if x < 0
        || y < 0
        || x + SIDE as i64 > i64::from(size[0])
        || y + SIDE as i64 > i64::from(size[1])
    {
        return None;
    }
    Some(view.anchor(x as u32, y as u32))
}

fn put(out: &mut impl Write, id: usize, [col, row, x, y]: Mark, phase: usize) -> io::Result<()> {
    let src = phase * SIDE;
    write!(
        out,
        "\x1b[{row};{col}H\x1b_Ga=p,i={ID},p={id},x={src},y=0,w={SIDE},h={SIDE},X={x},Y={y},z=-1,C=1,q=2\x1b\\"
    )
}
