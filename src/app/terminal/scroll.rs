//! Preserve trackpad movement and encode wheel reports requested by the child.

use alacritty_terminal::index::Point;
use alacritty_terminal::term::TermMode;
use eframe::egui::Modifiers;

/// Caps the scroll lines that one wheel event sends to the PTY, however fast the trackpad moves.
pub(super) const MAX_WHEEL_LINES: u32 = 64;

#[derive(Default)]
pub(super) struct ScrollAccumulator {
    pending: f32,
}

impl ScrollAccumulator {
    pub(super) fn lines(&mut self, delta: f32, line_height: f32) -> i32 {
        self.pending += delta;
        let lines = (self.pending / line_height).trunc() as i32;
        self.pending -= lines as f32 * line_height;
        lines
    }
}

pub(super) fn mouse_wheel(
    lines: i32,
    point: Point,
    modifiers: Modifiers,
    mode: TermMode,
) -> Vec<u8> {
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
