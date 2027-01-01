//! Painting, scroll, mouse selection for one terminal.

use std::time::Duration;

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{self, Term, TermMode, cell::Flags};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use eframe::egui::{
    self, Color32, Event, FontId, Modifiers, PointerButton, Pos2, Rect, Response, Ui, Vec2, vec2,
};

use super::input;
use super::pty::{Message, Size, Terminal};

pub(super) const TEXT: Color32 = Color32::from_rgb(223, 227, 221);
const BG: Color32 = Color32::BLACK;
pub(super) const SELECTION_BG: Color32 = Color32::from_rgb(49, 73, 98);
const ANSI: [u32; 16] = [
    0x182121, 0xf27875, 0x95c58b, 0xeac784, 0x83a8df, 0xc19bd8, 0x8bc9c3, 0xdfe3dd, 0x617174,
    0xff9a96, 0xb9dea9, 0xffdda3, 0xa2c8fd, 0xe2b6f3, 0xaef1ec, 0xf7faf3,
];

pub(super) struct TerminalResponse {
    pub(super) viewing_latest: bool,
    pub(super) dismiss: bool,
}

impl Terminal {
    fn cancel_prefix(&mut self) {
        if let Some(keys) = &mut self.agent_keys
            && let Some(text) = keys.cancel_prefix()
        {
            self.input(text.into_bytes(), false);
        }
    }

    pub(super) fn release_focus(&mut self, ctx: &egui::Context) {
        self.cancel_prefix();
        if let Some(id) = self.input_id {
            ctx.memory_mut(|memory| memory.surrender_focus(id));
        }
    }

    pub(super) fn has_keyboard_focus(&self, ctx: &egui::Context) -> bool {
        !self.ended
            && self
                .input_id
                .is_some_and(|id| ctx.memory(|m| m.has_focus(id)))
    }

    pub(super) fn show(&mut self, ui: &mut Ui, take_focus: bool) -> TerminalResponse {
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
            if let Some(text) = input::dropped_paths(&dropped) {
                self.cancel_prefix();
                area.request_focus();
                let mode = *self.grid.lock().mode();
                self.input(input::paste(&text, mode), false);
            }
        }
        self.scroll_input(ui, &area, rect, step);
        let press = selection_press(&area);
        if press.is_some() {
            self.cancel_prefix();
        }
        self.selection_input
            .update(ui, &area, rect, step, press, &mut self.grid.lock());
        let mut dismiss = false;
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
            let (mode, screen_lines) = {
                let grid = self.grid.lock();
                (*grid.mode(), grid.screen_lines())
            };
            let (mut events, modifiers, now) =
                ui.input(|input| (input.events.clone(), input.modifiers, input.time));
            if let Some(keys) = &mut self.agent_keys
                && !self.ended
            {
                let was_normal = keys.normal();
                dismiss = keys.filter(&mut events, now);
                if let Some(delay) = keys.remaining(now) {
                    ui.ctx().request_repaint_after(delay);
                }
                if keys.normal() != was_normal {
                    ui.ctx().request_repaint();
                }
            }
            for event in &events {
                if input::is_copy(event, modifiers) {
                    if let Some(text) = self
                        .grid
                        .lock()
                        .selection_to_string()
                        .filter(|text| !text.is_empty())
                    {
                        ui.ctx().copy_text(text);
                    }
                } else if self.agent_keys.is_some()
                    && let Some(lines) = input::scroll_lines(event, screen_lines)
                {
                    self.grid.lock().scroll_display(Scroll::Delta(lines));
                } else if !self.ended
                    && let Some(bytes) = input::encode(event, mode, modifiers)
                {
                    let submit = bytes == b"\r"
                        && matches!(
                            event,
                            Event::Key {
                                key: egui::Key::Enter,
                                ..
                            }
                        );
                    self.input(bytes, submit);
                }
            }
        } else {
            self.cancel_prefix();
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
        let (cells, cursor, at_bottom) = self.visible_cells();
        let mut has_text = false;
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
                has_text |= painter.clip_rect().contains(at);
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
        TerminalResponse {
            viewing_latest: at_bottom && has_text && ui.is_visible() && ui.input(|i| i.focused),
            dismiss,
        }
    }

    fn scroll_input(&mut self, ui: &Ui, area: &Response, rect: Rect, step: Vec2) {
        if !area.hovered() {
            self.scroll = ScrollAccumulator::default();
            return;
        }
        let delta = ui.input(|input| input.raw_scroll_delta.y);
        let lines = self.scroll.lines(delta, step.y);
        if lines == 0 {
            return;
        }
        self.cancel_prefix();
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
            self.write(mouse_wheel(lines, point, modifiers, mode));
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let key = if lines > 0 {
                egui::Key::ArrowUp
            } else {
                egui::Key::ArrowDown
            };
            if let Some(bytes) = input::key_bytes(key, Modifiers::NONE, mode) {
                self.write(bytes.repeat(lines.unsigned_abs().min(MAX_WHEEL_LINES) as usize));
            }
        } else {
            self.grid.lock().scroll_display(Scroll::Delta(lines));
        }
    }

    pub(super) fn visible_cells(&self) -> (Vec<Cell>, Option<(usize, i32)>, bool) {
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
        (cells, cursor, offset == 0)
    }
}

pub(super) struct Cell {
    pub(super) col: usize,
    row: i32,
    text: Option<String>,
    fg: Color32,
    pub(super) bg: Color32,
    underline: bool,
    pub(super) wide: bool,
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

const MAX_WHEEL_LINES: u32 = 64;

#[derive(Default)]
pub(super) struct ScrollAccumulator {
    pending: f32,
}

impl ScrollAccumulator {
    fn lines(&mut self, delta: f32, line_height: f32) -> i32 {
        self.pending += delta;
        let lines = (self.pending / line_height).trunc() as i32;
        self.pending -= lines as f32 * line_height;
        lines
    }
}

fn mouse_wheel(lines: i32, point: Point, modifiers: Modifiers, mode: TermMode) -> Vec<u8> {
    let button = if lines > 0 { 64 } else { 65 }
        + 4 * u8::from(modifiers.shift)
        + 8 * u8::from(modifiers.alt)
        + 16 * u8::from(modifiers.ctrl);
    let column = point.column.0 + 1;
    let row = point.line.0 as usize + 1;
    let report = if mode.contains(TermMode::SGR_MOUSE) {
        format!("\x1b[<{button};{column};{row}M").into_bytes()
    } else {
        let utf8 = mode.contains(TermMode::UTF8_MOUSE);
        let limit = if utf8 { 2015 } else { 223 };
        if column > limit || row > limit {
            return Vec::new();
        }
        let mut report = b"\x1b[M".to_vec();
        report.push(button + 32);
        for position in [column, row] {
            let value = (position + 32) as u32;
            if utf8 {
                let mut buffer = [0; 4];
                report.extend_from_slice(
                    char::from_u32(value)
                        .expect("mouse position is within the UTF-8 range")
                        .encode_utf8(&mut buffer)
                        .as_bytes(),
                );
            } else {
                report.push(value as u8);
            }
        }
        report
    };
    report.repeat(lines.unsigned_abs().min(MAX_WHEEL_LINES) as usize)
}

#[derive(Default)]
pub(super) struct SelectionInput {
    dragging: bool,
    next_scroll: f64,
}

fn selection_press(area: &Response) -> Option<Pos2> {
    let press = area.ctx.input(|input| {
        // The press and release can arrive in one frame. The pointer's
        // current position is then the endpoint, not the selection anchor.
        input.events.iter().find_map(|event| match event {
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                ..
            } => Some(*pos),
            _ => None,
        })
    })?;
    (area.rect.contains(press) && area.ctx.layer_id_at(press) == Some(area.layer_id))
        .then_some(press)
}

impl SelectionInput {
    fn update<T: EventListener>(
        &mut self,
        ui: &Ui,
        area: &Response,
        rect: Rect,
        step: Vec2,
        press: Option<Pos2>,
        term: &mut Term<T>,
    ) {
        let (down, released, pointer, time) = ui.input(|input| {
            (
                input.pointer.primary_down(),
                input.pointer.primary_released(),
                input.pointer.interact_pos(),
                input.time,
            )
        });
        if let Some(press) = press {
            area.request_focus();
            self.dragging = true;
            self.next_scroll = time;
            let (point, side) = cell(press, rect, step, term);
            term.selection = Some(Selection::new(SelectionType::Simple, point, side));
        }
        if self.dragging {
            if let Some(pointer) = pointer {
                let distance = if pointer.y < rect.top() {
                    rect.top() - pointer.y
                } else if pointer.y > rect.bottom() {
                    rect.bottom() - pointer.y
                } else {
                    0.0
                };
                if down && distance != 0.0 {
                    if time >= self.next_scroll {
                        let lines = (distance.abs() / step.y).ceil().clamp(1.0, 10.0) as i32;
                        let lines = if distance > 0.0 { lines } else { -lines };
                        term.scroll_display(Scroll::Delta(lines));
                        self.next_scroll = time + 0.05;
                    }
                    ui.ctx().request_repaint_after(Duration::from_millis(50));
                }
                let (point, side) = cell(pointer, rect, step, term);
                if let Some(selection) = term.selection.as_mut() {
                    selection.update(point, side);
                }
            }
            if released || !down {
                self.dragging = false;
            }
        }
        let kind = if area.triple_clicked_by(PointerButton::Primary) {
            Some(SelectionType::Lines)
        } else if area.double_clicked_by(PointerButton::Primary) {
            Some(SelectionType::Semantic)
        } else {
            None
        };
        if let Some(kind) = kind
            && let Some(pointer) = pointer
        {
            let (point, side) = cell(pointer, rect, step, term);
            term.selection = Some(Selection::new(kind, point, side));
        }
    }
}

fn cell<T>(pointer: Pos2, rect: Rect, step: Vec2, term: &Term<T>) -> (Point, Side) {
    let x = ((pointer.x - rect.left()) / step.x).clamp(0.0, term.columns() as f32);
    let column = (x.floor() as usize).min(term.columns() - 1);
    let side = if x - (column as f32) < 0.5 {
        Side::Left
    } else {
        Side::Right
    };
    let row = ((pointer.y - rect.top()) / step.y)
        .floor()
        .clamp(0.0, (term.screen_lines() - 1) as f32) as i32;
    let line = row - term.grid().display_offset() as i32;
    (Point::new(Line(line), Column(column)), side)
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::index::{Column, Line};

    use super::*;

    #[test]
    fn small_trackpad_movements_accumulate_and_cancel() {
        let mut scroll = ScrollAccumulator::default();
        for _ in 0..31 {
            assert_eq!(scroll.lines(0.5, 16.0), 0);
        }
        assert_eq!(scroll.lines(0.5, 16.0), 1);
        assert_eq!(scroll.lines(-8.0, 16.0), 0);
        assert_eq!(scroll.lines(8.0, 16.0), 0);
        assert_eq!(scroll.lines(-32.0, 16.0), -2);
    }

    #[test]
    fn sgr_wheel_reports_include_direction_position_and_modifiers() {
        let point = Point::new(Line(2), Column(3));
        assert_eq!(
            mouse_wheel(2, point, Modifiers::NONE, TermMode::SGR_MOUSE),
            b"\x1b[<64;4;3M\x1b[<64;4;3M"
        );
        assert_eq!(
            mouse_wheel(
                -1,
                point,
                Modifiers::CTRL | Modifiers::ALT,
                TermMode::SGR_MOUSE
            ),
            b"\x1b[<89;4;3M"
        );
    }

    #[test]
    fn legacy_wheel_reports_respect_coordinate_limits_and_utf8_mode() {
        assert_eq!(
            mouse_wheel(
                1,
                Point::new(Line(2), Column(3)),
                Modifiers::NONE,
                TermMode::empty()
            ),
            b"\x1b[M`$#"
        );
        let point = Point::new(Line(0), Column(230));
        assert!(mouse_wheel(1, point, Modifiers::NONE, TermMode::empty()).is_empty());
        assert_eq!(
            mouse_wheel(1, point, Modifiers::NONE, TermMode::UTF8_MOUSE),
            "\x1b[M`\u{107}!".as_bytes()
        );
    }
}
