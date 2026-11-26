//! Native-size Kitty placements, clipped equally in source and screen pixels.
use super::display::Viewport;
use std::io::{self, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Sprite {
    pub source: [usize; 4],
    pub at: [u32; 2],
}

impl Sprite {
    pub fn clip(view: [u32; 2], [x, y, w, h]: [usize; 4], origin: [i64; 2]) -> Option<Self> {
        let size = [w, h];
        let first = origin.map(|p| p.max(0));
        let last = [0, 1].map(|i| (origin[i] + size[i] as i64).min(i64::from(view[i])));
        if (0..2).any(|i| first[i] >= last[i]) {
            return None;
        }
        Some(Self {
            source: [
                x + (first[0] - origin[0]) as usize,
                y + (first[1] - origin[1]) as usize,
                (last[0] - first[0]) as usize,
                (last[1] - first[1]) as usize,
            ],
            at: first.map(|px| px as u32),
        })
    }

    pub fn put(
        self,
        out: &mut impl Write,
        view: Viewport,
        image: u32,
        id: usize,
        z: i32,
    ) -> io::Result<()> {
        let [x, y, w, h] = self.source;
        let [col, row, dx, dy] = view.anchor(self.at[0], self.at[1]);
        write!(
            out,
            "\x1b[{row};{col}H\x1b_Ga=p,i={image},p={id},x={x},y={y},w={w},h={h},X={dx},Y={dy},z={z},C=1,q=2\x1b\\"
        )
    }
}

pub(super) fn remove(out: &mut impl Write, image: u32, id: usize) -> io::Result<()> {
    write!(out, "\x1b_Ga=d,d=i,i={image},p={id},q=2\x1b\\")
}

pub(super) fn free_image(out: &mut impl Write, image: u32) -> io::Result<()> {
    write!(out, "\x1b_Ga=d,d=I,i={image},q=2\x1b\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipping_keeps_the_source_and_screen_at_native_scale() {
        let clipped = Sprite::clip([100, 160], [480, 0, 120, 84], [-10, 113]).unwrap();
        assert_eq!(clipped.at, [0, 113]);
        assert_eq!(clipped.source, [490, 0, 100, 47]);
    }
}
