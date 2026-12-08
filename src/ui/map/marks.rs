//! Status mark icons: Phosphor Bold glyphs, rasterized once into one texture.

use ab_glyph::{Font, FontRef, GlyphId, OutlinedGlyph, PxScale};
use eframe::egui::{
    Color32, ColorImage, Context, Pos2, Rect, TextureHandle, TextureId, TextureOptions, Vec2, pos2,
    vec2,
};
use egui_phosphor::bold;

use super::TILT;

/// egui-wgpu 0.31 makes each texture with one mip level and ignores
/// `TextureOptions::mipmap_mode`, so the atlas holds its own levels. See
/// <https://github.com/emilk/egui/blob/0.31.1/crates/egui-wgpu/src/renderer.rs>.
/// Each level is half the size of the level before it, so the sampler never shrinks a level
/// more than twofold.
const LEVELS: usize = 6;
/// Transparent texels around each glyph, so linear filtering does not read a neighbor.
const MARGIN: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Icon {
    Prohibit,
    X,
    HandPalm,
}

impl Icon {
    const ALL: [Self; 3] = [Self::Prohibit, Self::X, Self::HandPalm];

    /// The position in `ALL`, which is in declaration order.
    fn index(self) -> usize {
        self as usize
    }

    fn glyph(self) -> char {
        let text = match self {
            Self::Prohibit => bold::PROHIBIT,
            Self::X => bold::X,
            Self::HandPalm => bold::HAND_PALM,
        };
        text.chars()
            .next()
            .expect("a Phosphor icon is one character")
    }
}

const _: () = {
    let mut index = 0;
    while index < Icon::ALL.len() {
        assert!(
            Icon::ALL[index] as usize == index,
            "Icon::ALL is in declaration order"
        );
        index += 1;
    }
};

#[derive(Clone, Copy, Debug)]
struct Sprite {
    /// The ink size before the tilt, with a longer side of 1.
    face: Vec2,
    /// The ink rect of each level, largest first.
    uv: [Rect; LEVELS],
}

pub(super) struct MarkAtlas {
    texture: TextureHandle,
    sprites: [Sprite; Icon::ALL.len()],
    largest: f32,
}

impl MarkAtlas {
    /// `largest` is the longer ink side of the largest level in texels, before the tilt.
    pub(super) fn load(ctx: &Context, largest: f32) -> Self {
        let (image, sprites) = rasterize(largest);
        Self {
            texture: ctx.load_texture("status-marks", image, TextureOptions::LINEAR),
            sprites,
            largest,
        }
    }

    pub(super) fn texture_id(&self) -> TextureId {
        self.texture.id()
    }

    /// Returns the screen rect and the texture rect of a mark that lies on the tilted top
    /// face, with `longer` points as the longer ink side before the tilt.
    pub(super) fn quad(
        &self,
        icon: Icon,
        center: Pos2,
        longer: f32,
        pixels_per_point: f32,
    ) -> (Rect, Rect) {
        let face = self.sprites[icon.index()].face * longer;
        let rect = Rect::from_center_size(center, vec2(face.x, face.y * TILT));
        (rect, self.uv(icon, longer * pixels_per_point))
    }

    /// The ink rect of the smallest level that has at least `pixels` texels on its longer
    /// side, or of the largest level.
    fn uv(&self, icon: Icon, pixels: f32) -> Rect {
        let level = (self.largest / pixels).log2().floor();
        self.sprites[icon.index()].uv[level.clamp(0.0, (LEVELS - 1) as f32) as usize]
    }
}

/// A glyph outlined at one level, with its exact ink rect inside its whole-texel bounds.
struct Outlined {
    glyph: OutlinedGlyph,
    ink: Rect,
}

impl Outlined {
    /// `bounds` is the outline box in font units, and `longer` the longer ink side in texels.
    fn new(font: &FontRef<'_>, id: GlyphId, bounds: ab_glyph::Rect, longer: f32) -> Self {
        let units = ink_units(bounds);
        let per_unit = longer / units.max_elem();
        // The raster has the tilt of the drawn mark, so a texel covers the same number
        // of screen pixels on both axes.
        let scale = per_unit * font.height_unscaled();
        let glyph = font
            .outline_glyph(id.with_scale(PxScale {
                x: scale,
                y: scale * TILT,
            }))
            .expect("a Phosphor icon has an outline");
        let texels = glyph.px_bounds();
        let min = pos2(
            bounds.min.x * per_unit - texels.min.x,
            -bounds.min.y * per_unit * TILT - texels.min.y,
        );
        Self {
            glyph,
            ink: Rect::from_min_size(min, vec2(units.x, units.y * TILT) * per_unit),
        }
    }

    fn texels(&self) -> [usize; 2] {
        let bounds = self.glyph.px_bounds();
        [bounds.width() as usize, bounds.height() as usize]
    }
}

// ab_glyph puts the top edge, the largest font y, in `bounds.min.y`.
// Font units point up, and texels point down.
fn ink_units(bounds: ab_glyph::Rect) -> Vec2 {
    vec2(bounds.max.x - bounds.min.x, bounds.min.y - bounds.max.y)
}

/// Draws every icon at every level into one image whose texels are the glyph coverage.
/// Each level of glyphs fills one row of the image.
fn rasterize(largest: f32) -> (ColorImage, [Sprite; Icon::ALL.len()]) {
    let font = FontRef::try_from_slice(egui_phosphor::Variant::Bold.font_bytes())
        .expect("Phosphor Bold is a valid font");
    let outlines = Icon::ALL.map(|icon| {
        let id = font.glyph_id(icon.glyph());
        let outline = font.outline(id).expect("a Phosphor icon has an outline");
        (id, outline.bounds)
    });
    let mut cells = Vec::with_capacity(LEVELS * Icon::ALL.len());
    let (mut width, mut height) = (0, 0);
    for level in 0..LEVELS {
        let longer = largest / f32::powi(2.0, level as i32);
        let (mut left, mut row) = (0, 0);
        for icon in Icon::ALL {
            let (id, bounds) = outlines[icon.index()];
            let outlined = Outlined::new(&font, id, bounds, longer);
            let [w, h] = outlined.texels();
            cells.push((level, icon, outlined, [left + MARGIN, height + MARGIN]));
            left += w + 2 * MARGIN;
            row = row.max(h + 2 * MARGIN);
        }
        width = width.max(left);
        height += row;
    }

    let mut image = ColorImage::new([width, height], Color32::TRANSPARENT);
    let mut sprites = outlines.map(|(_, bounds)| {
        let units = ink_units(bounds);
        Sprite {
            face: units / units.max_elem(),
            uv: [Rect::NOTHING; LEVELS],
        }
    });
    let size = vec2(width as f32, height as f32);
    for (level, icon, outlined, [x, y]) in cells {
        outlined.glyph.draw(|gx, gy, coverage| {
            let alpha = (coverage.min(1.0) * 255.0).round() as u8;
            // The egui font atlas uses this encoding too: the shader multiplies the vertex
            // color by the texel as it is stored. `Color32::from_white_alpha` gamma-encodes
            // the color channels, which gives the edges a light rim.
            image[(x + gx as usize, y + gy as usize)] =
                Color32::from_rgba_premultiplied(alpha, alpha, alpha, alpha);
        });
        let ink = outlined.ink.translate(vec2(x as f32, y as f32));
        sprites[icon.index()].uv[level] = Rect::from_min_max(
            (ink.min.to_vec2() / size).to_pos2(),
            (ink.max.to_vec2() / size).to_pos2(),
        );
    }
    (image, sprites)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LARGEST: f32 = 286.0;

    fn alpha(image: &ColorImage, x: f32, y: f32) -> u8 {
        image[(x as usize, y as usize)].a()
    }

    #[test]
    fn each_level_of_each_icon_is_cropped_to_the_ink_of_its_glyph() {
        let (image, sprites) = rasterize(LARGEST);
        assert!(
            image
                .pixels
                .iter()
                .all(|texel| texel.to_array() == [texel.a(); 4]),
            "each texel holds the coverage in all four channels"
        );
        let size = vec2(image.size[0] as f32, image.size[1] as f32);
        // `ring` tells if there is ink at the top and the left of the ink box, as in the circle
        // of the prohibit sign. Levels 4 and 5 are too small for solid ink at those points.
        // The aspect alone tells the hand from the square icons.
        for (icon, aspect, ring) in [
            (Icon::Prohibit, 1.0, Some(true)),
            (Icon::X, 1.0, Some(false)),
            (Icon::HandPalm, 0.79, None),
        ] {
            for (level, uv) in sprites[icon.index()].uv.iter().enumerate() {
                let ink = Rect::from_min_max(
                    (uv.min.to_vec2() * size).to_pos2(),
                    (uv.max.to_vec2() * size).to_pos2(),
                );
                let face = vec2(ink.width(), ink.height() / TILT);
                let longer = LARGEST / f32::powi(2.0, level as i32);
                assert!(
                    (face.max_elem() - longer).abs() < 0.01,
                    "{icon:?} level {level} is {face:?}"
                );
                assert!(
                    (face.x / face.y - aspect).abs() < 0.02,
                    "{icon:?} level {level} is {face:?}"
                );

                let cell = Rect::from_min_max(ink.min.floor(), ink.max.ceil());
                let mut covered = Rect::NOTHING;
                let around = cell.expand(MARGIN as f32);
                for y in around.min.y as usize..around.max.y as usize {
                    for x in around.min.x as usize..around.max.x as usize {
                        let texel = pos2(x as f32, y as f32);
                        if image[(x, y)].a() > 0 {
                            assert!(
                                cell.contains(texel + Vec2::splat(0.5)),
                                "{icon:?} level {level} has ink in its margin at {texel:?}"
                            );
                            covered.extend_with(texel);
                            covered.extend_with(texel + Vec2::splat(1.0));
                        }
                    }
                }
                assert!(covered.is_positive(), "{icon:?} level {level} has no ink");
                assert!(
                    (covered.min - ink.min).length() < 1.5
                        && (covered.max - ink.max).length() < 1.5,
                    "{icon:?} level {level} has ink in {covered:?}, not {ink:?}"
                );

                if let Some(ring) = ring
                    && level <= 3
                {
                    let top = alpha(&image, ink.center().x, ink.min.y + 0.06 * ink.height());
                    let left = alpha(&image, ink.min.x + 0.06 * ink.width(), ink.center().y);
                    assert_eq!(
                        (top > 127, left > 127),
                        (ring, ring),
                        "{icon:?} level {level} ring"
                    );
                }
            }
        }
    }

    #[test]
    fn a_mark_uses_the_smallest_level_that_is_not_smaller_than_the_mark() {
        let atlas = MarkAtlas::load(&Context::default(), LARGEST);
        for icon in Icon::ALL {
            for (pixels, level) in [
                (LARGEST, 0),
                (LARGEST / 2.0, 1),
                (LARGEST / 2.0 + 0.5, 0),
                (3.0 * LARGEST, 0),
                (1.0, LEVELS - 1),
            ] {
                assert_eq!(
                    atlas.uv(icon, pixels),
                    atlas.sprites[icon.index()].uv[level],
                    "{icon:?} at {pixels} pixels"
                );
            }
        }
    }
}
