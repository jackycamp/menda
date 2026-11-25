//! Clipped terminal-cell drawing; text cells remain intact beneath the crosshair.
use super::geometry::BoxArea;
use ratatui::{buffer::Buffer, layout::Rect, style::Style};
use std::collections::{HashMap, HashSet};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(super) struct Paint {
    pub buffer: Buffer,
    pub clip: BoxArea,
    protected: HashSet<(u16, u16)>,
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
            protected: HashSet::new(),
        }
    }
    pub fn text(&mut self, x: i32, y: i32, text: &str, style: Style, protect: bool) {
        let mut column = x;
        for grapheme in text.graphemes(true) {
            let width = grapheme.width() as i32;
            if width == 0 {
                continue;
            }
            if self.clip.contains(column, y) && self.clip.contains(column + width - 1, y) {
                let position = (column as u16, y as u16);
                if let Some(cell) = self.buffer.cell_mut(position) {
                    cell.set_symbol(grapheme).set_style(style);
                }
                for offset in 0..width {
                    let pos = ((column + offset) as u16, y as u16);
                    self.protected.remove(&pos);
                    if protect {
                        self.protected.insert(pos);
                    }
                    if offset > 0
                        && let Some(cell) = self.buffer.cell_mut(pos)
                    {
                        cell.set_symbol(" ").set_style(style);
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
            for x in left..right {
                let symbol = match (x == b.x, x == b.x + b.w - 1, y == b.y, y == b.y + b.h - 1) {
                    (true, _, true, _) => "┌",
                    (_, true, true, _) => "┐",
                    (true, _, _, true) => "└",
                    (_, true, _, true) => "┘",
                    (_, _, true, _) | (_, _, _, true) => "─",
                    (true, _, _, _) | (_, true, _, _) => "│",
                    _ => " ",
                };
                self.text(x, y, symbol, style, false);
            }
        }
        self.line(b.x + 2, b.y, label, (b.w - 4).max(0), style);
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
            (-2, 0, '─'),
            (2, 0, '─'),
            (0, -1, '│'),
            (0, 1, '│'),
            (0, 0, '+'),
        ] {
            if inside && (dx != 0 || dy != 0) {
                continue;
            }
            let pos = ((x + dx) as u16, (y + dy) as u16);
            if let Some(cell) = self.buffer.cell(pos) {
                let empty = matches!(cell.symbol(), " " | "·");
                if self.protected.contains(&pos) || !empty {
                    if dx == 0
                        && dy == 0
                        && let Some(cell) = self.buffer.cell_mut(pos)
                    {
                        cell.set_style(style.add_modifier(ratatui::style::Modifier::REVERSED));
                    }
                } else {
                    self.text(x + dx, y + dy, &ch.to_string(), style, false);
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
                1 | 4 | 5 => '│',
                2 | 8 | 10 => '─',
                6 => '┌',
                12 => '┐',
                3 => '└',
                9 => '┘',
                7 => '├',
                13 => '┤',
                14 => '┬',
                11 => '┴',
                15 => '┼',
                _ => '·',
            };
            self.text(x, y, &ch.to_string(), style, false);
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
