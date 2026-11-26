//! Each zoom band contains one island surrounded by phase-aligned empty lattice.
use std::io;

const MAX_WIDTH: usize = 2048;
const MAX_HEIGHT: usize = 1365;
pub(super) const MIN_ZOOM: f64 = -12.0;
pub(super) const MAX_ZOOM: f64 = 28.0;
const ROOT3: f64 = 1.732_050_807_568_877_2;
const RADIUS: f64 = 30.0;

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Camera {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

impl Camera {
    pub fn scale(self) -> f64 {
        2_f64.powf(self.zoom / 8.0)
    }

    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.x += dx * 0.5 / self.scale();
        self.y += dy * 0.5 / self.scale();
    }
}

/// Six zoom bands share one retained image. A frame selects a rectangle inside
/// one band; crossing a boundary never requires more pixel data from the app.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sheet {
    bands: [Atlas; 6],
    stride_x: usize,
    stride_y: usize,
}

impl Sheet {
    pub fn new(width: u32, height: u32) -> io::Result<Self> {
        let [a, b, c, d, e, f] =
            [-1, 0, 1, 2, 3, 4].map(|octave| Atlas::new(width, height, octave));
        let bands = [a?, b?, c?, d?, e?, f?];
        let stride_x = bands.iter().map(|b| b.width).max().unwrap_or(0);
        let stride_y = bands.iter().map(|b| b.height).max().unwrap_or(0);
        Ok(Self {
            bands,
            stride_x,
            stride_y,
        })
    }

    pub fn size(&self) -> (usize, usize) {
        (self.stride_x * 2, self.stride_y * 3)
    }

    fn band(&self, camera: Camera) -> usize {
        (((camera.zoom + 4.0) / 8.0).floor() as i32 + 1) as usize
    }

    /// Pixel radii for projecting a world point onto the displayed lattice.
    pub fn radii(&self, width: u32, height: u32, camera: Camera) -> (f64, f64) {
        let band = self.bands[self.band(camera)];
        let [_, _, w, h] = band.crop(width, height, camera);
        (
            band.period_x as f64 / 3.0 * f64::from(width) / w as f64,
            band.period_y as f64 / ROOT3 * f64::from(height) / h as f64,
        )
    }

    pub fn crop(&self, width: u32, height: u32, camera: Camera) -> [usize; 4] {
        let i = self.band(camera);
        let [x, y, w, h] = self.bands[i].crop(width, height, camera);
        [
            x + (i % 2) * self.stride_x,
            y + (i / 2) * self.stride_y,
            w,
            h,
        ]
    }

    pub fn pixels(&self) -> Vec<u8> {
        let (width, height) = self.size();
        let mut pixels = vec![0; width * height];
        for (i, band) in self.bands.iter().enumerate() {
            let start = (i % 2) * self.stride_x + (i / 2) * self.stride_y * width;
            band.draw(&mut pixels[start..], width);
        }
        pixels
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Atlas {
    pub width: usize,
    pub height: usize,
    period_x: usize,
    period_y: usize,
    origin_x: usize,
    origin_y: usize,
    stroke: f64,
}

impl Atlas {
    fn new(width: u32, height: u32, octave: i32) -> io::Result<Self> {
        let radius = RADIUS * 2_f64.powi(octave);
        let min_radius = radius / 2_f64.sqrt();
        // Leave a full viewport and one spare period on every side. Once a
        // crop leaves this plane it can wrap into a completely empty margin.
        let px_per_radius = radius
            .min((MAX_WIDTH - 8) as f64 / (2.0 * f64::from(width) / min_radius + 15.0))
            .min((MAX_HEIGHT - 8) as f64 / (2.0 * f64::from(height) / min_radius + 5.0 * ROOT3));
        let period_x = (3.0 * px_per_radius).floor().max(1.0) as usize;
        let period_y = (ROOT3 * px_per_radius).round().max(1.0) as usize;
        let ratio = period_x as f64 / (3.0 * min_radius);
        let margin_x = (ratio * f64::from(width)).ceil() as usize + period_x + 1;
        let margin_y = (ratio * f64::from(height)).ceil() as usize + period_y + 1;
        let origin_x = margin_x + period_x;
        let origin_y = margin_y + period_y;
        let width = 2 * margin_x + 3 * period_x;
        let height = 2 * margin_y + 3 * period_y;
        if width > MAX_WIDTH || height > MAX_HEIGHT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Terminal viewport is too large for the hex grid at this zoom",
            ));
        }
        Ok(Self {
            width,
            height,
            period_x,
            period_y,
            origin_x,
            origin_y,
            stroke: 1.35 * px_per_radius / radius,
        })
    }

    pub fn crop(self, width: u32, height: u32, camera: Camera) -> [usize; 4] {
        let radius = RADIUS * camera.scale();
        let ratio = self.period_x as f64 / (3.0 * radius);
        let w = (f64::from(width) * ratio).round().max(1.0);
        let h = (f64::from(height) * ratio).round().max(1.0);
        let x = camera.x * self.period_x as f64 / 3.0 - w / 2.0;
        let y = camera.y * self.period_y as f64 / ROOT3 - h / 2.0;
        [
            crop_start(
                self.origin_x as f64 + x,
                self.width - w as usize,
                self.period_x,
            ),
            crop_start(
                self.origin_y as f64 + y,
                self.height - h as usize,
                self.period_y,
            ),
            w as usize,
            h as usize,
        ]
    }

    fn draw(self, pixels: &mut [u8], stride: usize) {
        let tile = super::island::mask(self.period_x, self.period_y, self.stroke, false);
        let patch = super::island::mask(self.period_x, self.period_y, self.stroke, true);
        let patch_x = self.origin_x - self.period_x;
        let patch_y = self.origin_y - self.period_y;
        let patch_width = 3 * self.period_x;
        for (y, row) in pixels.chunks_mut(stride).take(self.height).enumerate() {
            let row = &mut row[..self.width];
            let ty = (y as i64 - self.origin_y as i64).rem_euclid(self.period_y as i64) as usize;
            let start = ty * self.period_x;
            row[..self.period_x].copy_from_slice(&tile[start..start + self.period_x]);
            row[..self.period_x].rotate_right(self.origin_x % self.period_x);
            let mut filled = self.period_x;
            while filled < row.len() {
                let n = filled.min(row.len() - filled);
                row.copy_within(..n, filled);
                filled += n;
            }
            if (patch_y..patch_y + 3 * self.period_y).contains(&y) {
                let start = (y - patch_y) * patch_width;
                row[patch_x..patch_x + patch_width]
                    .copy_from_slice(&patch[start..start + patch_width]);
            }
        }
    }
}

fn crop_start(start: f64, last: usize, period: usize) -> usize {
    let start = start.round();
    let end = last as f64;
    if start < 0.0 {
        start.rem_euclid(period as f64) as usize
    } else if start > end {
        last - (end - start).rem_euclid(period as f64) as usize
    } else {
        start as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distant_views_wrap_to_empty_grid_without_duplicating_the_island() {
        let (w, h) = (640, 368);
        let sheet = Sheet::new(w, h).unwrap();
        let stride = sheet.size().0;
        let pixels = sheet.pixels();
        let peak = |cx, cy| {
            let cam = Camera {
                x: cx,
                y: cy,
                ..Camera::default()
            };
            let [x, y, w, h] = sheet.crop(w, h, cam);
            (y..y + h)
                .flat_map(|row| &pixels[row * stride + x..row * stride + x + w])
                .copied()
                .max()
                .unwrap()
        };
        assert!(peak(0.0, 0.0) > 51);
        for (x, y) in [
            (1001.25, 0.0),
            (-1000.5, 0.0),
            (0.0, 900.75),
            (0.0, -900.0),
            (-700.3, 1000.0),
        ] {
            let alpha = peak(x, y);
            assert!(
                (1..=51).contains(&alpha),
                "unexpected alpha {alpha} at ({x}, {y})"
            );
        }
    }

    #[test]
    fn atlas_budget_handles_extreme_terminal_sizes_before_allocating_pixels() {
        let sheet = Sheet::new(1872, 1040).unwrap();
        let (width, height) = sheet.size();
        assert!(width <= 4096 && height <= 4095);
        for step in -96..=224 {
            let camera = Camera {
                zoom: f64::from(step) / 8.0,
                ..Camera::default()
            };
            let [x, y, w, h] = sheet.crop(1872, 1040, camera);
            assert!(x + w <= width && y + h <= height);
        }
        let side = u32::from(u16::MAX);
        let error = Sheet::new(side, side - 1).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}
