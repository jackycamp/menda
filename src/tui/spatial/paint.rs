//! Clipped terminal-cell drawing; text cells remain intact beneath the crosshair.
use super::geometry::{BoxArea, Camera};
use ratatui::{buffer::Buffer, layout::Rect, style::Style};
use std::collections::HashMap;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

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
    pub fn strokes(
        &mut self,
        strokes: &[super::raster::Stroke],
        camera: &Camera,
        map: Rect,
        mode: super::raster::Mode,
    ) {
        for pixel in super::raster::pixels(strokes, camera, map, self.clip, mode) {
            let style = if pixel.boundary {
                crate::tui::style::EMPHASIS
            } else {
                crate::tui::style::MUTED
            };
            self.cells(pixel.x, pixel.x + 1, pixel.y, pixel.symbol, style);
        }
    }
    pub fn line(&mut self, x: i32, y: i32, text: &str, width: i32, style: Style) {
        let old = self.clip;
        let right = (x + width).min(old.x + old.w);
        self.clip.w = (right - old.x).max(0);
        self.text(x, y, text, style, true);
        self.clip = old;
    }
    pub fn available(&self, x: i32, y: i32) -> bool {
        self.clip.contains(x, y)
            && self.index(x, y).is_some_and(|index| {
                !self.protected[index] && matches!(self.buffer.content[index].symbol(), " " | "#")
            })
    }
    pub fn conflict_marker(&mut self, x: i32, y: i32) -> bool {
        let Some(index) = self.index(x, y) else {
            return false;
        };
        if !self.clip.contains(x, y)
            || self.protected[index]
            || !matches!(self.buffer.content[index].symbol(), " " | "#")
        {
            return false;
        }
        self.text(x, y, "!", crate::tui::style::EMPHASIS, true);
        true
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
}
