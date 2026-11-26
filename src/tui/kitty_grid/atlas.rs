//! Retained grid and patch textures share the same source pixel lattice per zoom band.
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

/// Source rectangles for the repeating grid and the one world-anchored island.
#[derive(Clone, Copy)]
pub(super) enum Texture {
    Grid,
    Patch,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sheet {
    bands: [Band; 6],
    view: [u32; 2],
    cells: [u16; 2],
    grid_stride: [usize; 2],
    patch_stride: [usize; 2],
}

impl Sheet {
    pub fn new(view: [u32; 2], cells: [u16; 2]) -> io::Result<Self> {
        let [a, b, c, d, e, f] = [-1, 0, 1, 2, 3, 4].map(|octave| Band::new(view, cells, octave));
        let bands = [a?, b?, c?, d?, e?, f?];
        let stride = |texture| {
            [0, 1].map(|axis| {
                bands
                    .iter()
                    .map(|band| band.size(texture)[axis])
                    .max()
                    .unwrap_or(0)
            })
        };
        Ok(Self {
            bands,
            view,
            cells,
            grid_stride: stride(Texture::Grid),
            patch_stride: stride(Texture::Patch),
        })
    }

    fn stride(&self, texture: Texture) -> [usize; 2] {
        match texture {
            Texture::Grid => self.grid_stride,
            Texture::Patch => self.patch_stride,
        }
    }

    pub fn size(&self, texture: Texture) -> [usize; 2] {
        let [w, h] = self.stride(texture);
        [2 * w, 3 * h]
    }

    pub fn frame(&self, camera: Camera) -> Frame {
        let index = (((camera.zoom + 4.0) / 8.0).floor() as i32 + 1) as usize;
        let band = self.bands[index];
        let ratio = band.period[0] as f64 / (3.0 * RADIUS * camera.scale());
        let length = self
            .view
            .map(|size| (f64::from(size) * ratio).round().max(1.0) as usize);
        let start = [camera.x, camera.y];
        let axes = [0, 1].map(|i| Axis {
            start: (start[i] * band.period[i] as f64 / WORLD_PERIOD[i] - length[i] as f64 / 2.0)
                .round() as i64,
            length: length[i],
            cells: usize::from(self.cells[i]),
        });
        let offset = |texture| {
            let [w, h] = self.stride(texture);
            [(index % 2) * w, (index / 2) * h]
        };
        let patch_cells = band.patch(axes);
        Frame {
            axes,
            band,
            grid: offset(Texture::Grid),
            patch: offset(Texture::Patch),
            patch_cells,
        }
    }

    pub fn pixels(&self, texture: Texture) -> Vec<u8> {
        let [width, height] = self.size(texture);
        let [w, h] = self.stride(texture);
        let mut pixels = vec![0; width * height];
        for (i, band) in self.bands.iter().enumerate() {
            let start = (i % 2) * w + (i / 2) * h * width;
            band.draw(&mut pixels[start..], width, texture);
        }
        pixels
    }
}

pub(super) const PLACEMENT_COUNT: usize = 9;
pub(super) const PATCH_INDEX: usize = 4;

const WORLD_PERIOD: [f64; 2] = [3.0, ROOT3];

#[derive(Clone, Copy, Debug, PartialEq)]
struct Band {
    grid_size: [usize; 2],
    period: [usize; 2],
    changed: [[i64; 2]; 2],
    apron: [usize; 2],
    stroke: f64,
}

impl Band {
    fn new(view: [u32; 2], cells: [u16; 2], octave: i32) -> io::Result<Self> {
        let radius = RADIUS * 2_f64.powi(octave);
        let min_radius = radius / 2_f64.sqrt();
        let [width, height] = view.map(f64::from);
        // One spare period lets every pan offset fit the repeating grid.
        let px_per_radius = radius
            .min((MAX_WIDTH - 4) as f64 / (width / min_radius + 3.0))
            .min((MAX_HEIGHT - 4) as f64 / (height / min_radius + ROOT3));
        let period = [
            (3.0 * px_per_radius).floor().max(1.0) as usize,
            (ROOT3 * px_per_radius).round().max(1.0) as usize,
        ];
        let ratio = period[0] as f64 / (3.0 * min_radius);
        let crop = view.map(|size| (f64::from(size) * ratio).ceil() as usize);
        // Leave repeating texels on both sides of the legal source range so
        // bilinear filtering cannot sample the adjacent packed band.
        let grid_size = [0, 1].map(|i| crop[i] + period[i] + 3);
        if grid_size[0] > MAX_WIDTH || grid_size[1] > MAX_HEIGHT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Terminal viewport is too large for the hex grid at this zoom",
            ));
        }
        let stroke = 1.35 * px_per_radius / radius;
        let changed = super::island::stroke_bounds(period, stroke);
        // Allow the patch to extend to the next full cell and still have
        // matching grid texels outside every source cut for bilinear sampling.
        let apron = [0, 1].map(|i| crop[i].div_ceil(usize::from(cells[i])) + 2);
        Ok(Self {
            period,
            grid_size,
            changed,
            apron,
            stroke,
        })
    }

    fn patch_origin(self) -> [i64; 2] {
        [0, 1].map(|i| self.changed[i][0] - self.apron[i] as i64)
    }

    fn size(self, texture: Texture) -> [usize; 2] {
        match texture {
            Texture::Grid => self.grid_size,
            Texture::Patch => [0, 1]
                .map(|i| (self.changed[i][1] - self.changed[i][0]) as usize + 2 * self.apron[i]),
        }
    }

    fn patch(self, [x, y]: [Axis; 2]) -> Option<[usize; 4]> {
        let [left, right] = x.cells_covering(self.changed[0])?;
        let [top, bottom] = y.cells_covering(self.changed[1])?;
        Some([left, top, right, bottom])
    }

    fn draw(self, pixels: &mut [u8], stride: usize, texture: Texture) {
        let [width, height] = self.size(texture);
        let [px, py] = self.period;
        let tile = super::island::tile(self.period, self.stroke);
        let [ox, oy] = match texture {
            Texture::Grid => [-1, -1],
            Texture::Patch => self.patch_origin(),
        };
        for (y, row) in pixels.chunks_mut(stride).take(height).enumerate() {
            let row = &mut row[..width];
            let start = (oy + y as i64).rem_euclid(py as i64) as usize * px;
            let phase = ox.rem_euclid(px as i64) as usize;
            let first = px.min(width);
            let (prefix, suffix) = tile[start..start + px].split_at(phase);
            let n = first.min(suffix.len());
            row[..n].copy_from_slice(&suffix[..n]);
            row[n..first].copy_from_slice(&prefix[..first - n]);
            let mut filled = first;
            while filled < width {
                let n = filled.min(width - filled);
                row.copy_within(..n, filled);
                filled += n;
            }
        }
        if let Texture::Patch = texture {
            super::island::replace(
                pixels,
                stride,
                self.changed,
                [ox, oy],
                self.period,
                self.stroke,
            );
        }
    }
}

#[derive(Clone, Copy)]
struct Axis {
    start: i64,
    length: usize,
    cells: usize,
}

impl Axis {
    fn cut(self, cell: usize) -> usize {
        (cell * self.length + self.cells / 2) / self.cells
    }

    fn cells_covering(self, [start, end]: [i64; 2]) -> Option<[usize; 2]> {
        let clip = |pixel: i64| {
            pixel
                .saturating_sub(self.start)
                .clamp(0, self.length as i64) as usize
        };
        let (start, end) = (clip(start), clip(end));
        if start >= end {
            return None;
        }
        let left = start * self.cells / self.length;
        let right = (end * self.cells).div_ceil(self.length);
        // A terminal may report fewer source pixels than cells. Fold a
        // zero-pixel outer strip into the patch instead of emitting a gap.
        Some([
            if self.cut(left) == 0 { 0 } else { left },
            if self.cut(right) == self.length {
                self.cells
            } else {
                right
            },
        ])
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Placement {
    pub source: [usize; 4],
    pub dest: [usize; 4],
}

pub(super) struct Frame {
    axes: [Axis; 2],
    band: Band,
    grid: [usize; 2],
    patch: [usize; 2],
    patch_cells: Option<[usize; 4]>,
}

impl Frame {
    /// The world origin and size of each cell in the patch's projection.
    pub fn label_geometry(&self) -> Option<([f64; 2], [f64; 2])> {
        let [l, t, r, b] = self.patch_cells?;
        let (first, last) = ([l, t], [r, b]);
        let cell_size = [0, 1].map(|i| {
            let axis = self.axes[i];
            (axis.cut(last[i]) - axis.cut(first[i])) as f64 * WORLD_PERIOD[i]
                / ((last[i] - first[i]) * self.band.period[i]) as f64
        });
        let origin = [0, 1].map(|i| {
            let axis = self.axes[i];
            (axis.start as f64 + axis.cut(first[i]) as f64) * WORLD_PERIOD[i]
                / self.band.period[i] as f64
                - first[i] as f64 * cell_size[i]
        });
        Some((origin, cell_size))
    }

    /// The nine rectangles reuse the same row and column cuts on both sides
    /// of each join, so rounding cannot shift a line across a shared edge.
    /// Slot 0 covers the full viewport when the patch is not visible.
    pub fn placements(&self) -> [Option<Placement>; PLACEMENT_COUNT] {
        let [x, y] = self.axes;
        let (w, h) = (x.cells, y.cells);
        let Some([left, top, right, bottom]) = self.patch_cells else {
            let mut placements = [None; PLACEMENT_COUNT];
            placements[0] = self.place(Texture::Grid, [0, 0, w, h]);
            return placements;
        };
        let columns = [0, left, right, w];
        let rows = [0, top, bottom, h];
        std::array::from_fn(|i| {
            let col = i % 3;
            let row = i / 3;
            let texture = if i == PATCH_INDEX {
                Texture::Patch
            } else {
                Texture::Grid
            };
            self.place(
                texture,
                [columns[col], rows[row], columns[col + 1], rows[row + 1]],
            )
        })
    }

    fn place(&self, texture: Texture, [l, t, r, b]: [usize; 4]) -> Option<Placement> {
        if l == r || t == b {
            return None;
        }
        let [x, y] = self.axes;
        let start = [x.cut(l), y.cut(t)];
        let end = [x.cut(r), y.cut(b)];
        let [sx, sy] = match texture {
            Texture::Grid => {
                let phase = [x, y].map(|axis| axis.start);
                [0, 1].map(|i| {
                    self.grid[i]
                        + 1
                        + start[i]
                        + phase[i].rem_euclid(self.band.period[i] as i64) as usize
                })
            }
            Texture::Patch => {
                let origin = self.band.patch_origin();
                [0, 1].map(|i| {
                    self.patch[i] + ([x, y][i].start + start[i] as i64 - origin[i]) as usize
                })
            }
        };
        Some(Placement {
            source: [sx, sy, end[0] - start[0], end[1] - start[1]],
            dest: [l, t, r - l, b - t],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharp_grid_retains_reference_crop_sizes() {
        for (view, cells, expected) in [
            ([800, 496], [100, 31], [[800, 496], [734, 455]]),
            ([1872, 1040], [234, 65], [[1394, 774], [1278, 710]]),
        ] {
            let sheet = Sheet::new(view, cells).unwrap();
            for (zoom, size) in [0.0, 1.0].into_iter().zip(expected) {
                let frame = sheet.frame(Camera {
                    x: 1000.0,
                    zoom,
                    ..Camera::default()
                });
                let placements = frame.placements();
                let mut active = placements.iter().flatten();
                let grid = active.next().expect("the grid fills a distant view");
                assert!(active.next().is_none());
                assert_eq!(grid.source[2..], size, "{view:?} at zoom {zoom}");
            }
        }
    }

    #[test]
    fn placements_partition_the_viewport_at_every_band_and_pan_boundary() {
        for (view, cells) in [
            ([800, 496], [100, 31]),
            ([1872, 1040], [234, 65]),
            ([128, 1200], [128, 4]),
            ([640, 1024], [1, 1]),
        ] {
            let sheet = Sheet::new(view, cells).unwrap();
            let [width, height] = sheet.size(Texture::Grid);
            assert!(width <= 4096 && height <= 4095);
            for zoom in [
                -12.0, -4.01, -4.0, 0.51, 3.99, 4.0, 11.99, 12.0, 19.99, 20.0, 28.0,
            ] {
                let radius = RADIUS
                    * Camera {
                        zoom,
                        ..Camera::default()
                    }
                    .scale();
                let dx = f64::from(view[0]) / (2.0 * radius);
                let dy = f64::from(view[1]) / (2.0 * radius);
                for x in [0.0, -dx + 0.3, dx + 2.7, -1000.0, 1000.0] {
                    for y in [0.0, -dy + 0.3, dy + 1.2, -1000.0, 1000.0] {
                        let frame = sheet.frame(Camera { x, y, zoom });
                        let placements = frame.placements();
                        let mut area = 0;
                        for (i, p) in placements.iter().enumerate() {
                            let Some(Placement {
                                source: [sx, sy, sw, sh],
                                dest: [l, t, w, h],
                            }) = *p
                            else {
                                continue;
                            };
                            let texture = if i == PATCH_INDEX {
                                Texture::Patch
                            } else {
                                Texture::Grid
                            };
                            let [ox, oy] = if i == PATCH_INDEX {
                                frame.patch
                            } else {
                                frame.grid
                            };
                            let [tw, th] = frame.band.size(texture);
                            assert!(sw > 0 && sh > 0);
                            assert!(sx > ox && sy > oy && sx + sw < ox + tw && sy + sh < oy + th);
                            assert!(
                                l + w <= usize::from(cells[0]) && t + h <= usize::from(cells[1])
                            );
                            area += w * h;
                            for p in placements[..i].iter().flatten() {
                                let [l2, t2, w2, h2] = p.dest;
                                assert!(l + w <= l2 || l2 + w2 <= l || t + h <= t2 || t2 + h2 <= t);
                            }
                        }
                        assert_eq!(area, usize::from(cells[0]) * usize::from(cells[1]));
                        if x.abs() == 1000.0 || y.abs() == 1000.0 {
                            assert!(
                                placements[PATCH_INDEX].is_none(),
                                "the island must not repeat"
                            );
                        }
                    }
                }
            }
        }
        let side = u32::from(u16::MAX);
        let error = Sheet::new([side, side - 1], [234, 65]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn patch_cuts_preserve_the_grid_texels_on_both_sides() {
        let view = [1872, 1040];
        let cells = [234, 65];
        let sheet = Sheet::new(view, cells).unwrap();
        let grid = sheet.pixels(Texture::Grid);
        let patch = sheet.pixels(Texture::Patch);
        let [grid_width, _] = sheet.size(Texture::Grid);
        let [patch_width, _] = sheet.size(Texture::Patch);
        for zoom in [0.0, 0.75, 3.99, 4.0, 11.99, 12.0, 19.99, 20.0] {
            let frame = sheet.frame(Camera {
                x: -0.33,
                y: 0.29,
                zoom,
            });
            let [
                _,
                Some(top),
                _,
                Some(left),
                Some(local),
                Some(right),
                _,
                Some(bottom),
                _,
            ] = frame.placements()
            else {
                panic!("expected all four neighbors at zoom {zoom}");
            };
            let [px, py, pw, ph] = local.source;
            let [tx, ty, tw, th] = top.source;
            let [bx, by, bw, _] = bottom.source;
            let [lx, ly, lw, lh] = left.source;
            let [rx, ry, _, rh] = right.source;
            assert_eq!([tw, bw], [pw; 2]);
            assert_eq!([lh, rh], [ph; 2]);
            let grid_at = |x, y| grid[y * grid_width + x];
            let patch_at = |x, y| patch[y * patch_width + x];
            for x in 0..pw {
                for sample in 0..=1 {
                    assert_eq!(
                        grid_at(tx + x, ty + th - 1 + sample),
                        patch_at(px + x, py - 1 + sample),
                        "top cut at zoom {zoom}"
                    );
                    assert_eq!(
                        grid_at(bx + x, by - 1 + sample),
                        patch_at(px + x, py + ph - 1 + sample),
                        "bottom cut at zoom {zoom}"
                    );
                }
            }
            for y in 0..ph {
                for sample in 0..=1 {
                    assert_eq!(
                        grid_at(lx + lw - 1 + sample, ly + y),
                        patch_at(px - 1 + sample, py + y),
                        "left cut at zoom {zoom}"
                    );
                    assert_eq!(
                        grid_at(rx - 1 + sample, ry + y),
                        patch_at(px + pw - 1 + sample, py + y),
                        "right cut at zoom {zoom}"
                    );
                }
            }
        }
    }
}
