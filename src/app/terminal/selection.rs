//! Map pointer gestures to Alacritty selections, including retained scrollback.

use std::time::Duration;

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::Term;
use eframe::egui::{Event, PointerButton, Pos2, Rect, Response, Ui, Vec2};

#[derive(Default)]
pub(crate) struct SelectionInput {
    dragging: bool,
    next_scroll: f64,
}

impl SelectionInput {
    pub(crate) fn update<T: EventListener>(
        &mut self,
        ui: &Ui,
        area: &Response,
        rect: Rect,
        step: Vec2,
        term: &mut Term<T>,
    ) {
        let (press, down, released, pointer, time) = ui.input(|input| {
            (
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
                }),
                input.pointer.primary_down(),
                input.pointer.primary_released(),
                input.pointer.interact_pos(),
                input.time,
            )
        });
        if let Some(press) = press
            && area.rect.contains(press)
            && ui.ctx().layer_id_at(press) == Some(area.layer_id)
        {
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
