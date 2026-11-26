use super::atlas::{Atlas, Camera};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::{self, Write};

pub(super) const GRID: u32 = 370291;
pub(super) const CROSSHAIR: u32 = GRID + 1;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Viewport {
    rows: u16,
    cols: u16,
    width: u32,
    height: u32,
}

impl Viewport {
    pub fn current() -> io::Result<Self> {
        let size = rustix::termios::tcgetwinsize(io::stdout())?;
        let rows = size.ws_row.max(1);
        let cols = size.ws_col.max(1);
        let width = if size.ws_xpixel == 0 {
            u32::from(cols.saturating_mul(8))
        } else {
            size.ws_xpixel.into()
        };
        let full_height = if size.ws_ypixel == 0 {
            u32::from(rows.saturating_mul(16))
        } else {
            size.ws_ypixel.into()
        };
        let map_rows = u32::from(rows.saturating_sub(1).max(1));
        let height = (u64::from(full_height) * u64::from(map_rows) / u64::from(rows)) as u32;
        Ok(Self {
            rows,
            cols,
            width,
            height: height.max(1),
        })
    }

    fn crosshair(self, out: &mut impl Write) -> io::Result<()> {
        let left = (self.width / 2).saturating_sub(4);
        let top = (self.height / 2).saturating_sub(4);
        let map_rows = u32::from(self.rows.saturating_sub(1).max(1));
        let locate = |pixel: u32, total: u32, cells: u32| {
            let cell = u64::from(pixel) * u64::from(cells) / u64::from(total);
            let offset = u64::from(pixel) - cell * u64::from(total) / u64::from(cells);
            (cell + 1, offset)
        };
        let (row, y) = locate(top, self.height, map_rows);
        let (col, x) = locate(left, self.width, self.cols.into());
        write!(
            out,
            "\x1b[{row};{col}H\x1b_Ga=p,i={CROSSHAIR},p=1,X={x},Y={y},z=1,C=1,q=2\x1b\\"
        )
    }
}

#[derive(Default)]
pub(super) struct Display {
    texture: Option<(Atlas, [u8; 3])>,
    marker: Option<(Viewport, [u8; 3])>,
}

impl Display {
    pub fn frame(
        &mut self,
        out: &mut impl Write,
        view: Viewport,
        camera: Camera,
        color: [u8; 3],
    ) -> io::Result<()> {
        let atlas = Atlas::new(view.width, view.height, camera.zoom);
        if self.texture != Some((atlas, color)) {
            transmit(out, GRID, atlas.width, atlas.height, &atlas.pixels(), color)?;
            self.texture = Some((atlas, color));
        }
        let [x, y, w, h] = atlas.crop(view.width, view.height, camera);
        let cols = view.cols;
        let rows = view.rows.saturating_sub(1).max(1);
        write!(
            out,
            "\x1b[H\x1b_Ga=p,i={GRID},p=1,x={x},y={y},w={w},h={h},c={cols},r={rows},C=1,q=2\x1b\\"
        )?;
        if self.marker != Some((view, color)) {
            if self.marker.map(|(_, old)| old) != Some(color) {
                let mut mask = [0; 81];
                for i in 0..9 {
                    mask[4 * 9 + i] = 255;
                    mask[i * 9 + 4] = 255;
                }
                transmit(out, CROSSHAIR, 9, 9, &mask, color)?;
            }
            view.crosshair(out)?;
            self.marker = Some((view, color));
        }
        let footer = format!(
            "  +/- zoom   h/j/k/l pan   q quit    {:.2}x",
            camera.scale()
        );
        let start = footer
            .len()
            .saturating_sub(usize::from(cols.saturating_sub(1)));
        write!(out, "\x1b[{};1H\x1b[2K{}", view.rows, &footer[start..])?;
        out.flush()
    }
}

fn transmit(
    out: &mut impl Write,
    id: u32,
    width: usize,
    height: usize,
    alpha: &[u8],
    color: [u8; 3],
) -> io::Result<()> {
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, width as u32, height as u32);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_palette(color.repeat(256));
        encoder.set_trns((0..=255).collect::<Vec<u8>>());
        encoder.set_compression(png::Compression::Fast);
        encoder.set_filter(png::Filter::NoFilter);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(alpha)?;
        writer.finish()?;
    }
    // 3072 binary bytes encode to the protocol's 4096-character maximum.
    let mut encoded = [0; 4096];
    let mut chunks = png.chunks(3072).peekable();
    write!(out, "\x1b_Ga=t,t=d,f=100,i={id},q=2,")?;
    while let Some(chunk) = chunks.next() {
        let n = STANDARD
            .encode_slice(chunk, &mut encoded)
            .map_err(io::Error::other)?;
        let more = chunks.peek().is_some();
        write!(out, "m={};", u8::from(more))?;
        out.write_all(&encoded[..n])?;
        out.write_all(b"\x1b\\")?;
        if more {
            out.write_all(b"\x1b_G")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pan_and_zoom_replace_the_grid_placement_and_keep_the_crosshair() {
        let mut display = Display::default();
        let view = Viewport {
            rows: 24,
            cols: 80,
            width: 640,
            height: 368,
        };
        let color = [221; 3];
        let mut camera = Camera::default();
        let mut initial = Vec::new();
        display.frame(&mut initial, view, camera, color).unwrap();
        let initial = std::str::from_utf8(&initial).unwrap();
        assert!(initial.contains("_Ga=t,t=d,f=100,i=370291,"));
        assert!(initial.contains("_Ga=p,i=370292,p=1,"));
        let placement = |frame: &str| -> String {
            frame
                .split("_Ga=p,i=370291,p=1,")
                .nth(1)
                .unwrap()
                .split("\x1b\\")
                .next()
                .unwrap()
                .into()
        };
        let start = placement(initial);
        camera.pan(1.0, 0.0);
        camera.zoom += 1;
        let mut next = Vec::new();
        display.frame(&mut next, view, camera, color).unwrap();
        let next = std::str::from_utf8(&next).unwrap();
        assert_ne!(placement(next), start);
        assert!(!next.contains("_Ga=t"));
        assert!(!next.contains("i=370292"));
        camera.zoom -= 1;
        camera.pan(-1.0, 0.0);
        let mut restored = Vec::new();
        display.frame(&mut restored, view, camera, color).unwrap();
        assert_eq!(placement(std::str::from_utf8(&restored).unwrap()), start);
    }
}
