//! Clipped terminal-cell drawing; text cells remain intact beneath the crosshair.
use super::{
    geometry::{BoxArea, Camera},
    hex::Hex,
};
use ratatui::{buffer::Buffer, layout::Rect, style::Style};
use std::collections::HashMap;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, Debug)]
pub(super) enum Interior {
    Preserve,
    Clear,
}

pub(super) struct Paint {
    pub buffer: Buffer,
    pub clip: BoxArea,
    protected: Vec<bool>,
}
impl Paint {
    pub fn new(area: Rect) -> Self {
        Self {
            buffer: Buffer::empty(area),
            clip: BoxArea {
                x: i32::from(area.x),
                y: i32::from(area.y),
                w: i32::from(area.width),
                h: i32::from(area.height),
            },
            protected: vec![false; usize::from(area.width) * usize::from(area.height)],
        }
    }
    fn index(&self, x: i32, y: i32) -> Option<usize> {
        let area = self.buffer.area;
        if x < i32::from(area.x)
            || x >= i32::from(area.right())
            || y < i32::from(area.y)
            || y >= i32::from(area.bottom())
        {
            return None;
        }
        Some(
            (y - i32::from(area.y)) as usize * usize::from(area.width)
                + (x - i32::from(area.x)) as usize,
        )
    }
    /// Known single-cell geometry bypasses grapheme processing and clears text protection.
    fn cells(&mut self, left: i32, right: i32, y: i32, symbol: &str, style: Style) {
        if y < self.clip.y || y >= self.clip.y + self.clip.h {
            return;
        }
        let left = left.max(self.clip.x).max(i32::from(self.buffer.area.x));
        let right = right
            .min(self.clip.x + self.clip.w)
            .min(i32::from(self.buffer.area.right()));
        if left >= right {
            return;
        }
        let Some(start) = self.index(left, y) else {
            return;
        };
        let end = start + (right - left) as usize;
        for (cell, protected) in self.buffer.content[start..end]
            .iter_mut()
            .zip(&mut self.protected[start..end])
        {
            cell.set_symbol(symbol).set_style(style);
            *protected = false;
        }
    }
    pub fn text(&mut self, x: i32, y: i32, text: &str, style: Style, protect: bool) {
        let mut column = x;
        for grapheme in text.graphemes(true) {
            let width = grapheme.width() as i32;
            if width == 0 {
                continue;
            }
            if self.clip.contains(column, y)
                && self.clip.contains(column + width - 1, y)
                && let (Some(start), Some(_)) =
                    (self.index(column, y), self.index(column + width - 1, y))
            {
                self.buffer.content[start]
                    .set_symbol(grapheme)
                    .set_style(style);
                for offset in 0..width as usize {
                    self.protected[start + offset] = protect;
                    if offset > 0 {
                        self.buffer.content[start + offset]
                            .set_symbol(" ")
                            .set_style(style);
                    }
                }
            }
            column += width;
        }
    }
    pub fn box_at(&mut self, b: BoxArea, label: &str, style: Style) {
        if b.w < 3 || b.h < 3 {
            return;
        }
        let left = b.x.max(self.clip.x);
        let right = (b.x + b.w).min(self.clip.x + self.clip.w);
        let top = b.y.max(self.clip.y);
        let bottom = (b.y + b.h).min(self.clip.y + self.clip.h);
        if left >= right || top >= bottom {
            return;
        }
        for y in top..bottom {
            if y == b.y || y == b.y + b.h - 1 {
                self.cells(left, right, y, "─", style);
            } else {
                self.cells(left, right, y, " ", style);
            }
            let left_symbol = if y == b.y {
                "┌"
            } else if y == b.y + b.h - 1 {
                "└"
            } else {
                "│"
            };
            let right_symbol = if y == b.y {
                "┐"
            } else if y == b.y + b.h - 1 {
                "┘"
            } else {
                "│"
            };
            self.cells(b.x, b.x + 1, y, left_symbol, style);
            self.cells(b.x + b.w - 1, b.x + b.w, y, right_symbol, style);
        }
        self.line(b.x + 2, b.y, label, (b.w - 4).max(0), style);
    }
    /// Rasterize only visible polygon rows; world coordinates never become iteration bounds.
    pub fn hex(&mut self, hex: Hex, camera: &Camera, area: Rect, interior: Interior, style: Style) {
        let (_, top) = camera.point(area, hex.x, hex.y - hex.half_height());
        let (_, bottom) = camera.point(area, hex.x, hex.y + hex.half_height());
        let scale = camera.scale();
        let center_x = f64::from(area.x + area.width / 2);
        let span = |row| hex.screen_row(camera, area, row);
        for y in top.max(self.clip.y)..=bottom.min(self.clip.y + self.clip.h - 1) {
            let (left, right, world_y) = span(y);
            if right < self.clip.x || left >= self.clip.x + self.clip.w {
                continue;
            }
            let first = left.max(self.clip.x);
            let last = right.min(self.clip.x + self.clip.w - 1);
            if matches!(interior, Interior::Clear) {
                let inside =
                    |x| hex.contains(camera.x + (f64::from(x) - center_x) / scale, world_y);
                let mut clear_first = first;
                let mut clear_last = last;
                // A convex polygon row is one contiguous span; only rounded endpoints can be outside.
                while clear_first <= clear_last && !inside(clear_first) {
                    clear_first += 1;
                }
                while clear_last >= clear_first && !inside(clear_last) {
                    clear_last -= 1;
                }
                self.cells(clear_first, clear_last + 1, y, " ", style);
            }
            if y == top || y == bottom {
                self.cells(first, last + 1, y, "─", style);
            } else {
                let (previous_left, previous_right, _) = span(y - 1);
                for (from, to, symbol) in [
                    (
                        left.min(previous_left),
                        left.max(previous_left),
                        if world_y < hex.y { "/" } else { "\\" },
                    ),
                    (
                        right.min(previous_right),
                        right.max(previous_right),
                        if world_y < hex.y { "\\" } else { "/" },
                    ),
                ] {
                    self.cells(from, to + 1, y, symbol, style);
                }
            }
        }
    }
    pub fn line(&mut self, x: i32, y: i32, text: &str, width: i32, style: Style) {
        let old = self.clip;
        let right = (x + width).min(old.x + old.w);
        self.clip.w = (right - old.x).max(0);
        self.text(x, y, text, style, true);
        self.clip = old;
    }
    pub fn crosshair(&mut self, x: i32, y: i32, inside: bool, style: Style) {
        for (dx, dy, ch) in [
            (-2, 0, "─"),
            (2, 0, "─"),
            (0, -1, "│"),
            (0, 1, "│"),
            (0, 0, "+"),
        ] {
            if inside && (dx != 0 || dy != 0) {
                continue;
            }
            let pos = ((x + dx) as u16, (y + dy) as u16);
            if let Some(cell) = self.buffer.cell(pos) {
                let empty = cell.symbol() == " ";
                if self
                    .index(x + dx, y + dy)
                    .is_some_and(|index| self.protected[index])
                    || !empty
                {
                    if dx == 0
                        && dy == 0
                        && let Some(cell) = self.buffer.cell_mut(pos)
                    {
                        cell.set_style(style.add_modifier(ratatui::style::Modifier::REVERSED));
                    }
                } else {
                    self.cells(x + dx, x + dx + 1, y + dy, ch, style);
                }
            }
        }
    }
    pub fn routes(&mut self, routes: &[Vec<(i32, i32)>], style: Style) {
        let mut masks: HashMap<(i32, i32), u8> = HashMap::new();
        for points in routes {
            for pair in points.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                // Enumerate only viewport cells, including connections to offscreen neighbours.
                if a.1 == b.1 {
                    let y = a.1;
                    if y < self.clip.y || y >= self.clip.y + self.clip.h {
                        continue;
                    }
                    let low = a.0.min(b.0);
                    let high = a.0.max(b.0);
                    for x in low.max(self.clip.x)..=high.min(self.clip.x + self.clip.w - 1) {
                        let mask = (u8::from(x > low) * 8) | (u8::from(x < high) * 2);
                        *masks.entry((x, y)).or_default() |= mask;
                    }
                } else if a.0 == b.0 {
                    let x = a.0;
                    if x < self.clip.x || x >= self.clip.x + self.clip.w {
                        continue;
                    }
                    let low = a.1.min(b.1);
                    let high = a.1.max(b.1);
                    for y in low.max(self.clip.y)..=high.min(self.clip.y + self.clip.h - 1) {
                        let mask = u8::from(y > low) | (u8::from(y < high) * 4);
                        *masks.entry((x, y)).or_default() |= mask;
                    }
                }
            }
        }
        for ((x, y), mask) in masks {
            let ch = match mask {
                1 | 4 | 5 => "│",
                2 | 8 | 10 => "─",
                6 => "┌",
                12 => "┐",
                3 => "└",
                9 => "┘",
                7 => "├",
                13 => "┤",
                14 => "┬",
                11 => "┴",
                15 => "┼",
                _ => " ",
            };
            self.cells(x, x + 1, y, ch, style);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn huge_boxes_and_routes_only_visit_the_viewport() {
        let mut paint = Paint::new(Rect::new(0, 0, 20, 8));
        paint.box_at(
            BoxArea {
                x: -8_000_000,
                y: 2,
                w: 8_000_010,
                h: 4_000_000,
            },
            "offscreen label",
            Style::new(),
        );
        assert_eq!(paint.buffer[(0, 2)].symbol(), "─");
        assert_eq!(paint.buffer[(9, 2)].symbol(), "┐");
        assert_eq!(paint.buffer[(9, 3)].symbol(), "│");
        let before = paint.buffer.clone();
        paint.box_at(
            BoxArea {
                x: 1_000_000,
                y: 1_000_000,
                w: 8_000_000,
                h: 4_000_000,
            },
            "invisible",
            Style::new(),
        );
        assert_eq!(paint.buffer, before);
        paint.routes(&[vec![(-8_000_000, 6), (8_000_000, 6)]], Style::new());
        assert!((0..20).all(|x| paint.buffer[(x, 6)].symbol() == "─"));
    }
    #[test]
    fn graphemes_and_spaces_survive_crosshair_and_wide_clipping() {
        let mut paint = Paint::new(Rect::new(0, 0, 16, 4));
        paint.text(1, 1, "e\u{301} 👩‍💻", Style::new(), true);
        paint.crosshair(2, 1, false, Style::new());
        assert_eq!(paint.buffer[(1, 1)].symbol(), "e\u{301}");
        assert_eq!(paint.buffer[(2, 1)].symbol(), " ");
        assert_eq!(paint.buffer[(3, 1)].symbol(), "👩‍💻");
        paint.text(15, 3, "界", Style::new(), true);
        assert_eq!(
            paint.buffer[(15, 3)].symbol(),
            " ",
            "never draw half a wide grapheme"
        );
    }
    #[test]
    fn orthogonal_routes_meet_ports_and_preserve_loop_junctions() {
        let mut paint = Paint::new(Rect::new(0, 0, 20, 12));
        paint.routes(
            &[
                vec![(6, 3), (10, 3)],
                vec![(6, 3), (8, 3), (8, 8), (4, 8), (4, 6)],
            ],
            Style::new(),
        );
        paint.box_at(
            BoxArea {
                x: 1,
                y: 1,
                w: 5,
                h: 5,
            },
            "",
            Style::new(),
        );
        paint.box_at(
            BoxArea {
                x: 11,
                y: 1,
                w: 5,
                h: 5,
            },
            "",
            Style::new(),
        );
        assert_eq!(paint.buffer[(5, 3)].symbol(), "│");
        assert_eq!(paint.buffer[(6, 3)].symbol(), "─");
        assert_eq!(paint.buffer[(8, 3)].symbol(), "┬");
        assert_eq!(paint.buffer[(8, 8)].symbol(), "┘");
        assert_eq!(paint.buffer[(4, 8)].symbol(), "└");
        assert_eq!(paint.buffer[(10, 3)].symbol(), "─");
        assert_eq!(paint.buffer[(11, 3)].symbol(), "│");
    }
}

#[cfg(test)]
mod hex_tests {
    use super::*;
    #[test]
    fn populated_polygon_clears_its_interior_and_preserves_outside_shoulders() {
        let area = Rect::new(0, 0, 90, 32);
        let camera = Camera {
            x: 0.0,
            y: 0.0,
            zoom: 0,
        };
        let hex = Hex {
            x: 0.0,
            y: 0.0,
            radius: 256.0,
        };
        let mut paint = Paint::new(area);
        for cell in &mut paint.buffer.content {
            cell.set_symbol("X");
        }
        paint.hex(
            hex,
            &camera,
            area,
            Interior::Clear,
            crate::tui::style::EMPHASIS,
        );
        assert_eq!(
            paint.buffer[(45, 16)].symbol(),
            " ",
            "opaque polygon interior"
        );
        assert_eq!(
            paint.buffer[(0, 0)].symbol(),
            "X",
            "outside shoulder is not cleared"
        );
        assert!(paint.buffer.content.iter().any(|cell| cell.symbol() == "/"));
        assert!(
            paint
                .buffer
                .content
                .iter()
                .any(|cell| cell.symbol() == "\\")
        );
        assert!(paint.buffer.content.iter().any(|cell| cell.symbol() == "─"));
    }
    #[test]
    fn extreme_hexes_draw_only_visible_cells_and_reverse_camera_restores_the_field() {
        let area = Rect::new(0, 0, 80, 24);
        let mut camera = Camera {
            x: 2_000_000.0,
            y: 2_000_000.0,
            zoom: 40,
        };
        let mut paint = Paint::new(area);
        paint.hex(
            Hex {
                x: 0.0,
                y: 0.0,
                radius: 8_000_000.0,
            },
            &camera,
            area,
            Interior::Clear,
            Style::new(),
        );
        assert!(
            paint.buffer.content.iter().all(|cell| cell.symbol() == " "),
            "huge enclosing polygon has no visible edge"
        );
        paint.hex(
            Hex {
                x: -2_000_000.0,
                y: -2_000_000.0,
                radius: 256.0,
            },
            &camera,
            area,
            Interior::Preserve,
            Style::new(),
        );
        assert!(
            paint.buffer.content.iter().all(|cell| cell.symbol() == " "),
            "offscreen polygon does no drawing"
        );
        camera.x = 50.0;
        camera.y = 70.0;
        camera.zoom = 0;
        let field = |camera: &Camera| {
            let mut paint = Paint::new(area);
            for hex in super::super::hex::visible(camera, area) {
                paint.hex(hex, camera, area, Interior::Preserve, Style::new());
            }
            paint.buffer
        };
        let before = field(&camera);
        camera.pan(1, 1);
        camera.zoom(1);
        camera.zoom(-1);
        camera.pan(-1, -1);
        assert_eq!(
            field(&camera),
            before,
            "field shares the reversible world transform"
        );
    }
}

#[cfg(test)]
mod equivalence_tests {
    use super::*;
    use ratatui::style::Modifier;
    #[test]
    fn clipped_geometry_preserves_text_path_cells_styles_and_protection() {
        let area = Rect::new(7, 4, 30, 12);
        let mut fast = Paint::new(area);
        let mut reference = Paint::new(area);
        let initial = Style::new().add_modifier(Modifier::BOLD);
        for paint in [&mut fast, &mut reference] {
            paint.text(8, 7, "e\u{301} 👩‍💻 with spaces", initial, true);
        }
        let b = BoxArea {
            x: -8_000_000,
            y: 5,
            w: 8_000_026,
            h: 10,
        };
        let style = Style::new().add_modifier(Modifier::DIM);
        fast.box_at(b, "label", style);
        for y in b.y.max(reference.clip.y)..(b.y + b.h).min(reference.clip.y + reference.clip.h) {
            for x in b.x.max(reference.clip.x)..(b.x + b.w).min(reference.clip.x + reference.clip.w)
            {
                let symbol = match (x == b.x, x == b.x + b.w - 1, y == b.y, y == b.y + b.h - 1) {
                    (true, _, true, _) => "┌",
                    (_, true, true, _) => "┐",
                    (true, _, _, true) => "└",
                    (_, true, _, true) => "┘",
                    (_, _, true, _) | (_, _, _, true) => "─",
                    (true, _, _, _) | (_, true, _, _) => "│",
                    _ => " ",
                };
                reference.text(x, y, symbol, style, false);
            }
        }
        reference.line(b.x + 2, b.y, "label", b.w - 4, style);
        assert_eq!(fast.buffer, reference.buffer);
        assert_eq!(fast.protected, reference.protected);
        for (x, y) in [(12, 5), (17, 6), (14, 9)] {
            fast.crosshair(x, y, false, initial);
            reference.crosshair(x, y, false, initial);
        }
        assert_eq!(
            fast.buffer, reference.buffer,
            "crosshair respects the same text and space mask"
        );
    }
    #[test]
    fn polygon_span_clear_matches_individual_cell_containment() {
        let area = Rect::new(5, 7, 40, 16);
        for zoom in [-7, -3, 0, 8, 40] {
            let camera = Camera {
                x: 12.25,
                y: -8.5,
                zoom,
            };
            let hex = Hex {
                x: 23.0,
                y: 31.5,
                radius: 256.0,
            };
            let style = Style::new().add_modifier(Modifier::DIM);
            let mut fast = Paint::new(area);
            let mut reference = Paint::new(area);
            for paint in [&mut fast, &mut reference] {
                for y in area.y..area.bottom() {
                    paint.text(
                        i32::from(area.x),
                        i32::from(y),
                        &"X".repeat(usize::from(area.width)),
                        Style::new(),
                        true,
                    );
                }
            }
            fast.hex(hex, &camera, area, Interior::Clear, style);
            let (_, top) = camera.point(area, hex.x, hex.y - hex.half_height());
            let (_, bottom) = camera.point(area, hex.x, hex.y + hex.half_height());
            for y in top.max(i32::from(area.y))..=bottom.min(i32::from(area.bottom()) - 1) {
                let (left, right, world_y) = hex.screen_row(&camera, area, y);
                for x in left.max(i32::from(area.x))..=right.min(i32::from(area.right()) - 1) {
                    let world_x = camera.x
                        + f64::from(x - i32::from(area.x + area.width / 2)) / camera.scale();
                    if hex.contains(world_x, world_y) {
                        reference.text(x, y, " ", style, false);
                    }
                }
            }
            reference.hex(hex, &camera, area, Interior::Preserve, style);
            assert_eq!(
                fast.buffer, reference.buffer,
                "same clipped polygon at zoom{zoom}"
            );
            assert_eq!(
                fast.protected, reference.protected,
                "same protection at zoom{zoom}"
            );
        }
    }
}
