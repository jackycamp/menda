//! Clipped terminal-cell drawing; text cells remain intact beneath the crosshair.
use super::geometry::BoxArea;
use ratatui::{buffer::Buffer, layout::Rect, style::Style};
use std::collections::{HashMap, HashSet};
use unicode_width::UnicodeWidthChar;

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
        for char in text.chars() {
            let width = char.width().unwrap_or(0) as i32;
            if width == 0 {
                continue;
            }
            if self.clip.contains(column, y) && self.clip.contains(column + width - 1, y) {
                let position = (column as u16, y as u16);
                if let Some(cell) = self.buffer.cell_mut(position) {
                    cell.set_char(char).set_style(style);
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
        self.text(
            b.x,
            b.y,
            &format!("┌{}┐", "─".repeat((b.w - 2) as usize)),
            style,
            false,
        );
        for y in b.y + 1..b.y + b.h - 1 {
            self.text(
                b.x,
                y,
                &format!("│{}│", " ".repeat((b.w - 2) as usize)),
                style,
                false,
            );
        }
        self.text(
            b.x,
            b.y + b.h - 1,
            &format!("└{}┘", "─".repeat((b.w - 2) as usize)),
            style,
            false,
        );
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
                let dx = (b.0 - a.0).signum();
                let dy = (b.1 - a.1).signum();
                let steps = (b.0 - a.0).abs() + (b.1 - a.1).abs();
                for i in 0..steps {
                    let p = (a.0 + dx * i, a.1 + dy * i);
                    let q = (p.0 + dx, p.1 + dy);
                    let (out, back) = if dx > 0 {
                        (2, 8)
                    } else if dx < 0 {
                        (8, 2)
                    } else if dy > 0 {
                        (4, 1)
                    } else {
                        (1, 4)
                    };
                    *masks.entry(p).or_default() |= out;
                    *masks.entry(q).or_default() |= back;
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
