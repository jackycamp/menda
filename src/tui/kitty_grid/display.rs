use super::atlas::{Camera, Sheet};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::{self, Write};

pub(super) const GRIDS: [u32; 2] = [370291, 370293];
pub(super) const CROSSHAIR: u32 = 370292;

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
    textures: [Option<(Viewport, [u8; 3], Sheet)>; 2],
    visible: Option<usize>,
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
        let slot = self
            .textures
            .iter()
            .position(|entry| entry.is_some_and(|(v, c, _)| (v, c) == (view, color)))
            .unwrap_or_else(|| self.visible.map_or(0, |old| 1 - old));
        let image = GRIDS[slot];
        let sheet = match self.textures[slot] {
            Some((v, c, sheet)) if (v, c) == (view, color) => sheet,
            _ => {
                let sheet = Sheet::new(view.width, view.height)?;
                let (width, height) = sheet.size();
                transmit(out, image, width, height, &sheet.pixels(), color)?;
                self.textures[slot] = Some((view, color, sheet));
                sheet
            }
        };
        let previous = self.visible.filter(|&old| old != slot);
        if previous.is_some() {
            out.write_all(b"\x1b[?2026h")?;
        }
        let [x, y, w, h] = sheet.crop(view.width, view.height, camera);
        let cols = view.cols;
        let rows = view.rows.saturating_sub(1).max(1);
        write!(
            out,
            "\x1b[H\x1b_Ga=p,i={image},p=1,x={x},y={y},w={w},h={h},c={cols},r={rows},C=1,q=2\x1b\\"
        )?;
        if let Some(old) = previous {
            // Lowercase i removes the old placement but retains its texture.
            write!(
                out,
                "\x1b_Ga=d,d=i,i={},p=1,q=2\x1b\\\x1b[?2026l",
                GRIDS[old]
            )?;
        }
        self.visible = Some(slot);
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

    fn render(display: &mut Display, view: Viewport, camera: Camera) -> String {
        let mut bytes = Vec::new();
        display.frame(&mut bytes, view, camera, [221; 3]).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    fn crop(frame: &str) -> [usize; 4] {
        let (_, placement) = frame.split_once("_Ga=p,i=370291,p=1,").unwrap();
        let mut fields = placement.split(',');
        ["x=", "y=", "w=", "h="].map(|name| {
            fields
                .next()
                .unwrap()
                .strip_prefix(name)
                .unwrap()
                .parse()
                .unwrap()
        })
    }

    #[test]
    fn pan_and_zoom_replace_the_grid_placement_and_keep_the_crosshair() {
        let view = Viewport {
            rows: 24,
            cols: 80,
            width: 640,
            height: 368,
        };
        let mut display = Display::default();
        let mut camera = Camera::default();
        let initial = render(&mut display, view, camera);
        assert!(initial.contains("_Ga=t,t=d,f=100,i=370291,"));
        assert!(initial.contains("\x1b[12;40H\x1b_Ga=p,i=370292,p=1,X=4,Y=4,"));
        let [x, y, w, h] = crop(&initial);

        camera.pan(1.0, 0.0);
        let panned = render(&mut display, view, camera);
        let [pan_x, pan_y, pan_w, pan_h] = crop(&panned);
        assert_ne!(pan_x, x);
        assert_eq!([pan_y, pan_w, pan_h], [y, w, h]);

        camera.zoom += 1.0;
        let zoomed = render(&mut display, view, camera);
        let [_, _, zoom_w, zoom_h] = crop(&zoomed);
        assert!(zoom_w < w && zoom_h < h);
        for frame in [&panned, &zoomed] {
            assert!(!frame.contains("?2026"));
            assert!(!frame.contains("_Ga=t"));
            assert!(!frame.contains("i=370292"));
        }
        camera.zoom -= 1.0;
        camera.pan(-1.0, 0.0);
        assert_eq!(crop(&render(&mut display, view, camera)), [x, y, w, h]);

        let resized = Viewport {
            rows: 33,
            cols: 101,
            width: 1010,
            height: 640,
        };
        let frame = render(&mut display, resized, camera);
        assert!(frame.contains("\x1b[16;51H\x1b_Ga=p,i=370292,p=1,X=1,Y=16,"));
    }

    #[test]
    fn fractional_zoom_uses_placements_across_the_full_range() {
        let view = Viewport {
            rows: 12,
            cols: 32,
            width: 256,
            height: 176,
        };
        let mut display = Display::default();
        let mut draw = |zoom| {
            render(
                &mut display,
                view,
                Camera {
                    zoom,
                    ..Camera::default()
                },
            )
        };
        let start = crop(&draw(0.0));
        let halfway = crop(&draw(0.5));
        let end = crop(&draw(1.0));
        assert!(start[2] > halfway[2] && halfway[2] > end[2]);
        for tick in (-24..=56).chain((-24..=56).rev()) {
            let frame = draw(f64::from(tick) / 2.0);
            assert!(frame.contains("_Ga=p,i=370291,p=1,"));
            assert!(!frame.contains("_Ga=t") && !frame.contains("_Ga=d"));
        }
    }

    #[test]
    fn view_resize_finishes_upload_before_replacing_visible_sheet() {
        let view = Viewport {
            rows: 12,
            cols: 32,
            width: 256,
            height: 176,
        };
        let mut display = Display::default();
        let mut draw = |view| render(&mut display, view, Camera::default());
        draw(view);
        let resized = Viewport {
            cols: 34,
            width: 272,
            ..view
        };
        let frame = draw(resized);
        let (upload, swap) = frame.split_once("\x1b[?2026h").unwrap();
        assert!(upload.starts_with("\x1b_Ga=t,t=d,f=100,i=370293,"));
        assert!(upload.contains("m=0;") && upload.ends_with("\x1b\\"));
        assert!(!upload.contains("_Ga=d") && !upload.contains("_Ga=p"));
        assert!(swap.starts_with("\x1b[H\x1b_Ga=p,i=370293,p=1,"));
        assert!(swap.contains("\x1b_Ga=d,d=i,i=370291,p=1,q=2\x1b\\\x1b[?2026l"));
        assert!(!draw(view).contains("_Ga=t"));
    }
}
