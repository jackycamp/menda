//! Retained grid and patch textures share the same source pixel lattice per zoom band.
use super::detail::{DECODED_BYTES, Mode};
use super::detail_text;
use super::island::{self, Bounds, Style};
use super::packing::{self, Packing};
#[cfg(test)]
use super::scene::COUNT;
use super::scene::Scene;
use std::{io, sync::Arc};

const MAX_WIDTH: usize = 2048;
const MAX_HEIGHT: usize = 1365;
pub(super) const MIN_ZOOM: f64 = -12.0;
pub(super) const MAX_ZOOM: f64 = 28.0;
const ROOT3: f64 = 1.732_050_807_568_877_2;
const RADIUS: f64 = 30.0;
const BANDS: usize = 6;
const WORLD_PERIOD: [f64; 2] = [3.0, ROOT3];
// Two viewports can coexist during a resize. Reserve room in each half of
// Kitty's 320 MiB decoded limit for the native graph atlas and small marks.
// The two viewport slots share one set of graph and title banks.
const MAX_VIEWPORT_BYTES: usize =
    160 * 1024 * 1024 - (DECODED_BYTES + detail_text::DECODED_BYTES) / 2 - 64 * 1024;
const OCTAVES: [i32; BANDS] = [-1, 0, 1, 2, 3, 4];
const FULL_DENSITY_OCTAVE: i32 = 1;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Texture {
    Grid,
    Patch,
}

pub(super) struct Sheet {
    bands: [Band; BANDS],
    view: [u32; 2],
    cells: [u16; 2],
    grids: Packing,
    patches: Packing,
    scene: Arc<Scene>,
}

impl Sheet {
    #[cfg(test)]
    pub fn new(view: [u32; 2], cells: [u16; 2]) -> io::Result<Self> {
        Self::for_scene(view, cells, Scene::demo())
    }

    pub fn for_scene(view: [u32; 2], cells: [u16; 2], scene: Arc<Scene>) -> io::Result<Self> {
        let [a, b, c, d, e, f] =
            OCTAVES.map(|octave| Band::for_scene(view, cells, octave, f64::INFINITY, &scene));
        let mut bands = [a?, b?, c?, d?, e?, f?];
        let minimum = RADIUS * 2_f64.powi(FULL_DENSITY_OCTAVE);
        let mut cap = RADIUS * 2_f64.powi(OCTAVES[BANDS - 1]);
        loop {
            let packed = Self::pack(view, cells, &bands, Arc::clone(&scene));
            if packed.is_ok() || cap <= minimum {
                return packed;
            }
            // Retain all patches. Cap the most expensive detail bands
            // before lower bands, and keep zoom-out and overview density.
            cap = (cap * 0.85).max(minimum);
            for (band, octave) in bands.iter_mut().zip(OCTAVES) {
                if octave > FULL_DENSITY_OCTAVE {
                    *band = Band::for_scene(view, cells, octave, cap, &scene)?;
                }
            }
        }
    }

    fn pack(
        view: [u32; 2],
        cells: [u16; 2],
        bands: &[Band; BANDS],
        scene: Arc<Scene>,
    ) -> io::Result<Self> {
        let grids = packing::pack(&bands.each_ref().map(|band| band.grid_size))?;
        let sizes: Vec<_> = bands
            .iter()
            .flat_map(|band| (0..band.changed.len()).map(move |i| band.patch_size(i)))
            .collect();
        let patches = packing::pack(&sizes)?;
        let square = |[w, h]: [usize; 2]| w * h;
        if 4 * (square(grids.size) + square(patches.size))
            > MAX_VIEWPORT_BYTES.saturating_sub(detail_text::extra_bytes(&scene) / 2)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Kitty textures exceed the viewport memory budget",
            ));
        }
        Ok(Self {
            bands: bands.clone(),
            scene,
            view,
            cells,
            grids,
            patches,
        })
    }

    pub fn size(&self, texture: Texture) -> [usize; 2] {
        match texture {
            Texture::Grid => self.grids.size,
            Texture::Patch => self.patches.size,
        }
    }

    pub fn scene(&self) -> &Arc<Scene> {
        &self.scene
    }

    pub fn frame(&self, camera: Camera) -> Frame {
        let index = (((camera.zoom + 4.0) / 8.0).floor() as i32 + 1) as usize;
        let band = self.bands[index].clone();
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
        let covers: Vec<_> = band
            .changed
            .iter()
            .map(|&[x, y]| {
                let [l, r] = axes[0].cells_covering(x)?;
                let [t, b] = axes[1].cells_covering(y)?;
                Some([l, t, r, b])
            })
            .collect();
        let cuts = [0, 1].map(|i| {
            let mut cuts = vec![0, axes[i].cells];
            for cover in covers.iter().flatten() {
                cuts.extend([cover[i], cover[i + 2]]);
            }
            cuts.sort_unstable();
            cuts.dedup();
            cuts
        });
        Frame {
            scene: Arc::clone(&self.scene),
            axes,
            band,
            grid: self.grids.offsets[index],
            patches: self.patches.offsets[index * covers.len()..(index + 1) * covers.len()]
                .to_vec(),
            covers,
            cuts,
        }
    }

    pub fn pixels(&self, texture: Texture) -> Vec<u8> {
        let [width, height] = self.size(texture);
        let mut pixels = vec![0; width * height];
        for (i, band) in self.bands.iter().enumerate() {
            let tile = island::tile(band.period, band.stroke);
            match texture {
                Texture::Grid => {
                    let [x, y] = self.grids.offsets[i];
                    band.draw(
                        &mut pixels[x + y * width..],
                        width,
                        &tile,
                        band.grid_size,
                        [-1; 2],
                    );
                }
                Texture::Patch => {
                    for t in 0..band.changed.len() {
                        let [x, y] = self.patches.offsets[i * self.scene.projects.len() + t];
                        let start = x + y * width;
                        let origin = band.patch_origin(t);
                        let size = band.patch_size(t);
                        band.draw(&mut pixels[start..], width, &tile, size, origin);
                        island::replace(
                            &mut pixels[start..],
                            width,
                            size,
                            origin,
                            &band.changed,
                            &self.scene,
                            Style {
                                period: band.period,
                                stroke: band.stroke,
                                mode: band.mode,
                            },
                        );
                    }
                }
            }
        }
        pixels
    }
}

#[derive(Clone)]
struct Band {
    grid_size: [usize; 2],
    period: [usize; 2],
    changed: Vec<Bounds>,
    apron: [usize; 2],
    stroke: f64,
    mode: Mode,
}

impl Band {
    #[cfg(test)]
    fn new(view: [u32; 2], cells: [u16; 2], octave: i32, radius_cap: f64) -> io::Result<Self> {
        Self::for_scene(view, cells, octave, radius_cap, &Scene::demo())
    }
    fn for_scene(
        view: [u32; 2],
        cells: [u16; 2],
        octave: i32,
        radius_cap: f64,
        scene: &Scene,
    ) -> io::Result<Self> {
        let radius = RADIUS * 2_f64.powi(octave);
        let min_radius = radius / 2_f64.sqrt();
        let [width, height] = view.map(f64::from);
        // One spare period lets every pan offset fit the repeating grid.
        let px_per_radius = radius
            .min(radius_cap)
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
        let min_vertical = period[1] as f64 / (2.0 * ratio);
        let mode = Mode::from_min_radius([min_radius, min_vertical]);
        let changed = if scene.demo {
            scene
                .projects
                .iter()
                .map(|p| island::stroke_bounds(period, stroke, &p.cells))
                .collect()
        } else {
            // A saved task can be moved far from its neighbors. Do not allocate
            // a single texture rectangle spanning all the empty space between them.
            scene
                .projects
                .iter()
                .flat_map(|p| p.cells.iter())
                .map(|cell| island::stroke_bounds(period, stroke, std::slice::from_ref(cell)))
                .collect()
        };
        // Allow the patch to extend to the next full cell and still have
        // matching grid texels outside every source cut for bilinear sampling.
        let apron = [0, 1].map(|i| crop[i].div_ceil(usize::from(cells[i])) + 2);
        Ok(Self {
            period,
            grid_size,
            changed,
            apron,
            stroke,
            mode,
        })
    }

    fn patch_origin(&self, territory: usize) -> [i64; 2] {
        [0, 1].map(|i| self.changed[territory][i][0] - self.apron[i] as i64)
    }

    fn patch_size(&self, territory: usize) -> [usize; 2] {
        [0, 1].map(|i| {
            let [lo, hi] = self.changed[territory][i];
            (hi - lo) as usize + 2 * self.apron[i]
        })
    }

    fn draw(
        &self,
        pixels: &mut [u8],
        stride: usize,
        tile: &[u8],
        [width, height]: [usize; 2],
        [ox, oy]: [i64; 2],
    ) {
        let [px, py] = self.period;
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
        // Canonical cuts avoid zero-source-width strips when a terminal
        // reports more cells than crop pixels.
        let canonical = |position| {
            let pixel = self.cut(position);
            if pixel == self.length {
                self.cells
            } else {
                (pixel * self.cells)
                    .saturating_sub(self.cells / 2)
                    .div_ceil(self.length)
            }
        };
        Some([canonical(left), canonical(right)])
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Placement {
    pub source: [usize; 4],
    pub dest: [usize; 4],
    pub texture: Texture,
}

pub(super) struct Frame {
    pub scene: Arc<Scene>,
    axes: [Axis; 2],
    band: Band,
    grid: [usize; 2],
    patches: Vec<[usize; 2]>,
    covers: Vec<Option<[usize; 4]>>,
    cuts: [Vec<usize>; 2],
}

impl Frame {
    pub fn detail(&self) -> bool {
        self.band.mode == Mode::Detail
    }

    pub fn shows(&self, territory: usize) -> bool {
        if self.scene.demo {
            return self.covers[territory].is_some();
        }
        let (q, r) = self.scene.projects[territory].cells[0];
        let x = self.cell(0, 1.5 * f64::from(q));
        let y = self.cell(1, ROOT3 * f64::from(2 * r + q) / 2.0);
        (-3.0..=self.axes[0].cells as f64 + 3.0).contains(&x)
            && (-2.0..=self.axes[1].cells as f64 + 2.0).contains(&y)
    }

    /// Project terminal cell coordinates through the same pieces Kitty scales.
    pub fn world(&self, i: usize, cell: f64) -> f64 {
        let axis = self.axes[i];
        let [a, b] = self.span(i, |cut| cut as f64 <= cell);
        let (x, y) = (axis.cut(a) as f64, axis.cut(b) as f64);
        let pixel = axis.start as f64 + x + (cell - a as f64) / (b - a) as f64 * (y - x);
        pixel * WORLD_PERIOD[i] / self.band.period[i] as f64
    }

    pub fn cell(&self, i: usize, world: f64) -> f64 {
        let axis = self.axes[i];
        let pixel = world / WORLD_PERIOD[i] * self.band.period[i] as f64 - axis.start as f64;
        let [a, b] = self.span(i, |cut| axis.cut(cut) as f64 <= pixel);
        let (x, y) = (axis.cut(a) as f64, axis.cut(b) as f64);
        a as f64 + (pixel - x) / (y - x) * (b - a) as f64
    }

    fn span(&self, i: usize, before: impl Fn(usize) -> bool) -> [usize; 2] {
        let cuts = &self.cuts[i];
        let next = cuts
            .partition_point(|&cut| before(cut))
            .clamp(1, cuts.len() - 1);
        [cuts[next - 1], cuts[next]]
    }

    /// Neighboring rectangles use identical cuts along every shared edge.
    pub fn placements(&self) -> impl Iterator<Item = Placement> + '_ {
        self.cuts[1].windows(2).flat_map(move |row| {
            self.cuts[0]
                .windows(2)
                .map(move |col| self.place([col[0], row[0], col[1], row[1]]))
        })
    }

    fn place(&self, [l, t, r, b]: [usize; 4]) -> Placement {
        let [x, y] = self.axes;
        let start = [x.cut(l), y.cut(t)];
        let end = [x.cut(r), y.cut(b)];
        let patch = self.covers.iter().position(|cover| {
            cover.is_some_and(|[left, top, right, bottom]| {
                left <= l && top <= t && r <= right && b <= bottom
            })
        });
        let phase = [x.start, y.start];
        let (texture, [sx, sy]) = if let Some(patch) = patch {
            let origin = self.band.patch_origin(patch);
            (
                Texture::Patch,
                [0, 1].map(|i| {
                    self.patches[patch][i] + (phase[i] + start[i] as i64 - origin[i]) as usize
                }),
            )
        } else {
            (
                Texture::Grid,
                [0, 1].map(|i| {
                    self.grid[i]
                        + 1
                        + start[i]
                        + phase[i].rem_euclid(self.band.period[i] as i64) as usize
                }),
            )
        };
        Placement {
            source: [sx, sy, end[0] - start[0], end[1] - start[1]],
            dest: [l, t, r - l, b - t],
            texture,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORDINARY: ([u32; 2], [u16; 2]) = ([800, 496], [100, 31]);
    const WIDE: ([u32; 2], [u16; 2]) = ([1872, 1040], [234, 65]);

    #[test]
    fn detail_starts_at_the_first_readable_band_on_regular_and_retina_views() {
        for (view, cells) in [ORDINARY, WIDE, ([3744, 2080], [234, 65])] {
            let sheet = Sheet::new(view, cells).unwrap();
            for (zoom, detail) in [(-12.0, false), (11.99, false), (12.0, true), (28.0, true)] {
                let frame = sheet.frame(Camera {
                    zoom,
                    ..Camera::default()
                });
                assert_eq!(frame.detail(), detail, "view {view:?}, zoom {zoom}");
            }
        }
    }

    #[test]
    fn compact_views_fit_retained_textures_at_every_zoom_band() {
        for (view, cells) in [([320, 384], [40, 24]), ([480, 384], [40, 16])] {
            let sheet = Sheet::new(view, cells).unwrap();
            let area = |texture| {
                let [w, h] = sheet.size(texture);
                w * h
            };
            assert!(4 * (area(Texture::Grid) + area(Texture::Patch)) <= MAX_VIEWPORT_BYTES);
            for (index, band) in sheet.bands.iter().enumerate() {
                let octave = index as i32 - 1;
                let original = Band::new(view, cells, octave, f64::INFINITY).unwrap();
                if octave <= FULL_DENSITY_OCTAVE {
                    assert_eq!(band.period, original.period, "compact view {view:?}");
                }
                let frame = sheet.frame(Camera {
                    zoom: f64::from(octave * 8).min(MAX_ZOOM),
                    ..Camera::default()
                });
                let covered: usize = frame.placements().map(|p| p.dest[2] * p.dest[3]).sum();
                assert_eq!(covered, usize::from(cells[0]) * usize::from(cells[1]));
            }
        }
    }

    #[test]
    fn packing_overflow_preserves_overview_bands() {
        let (view, cells) = ([300, 360], [25, 15]);
        let sheet = Sheet::new(view, cells).unwrap();
        for (index, band) in sheet.bands.iter().enumerate() {
            let octave = index as i32 - 1;
            let original = Band::new(view, cells, octave, f64::INFINITY).unwrap();
            if octave == OCTAVES[BANDS - 1] {
                assert!(band.period[0] < original.period[0]);
            } else if octave <= FULL_DENSITY_OCTAVE {
                assert_eq!(band.period, original.period);
            }
        }
    }

    #[test]
    fn wide_overview_contains_all_twenty_territory_patches() {
        let (view, cells) = WIDE;
        let sheet = Sheet::new(view, cells).unwrap();
        let frame = sheet.frame(Camera {
            zoom: MIN_ZOOM,
            ..Camera::default()
        });
        assert!((0..COUNT).all(|i| frame.shows(i)));
    }

    #[test]
    fn sharp_grid_retains_reference_crop_sizes() {
        for ((view, cells), expected) in [
            (ORDINARY, [[800, 496], [734, 455]]),
            (WIDE, [[1394, 774], [1278, 710]]),
        ] {
            let sheet = Sheet::new(view, cells).unwrap();
            for (zoom, size) in [0.0, 1.0].into_iter().zip(expected) {
                let frame = sheet.frame(Camera {
                    x: 1000.0,
                    zoom,
                    ..Camera::default()
                });
                let mut placements = frame.placements();
                let grid = placements.next().unwrap();
                assert_eq!(grid.texture, Texture::Grid);
                assert_eq!(grid.source[2..], size, "{view:?} at zoom {zoom}");
                assert!(
                    placements.next().is_none(),
                    "a distant camera needs only the grid"
                );
            }
        }
    }

    #[test]
    fn placements_partition_clipped_distant_and_subpixel_views() {
        for (view, cells) in [ORDINARY, WIDE, ([128, 1200], [128, 4]), ([8, 16], [1, 1])] {
            let sheet = Sheet::new(view, cells).unwrap();
            let area = |texture| {
                let [w, h] = sheet.size(texture);
                w * h
            };
            assert!(4 * (area(Texture::Grid) + area(Texture::Patch)) <= MAX_VIEWPORT_BYTES);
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
                        let placements: Vec<_> = frame.placements().collect();
                        let mut area = 0;
                        assert!(placements.len() <= (2 * COUNT + 1).pow(2));
                        for (i, p) in placements.iter().enumerate() {
                            let [l, t, w, h] = p.dest;
                            let [sx, sy, sw, sh] = p.source;
                            let [tw, th] = sheet.size(p.texture);
                            assert!(sw > 0 && sh > 0 && sx > 0 && sy > 0);
                            assert!(sx + sw < tw && sy + sh < th);
                            assert!(
                                l + w <= usize::from(cells[0]) && t + h <= usize::from(cells[1])
                            );
                            area += w * h;
                            for p in &placements[..i] {
                                let [l2, t2, w2, h2] = p.dest;
                                assert!(l + w <= l2 || l2 + w2 <= l || t + h <= t2 || t2 + h2 <= t);
                            }
                            if x.abs() == 1000.0 || y.abs() == 1000.0 {
                                assert_eq!(p.texture, Texture::Grid, "territories must not repeat");
                            }
                        }
                        assert_eq!(area, usize::from(cells[0]) * usize::from(cells[1]));
                    }
                }
            }
        }
        let side = u32::from(u16::MAX);
        assert!(
            matches!(Sheet::new([side, side - 1], [234, 65]), Err(error) if error.kind() == io::ErrorKind::InvalidInput)
        );
    }

    #[test]
    fn shared_cuts_preserve_neighbor_texels_across_grid_and_patches() {
        let (view, cells) = WIDE;
        let sheet = Sheet::new(view, cells).unwrap();
        let grid = sheet.pixels(Texture::Grid);
        let patch = sheet.pixels(Texture::Patch);
        let texel = |p: Placement, x, y| {
            let pixels = match p.texture {
                Texture::Grid => &grid,
                Texture::Patch => &patch,
            };
            pixels[y * sheet.size(p.texture)[0] + x]
        };
        for zoom in [0.0, 0.75, 3.99, 4.0, 11.99, 12.0, 19.99, 20.0] {
            let frame = sheet.frame(Camera {
                x: -0.33,
                y: 0.29,
                zoom,
            });
            let cols = frame.cuts[0].len() - 1;
            let placements: Vec<_> = frame.placements().collect();
            assert!(placements.iter().any(|p| p.texture == Texture::Patch));
            for (i, &p) in placements.iter().enumerate() {
                let [px, py, pw, ph] = p.source;
                if i % cols + 1 < cols {
                    let q = placements[i + 1];
                    let [qx, qy, _, qh] = q.source;
                    assert_eq!(ph, qh);
                    for y in 0..ph {
                        for sample in 0..=1 {
                            assert_eq!(
                                texel(p, px + pw - 1 + sample, py + y),
                                texel(q, qx - 1 + sample, qy + y),
                                "vertical join at zoom {zoom}, placement {i}",
                            );
                        }
                    }
                }
                if let Some(&q) = placements.get(i + cols) {
                    let [qx, qy, qw, _] = q.source;
                    assert_eq!(pw, qw);
                    for x in 0..pw {
                        for sample in 0..=1 {
                            assert_eq!(
                                texel(p, px + x, py + ph - 1 + sample),
                                texel(q, qx + x, qy - 1 + sample),
                                "horizontal join at zoom {zoom}, placement {i}",
                            );
                        }
                    }
                }
            }
        }
    }
}
