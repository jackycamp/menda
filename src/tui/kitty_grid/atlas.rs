//! One repeating honeycomb texture. Moving the camera selects a new source rectangle.
use std::io;

const MAX_WIDTH: usize = 2048;
const MAX_HEIGHT: usize = 1365;
pub(super) const MIN_ZOOM: f64 = -12.0;
pub(super) const MAX_ZOOM: f64 = 28.0;
const ROOT3: f64 = 1.732_050_807_568_877_2;
const RADIUS: f64 = 30.0;
const STROKE_ALPHA: f64 = 100.0;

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

    pub fn crop(&self, width: u32, height: u32, camera: Camera) -> [usize; 4] {
        let band = ((camera.zoom + 4.0) / 8.0).floor() as i32 + 1;
        let i = band as usize;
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
    stroke: f64,
}

impl Atlas {
    fn new(width: u32, height: u32, octave: i32) -> io::Result<Self> {
        let radius = RADIUS * 2_f64.powi(octave);
        let min_radius = radius / 2_f64.sqrt();
        // Reserve room for one whole period beyond the widest crop, so every
        // possible pan offset can be displayed with one image placement.
        let px_per_radius = radius
            .min((MAX_WIDTH - 4) as f64 / (f64::from(width) / min_radius + 3.0))
            .min((MAX_HEIGHT - 4) as f64 / (f64::from(height) / min_radius + ROOT3));
        let period_x = (3.0 * px_per_radius).floor().max(1.0) as usize;
        let period_y = (ROOT3 * px_per_radius).round().max(1.0) as usize;
        let ratio = period_x as f64 / (3.0 * min_radius);
        let width = (ratio * f64::from(width)).ceil() as usize + period_x + 1;
        let height = (ratio * f64::from(height)).ceil() as usize + period_y + 1;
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
            x.round().rem_euclid(self.period_x as f64) as usize,
            y.round().rem_euclid(self.period_y as f64) as usize,
            w as usize,
            h as usize,
        ]
    }

    fn draw(self, pixels: &mut [u8], stride: usize) {
        let mut tile = vec![0; self.period_x * self.period_y];
        // Each pair of adjacent axial columns repeats after one rectangular tile.
        // The lower three edges belong to this cell. Neighbors supply the rest.
        for q in -1..=3 {
            for r in -3..=3 {
                let points = crate::tui::spatial::HEX_VERTICES.map(|(dx, dy)| {
                    (
                        f64::from(3 * q + dx) * self.period_x as f64 / 6.0,
                        f64::from(2 * r + q + dy) * self.period_y as f64 / 2.0,
                    )
                });
                for side in 0..3 {
                    self.line(&mut tile, points[side], points[side + 1]);
                }
            }
        }
        for (y, row) in pixels.chunks_mut(stride).take(self.height).enumerate() {
            let start = y % self.period_y * self.period_x;
            for chunk in row[..self.width].chunks_mut(self.period_x) {
                chunk.copy_from_slice(&tile[start..start + chunk.len()]);
            }
        }
    }

    fn line(self, tile: &mut [u8], a: (f64, f64), b: (f64, f64)) {
        // Coverage of a thin segment through the pixel center, with a one-pixel feather.
        let reach = (self.stroke + 1.0) / 2.0;
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let length_sq = dx * dx + dy * dy;
        let left = (a.0.min(b.0) - reach).floor() as usize;
        let top = (a.1.min(b.1) - reach).floor() as usize;
        let right = ((a.0.max(b.0) + reach).ceil() as usize).min(self.period_x);
        let bottom = ((a.1.max(b.1) + reach).ceil() as usize).min(self.period_y);
        for y in top..bottom {
            for x in left..right {
                let (px, py) = (x as f64 + 0.5 - a.0, y as f64 + 0.5 - a.1);
                let t = ((px * dx + py * dy) / length_sq).clamp(0.0, 1.0);
                let distance = (px - t * dx).hypot(py - t * dy);
                let alpha = (STROKE_ALPHA * (reach - distance).clamp(0.0, 1.0)).round() as u8;
                let pixel = &mut tile[y * self.period_x + x];
                *pixel = (*pixel).max(alpha);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
