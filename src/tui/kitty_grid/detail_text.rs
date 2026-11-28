//! Small, native-pixel text sprites shared by all workflow layouts.
use super::display::{Viewport, transmit};
use super::ink::{Palette, dim_alpha};
use super::scene::{COUNT, Scene, TERRITORIES};
use std::io::{self, Write};

pub(super) const IMAGE: u32 = 370299;
const CAPTIONS: [&str; 4] = ["SET", "RUN", "CHK", "END"];
const COLUMNS: usize = 8;
const MAX_TITLE: usize = 12;
const TILE: [usize; 2] = [MAX_TITLE * 7, 11];
const TASK_COUNT: usize = {
    let mut n = 0;
    let mut i = 0;
    while i < COUNT {
        n += TERRITORIES[i].cells.len();
        i += 1;
    }
    n
};
const WIDTH: usize = COLUMNS * TILE[0];
const BANK_HEIGHT: usize = (CAPTIONS.len() + COUNT + TASK_COUNT).div_ceil(COLUMNS) * TILE[1];
pub(super) const DECODED_BYTES: usize = 4 * WIDTH * BANK_HEIGHT * 2;

fn bank_height(scene: &Scene) -> usize {
    (CAPTIONS.len() + scene.projects.len() + scene.tasks().count()).div_ceil(COLUMNS) * TILE[1]
}

pub(super) fn extra_bytes(scene: &Scene) -> usize {
    (8 * WIDTH * bank_height(scene)).saturating_sub(DECODED_BYTES)
}

#[derive(Clone, Copy)]
pub(super) enum Caption {
    Set,
    Run,
    Check,
    End,
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Caption(Caption),
    Project(usize),
    Task(usize),
}

impl Kind {
    fn index(self, projects: usize) -> usize {
        match self {
            Self::Caption(caption) => caption as usize,
            Self::Project(project) => CAPTIONS.len() + project,
            Self::Task(task) => CAPTIONS.len() + projects + task,
        }
    }

    fn opacity(self) -> u8 {
        match self {
            Self::Caption(_) => 190,
            Self::Project(_) => 150,
            Self::Task(_) => 240,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Face {
    wide: bool,
    projects: usize,
    bank_height: usize,
}

impl Face {
    pub fn for_scene(view: Viewport, scene: &Scene) -> Self {
        Self {
            wide: view.pixels()[1] / u32::from(view.cells()[1]) >= 24,
            projects: scene.projects.len(),
            bank_height: bank_height(scene),
        }
    }

    fn glyph_size(self, kind: Kind) -> [usize; 2] {
        [
            if self.wide { 6 } else { 5 },
            (if self.wide { 9 } else { 7 }) + 2 * usize::from(matches!(kind, Kind::Task(_))),
        ]
    }

    pub fn source(self, kind: Kind, text: &str, dim: bool) -> [usize; 4] {
        let [w, h] = self.glyph_size(kind);
        let index = kind.index(self.projects);
        [
            (index % COLUMNS) * TILE[0],
            (index / COLUMNS) * TILE[1] + usize::from(dim) * self.bank_height,
            text.len() * (w + 1) - 1,
            h,
        ]
    }

    pub fn upload(self, out: &mut impl Write, color: [u8; 3], scene: &Scene) -> io::Result<()> {
        let mut pixels = vec![0; WIDTH * self.bank_height * 2];
        for (caption, text) in [Caption::Set, Caption::Run, Caption::Check, Caption::End]
            .into_iter()
            .zip(CAPTIONS)
        {
            self.paint(&mut pixels, Kind::Caption(caption), text);
        }
        for (project, territory) in scene.projects.iter().enumerate() {
            self.paint(&mut pixels, Kind::Project(project), &territory.name);
        }
        for (task, text) in scene
            .projects
            .iter()
            .flat_map(|t| t.tasks.iter().map(|tile| &tile.caption))
            .enumerate()
        {
            self.paint(&mut pixels, Kind::Task(task), text);
        }
        transmit(
            out,
            IMAGE,
            WIDTH,
            self.bank_height * 2,
            &pixels,
            Palette::Mono(color),
        )
    }

    fn paint(self, pixels: &mut [u8], kind: Kind, text: &str) {
        let [left, top, _, _] = self.source(kind, text, false);
        let [w, h] = self.glyph_size(kind);
        for (letter, byte) in text.bytes().enumerate() {
            let rows = glyph(byte.to_ascii_uppercase());
            for y in 0..h {
                let mask = rows[y * 7 / h];
                for x in 0..w {
                    if mask & (1 << (4 - x * 5 / w)) != 0 {
                        let index = (top + y) * WIDTH + left + letter * (w + 1) + x;
                        let alpha = kind.opacity();
                        pixels[index] = alpha;
                        pixels[index + WIDTH * self.bank_height] = dim_alpha(alpha);
                    }
                }
            }
        }
    }
}

impl Caption {
    pub fn text(self) -> &'static str {
        CAPTIONS[self as usize]
    }
}

fn glyph(c: u8) -> [u8; 7] {
    match c {
        b'A' => [14, 17, 17, 31, 17, 17, 17],
        b'B' => [30, 17, 17, 30, 17, 17, 30],
        b'C' => [14, 17, 16, 16, 16, 17, 14],
        b'D' => [30, 17, 17, 17, 17, 17, 30],
        b'E' => [31, 16, 16, 30, 16, 16, 31],
        b'F' => [31, 16, 16, 30, 16, 16, 16],
        b'G' => [14, 17, 16, 23, 17, 17, 15],
        b'H' => [17, 17, 17, 31, 17, 17, 17],
        b'I' => [14, 4, 4, 4, 4, 4, 14],
        b'J' => [7, 2, 2, 2, 18, 18, 12],
        b'K' => [17, 18, 20, 24, 20, 18, 17],
        b'L' => [16, 16, 16, 16, 16, 16, 31],
        b'M' => [17, 27, 21, 21, 17, 17, 17],
        b'N' => [17, 25, 25, 21, 19, 19, 17],
        b'O' => [14, 17, 17, 17, 17, 17, 14],
        b'P' => [30, 17, 17, 30, 16, 16, 16],
        b'Q' => [14, 17, 17, 17, 21, 18, 13],
        b'R' => [30, 17, 17, 30, 20, 18, 17],
        b'S' => [15, 16, 16, 14, 1, 1, 30],
        b'T' => [31, 4, 4, 4, 4, 4, 4],
        b'U' => [17, 17, 17, 17, 17, 17, 14],
        b'V' => [17, 17, 17, 17, 17, 10, 4],
        b'W' => [17, 17, 17, 21, 21, 27, 17],
        b'X' => [17, 17, 10, 4, 10, 17, 17],
        b'Y' => [17, 17, 10, 4, 4, 4, 4],
        b'Z' => [31, 1, 2, 4, 8, 16, 31],
        b'0' => [14, 17, 19, 21, 25, 17, 14],
        b'1' => [4, 12, 4, 4, 4, 4, 14],
        b'2' => [14, 17, 1, 2, 4, 8, 31],
        b'3' => [30, 1, 1, 14, 1, 1, 30],
        b'4' => [2, 6, 10, 18, 31, 2, 2],
        b'5' => [31, 16, 16, 30, 1, 1, 30],
        b'6' => [14, 16, 16, 30, 17, 17, 14],
        b'7' => [31, 1, 2, 4, 8, 8, 8],
        b'8' => [14, 17, 17, 14, 17, 17, 14],
        b'9' => [14, 17, 17, 15, 1, 1, 14],
        b'-' => [0, 0, 0, 31, 0, 0, 0],
        _ => [0; 7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_task_has_a_title_in_the_native_face() {
        for territory in &TERRITORIES {
            assert_eq!(
                territory.titles.len(),
                territory.cells.len(),
                "{}",
                territory.name
            );
            for text in territory.titles {
                assert!(!text.is_empty() && text.len() <= MAX_TITLE);
                assert!(text.bytes().all(|c| c == b' ' || glyph(c) != [0; 7]));
            }
        }
        for wide in [false, true] {
            let face = Face {
                wide,
                projects: COUNT,
                bank_height: BANK_HEIGHT,
            };
            let mut pixels = vec![0; WIDTH * BANK_HEIGHT * 2];
            face.paint(&mut pixels, Kind::Task(0), "PLAN ROUTE");
            let [x, y, w, h] = face.source(Kind::Task(0), "PLAN ROUTE", false);
            let rows = &pixels[y * WIDTH..][..h * WIDTH];
            assert!(
                rows.chunks_exact(WIDTH)
                    .all(|row| row[x..x + w].contains(&240))
            );
            assert!(rows.chunks_exact(WIDTH).all(|row| row[x + w] == 0));
        }
    }
}
