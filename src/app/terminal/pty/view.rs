//! Paint the terminal grid in egui and turn egui input into PTY bytes.

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::{self, TermMode, cell::Flags};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use eframe::egui::{self, Color32, FontId, Rect, Ui, vec2};

use super::{Size, Terminal};
use crate::app::terminal::io::Message;
use crate::app::terminal::scroll::{self, ScrollAccumulator};
use crate::app::terminal::{files, keys};

pub(super) const TEXT: Color32 = Color32::from_rgb(223, 227, 221);
const BG: Color32 = Color32::BLACK;
const SELECTION_BG: Color32 = Color32::from_rgb(49, 73, 98);
const ANSI: [u32; 16] = [
    0x182121, 0xf27875, 0x95c58b, 0xeac784, 0x83a8df, 0xc19bd8, 0x8bc9c3, 0xdfe3dd, 0x617174,
    0xff9a96, 0xb9dea9, 0xffdda3, 0xa2c8fd, 0xe2b6f3, 0xaef1ec, 0xf7faf3,
];

impl Terminal {
    pub(crate) fn release_focus(&self, ctx: &egui::Context) {
        if let Some(id) = self.input_id {
            ctx.memory_mut(|memory| memory.surrender_focus(id));
        }
    }

    pub(crate) fn has_keyboard_focus(&self, ctx: &egui::Context) -> bool {
        !self.ended
            && self
                .input_id
                .is_some_and(|id| ctx.memory(|m| m.has_focus(id)))
    }

    pub(crate) fn show(&mut self, ui: &mut Ui, take_focus: bool) {
        let font = FontId::monospace(13.0);
        let step = ui.fonts(|fonts| {
            vec2(
                fonts.glyph_width(&font, 'M').ceil(),
                fonts.row_height(&font).ceil(),
            )
        });
        let (area, painter) =
            ui.allocate_painter(ui.available_size(), egui::Sense::click_and_drag());
        self.input_id = Some(area.id);
        let rect = area.rect.shrink(6.0);
        let pixels = ui.ctx().pixels_per_point();
        let size = Size {
            cols: (rect.width() / step.x).floor().max(2.0) as u16,
            rows: (rect.height() / step.y).floor().max(2.0) as u16,
            width: (step.x * pixels).round() as u16,
            height: (step.y * pixels).round() as u16,
        };
        if size != self.size && !self.ended {
            self.size = size;
            self.grid.lock().resize(size);
            if let Some(io) = &self.io {
                io.send(Message::Resize(size.into()));
            }
        }
        if take_focus || area.clicked() {
            area.request_focus();
        }
        // Finder can drop into an inactive window without a pointer position.
        // Response::has_focus also requires an active window, so use saved focus.
        let drop_target = area.contains_pointer()
            || (ui.memory(|memory| memory.has_focus(area.id))
                && ui.input(|input| input.pointer.hover_pos().is_none()));
        if drop_target && !self.ended {
            let dropped = ui.input_mut(|input| std::mem::take(&mut input.raw.dropped_files));
            if let Some(text) = files::paths(&dropped) {
                area.request_focus();
                let mode = *self.grid.lock().mode();
                self.input(keys::paste(&text, mode), false);
            }
        }
        self.scroll_input(ui, &area, rect, step);
        self.selection_input
            .update(ui, &area, rect, step, &mut self.grid.lock());
        if area.has_focus() {
            ui.memory_mut(|memory| {
                memory.set_focus_lock_filter(
                    area.id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                )
            });
            let mode = *self.grid.lock().mode();
            let (events, modifiers) = ui.input(|input| (input.events.clone(), input.modifiers));
            for event in &events {
                if keys::is_copy(event, modifiers) {
                    if let Some(text) = self
                        .grid
                        .lock()
                        .selection_to_string()
                        .filter(|text| !text.is_empty())
                    {
                        ui.ctx().copy_text(text);
                    }
                } else if !self.ended
                    && let Some(bytes) = keys::encode(event, mode, modifiers)
                {
                    let submit = bytes == b"\r"
                        && matches!(
                            event,
                            egui::Event::Key {
                                key: egui::Key::Enter,
                                ..
                            }
                        );
                    self.input(bytes, submit);
                }
            }
        }
        area.context_menu(|ui| {
            let text = self
                .grid
                .lock()
                .selection_to_string()
                .filter(|text| !text.is_empty());
            if ui
                .add_enabled(text.is_some(), egui::Button::new("Copy"))
                .clicked()
            {
                if let Some(text) = text {
                    ui.ctx().copy_text(text);
                }
                ui.close_menu();
                area.request_focus();
            }
        });
        painter.rect_filled(area.rect, 6.0, BG);
        let painter = painter.with_clip_rect(rect);
        let (cells, cursor) = self.visible_cells();
        for data in cells {
            let at = rect.min + vec2(data.col as f32 * step.x, data.row as f32 * step.y);
            let width = if data.wide { 2.0 * step.x } else { step.x };
            let fg = if data.dim {
                data.fg.gamma_multiply(0.66)
            } else {
                data.fg
            };
            if data.bg != BG {
                painter.rect_filled(Rect::from_min_size(at, vec2(width, step.y)), 0.0, data.bg);
            }
            if let Some(text) = data.text {
                painter.text(at, egui::Align2::LEFT_TOP, text, font.clone(), fg);
            }
            if data.underline {
                painter.hline(at.x..=at.x + width, at.y + step.y - 1.0, (1.0, fg));
            }
        }
        if let Some((col, row)) = cursor.filter(|_| !self.ended) {
            let at = rect.min + vec2(col as f32 * step.x, row as f32 * step.y);
            if rect.contains(at) {
                painter.vline(at.x + 1.0, at.y..=at.y + step.y, (1.5, TEXT));
            }
        }
    }

    fn scroll_input(&mut self, ui: &Ui, area: &egui::Response, rect: Rect, step: egui::Vec2) {
        if !area.hovered() {
            self.scroll = ScrollAccumulator::default();
            return;
        }
        let delta = ui.input(|input| input.raw_scroll_delta.y);
        let lines = self.scroll.lines(delta, step.y);
        if lines == 0 {
            return;
        }
        let modifiers = ui.input(|input| input.modifiers);
        if modifiers.shift || self.ended {
            self.grid.lock().scroll_display(Scroll::Delta(lines));
            return;
        }
        let mode = *self.grid.lock().mode();
        if mode.intersects(TermMode::MOUSE_MODE) {
            let Some(pointer) = area.hover_pos() else {
                return;
            };
            let point = self.size.point_at(pointer, rect, step);
            self.write(scroll::mouse_wheel(lines, point, modifiers, mode));
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let key = if lines > 0 {
                egui::Key::ArrowUp
            } else {
                egui::Key::ArrowDown
            };
            if let Some(bytes) = keys::key_bytes(key, egui::Modifiers::NONE, mode) {
                self.write(
                    bytes.repeat(lines.unsigned_abs().min(scroll::MAX_WHEEL_LINES) as usize),
                );
            }
        } else {
            self.grid.lock().scroll_display(Scroll::Delta(lines));
        }
    }

    fn visible_cells(&self) -> (Vec<Cell>, Option<(usize, i32)>) {
        let term = self.grid.lock();
        let content = term.renderable_content();
        let offset = content.display_offset as i32;
        let render_cursor = content.cursor;
        let cursor = (render_cursor.shape != alacritty_terminal::vte::ansi::CursorShape::Hidden
            && offset == 0)
            .then_some((render_cursor.point.column.0, render_cursor.point.line.0));
        let cells = content
            .display_iter
            .filter_map(|item| {
                let flags = item.flags;
                if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    return None;
                }
                let mut fg = resolve(item.fg, content.colors);
                let mut bg = resolve(item.bg, content.colors);
                if flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                }
                let selected = content.selection.is_some_and(|selection| {
                    selection.contains_cell(&item, render_cursor.point, render_cursor.shape)
                });
                if selected {
                    fg = TEXT;
                    bg = SELECTION_BG;
                }
                let text = (!flags.contains(Flags::HIDDEN) && item.c != ' ').then(|| {
                    let mut text = item.c.to_string();
                    text.extend(item.zerowidth().into_iter().flatten());
                    text
                });
                let underline = flags.intersects(Flags::ALL_UNDERLINES);
                if text.is_none() && bg == BG && !underline {
                    return None;
                }
                Some(Cell {
                    col: item.point.column.0,
                    row: item.point.line.0 + offset,
                    text,
                    fg,
                    bg,
                    underline,
                    wide: flags.contains(Flags::WIDE_CHAR),
                    dim: !selected && flags.contains(Flags::DIM),
                })
            })
            .collect();
        (cells, cursor)
    }
}

struct Cell {
    col: usize,
    row: i32,
    text: Option<String>,
    fg: Color32,
    bg: Color32,
    underline: bool,
    wide: bool,
    dim: bool,
}

fn resolve(color: Color, colors: &term::color::Colors) -> Color32 {
    match color {
        Color::Spec(rgb) => from_rgb(rgb),
        Color::Named(NamedColor::DimForeground) => TEXT.gamma_multiply(0.66),
        Color::Named(color) => colors[color].map_or_else(|| indexed(color as usize), from_rgb),
        Color::Indexed(i) => {
            colors[usize::from(i)].map_or_else(|| indexed(usize::from(i)), from_rgb)
        }
    }
}

pub(super) fn from_rgb(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb.r, rgb.g, rgb.b)
}

pub(super) fn indexed(index: usize) -> Color32 {
    match index {
        n @ 0..=15 => {
            let [_, r, g, b] = ANSI[n].to_be_bytes();
            Color32::from_rgb(r, g, b)
        }
        n @ 16..=231 => {
            let n = n - 16;
            let level = |v: usize| if v == 0 { 0 } else { (55 + 40 * v) as u8 };
            Color32::from_rgb(level(n / 36), level(n / 6 % 6), level(n % 6))
        }
        n @ 232..=255 => Color32::from_gray((8 + 10 * (n - 232)) as u8),
        n if n == NamedColor::Background as usize => BG,
        _ => TEXT,
    }
}

#[cfg(test)]
mod tests;
