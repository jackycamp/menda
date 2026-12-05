//! Shared frame for the task menu and the terminal pane.

use eframe::egui::{self, Color32, Frame};

pub(super) const GAP: f32 = 18.0;
const PANEL_MARGIN: i8 = 14;
const PANEL_STROKE: f32 = 1.0;

pub(super) fn frame() -> Frame {
    Frame::new()
        .fill(Color32::BLACK)
        .corner_radius(4)
        .inner_margin(PANEL_MARGIN)
        .stroke((PANEL_STROKE, Color32::from_gray(52)))
        .shadow(egui::Shadow {
            offset: [0, 5],
            blur: 20,
            spread: 2,
            color: Color32::from_black_alpha(130),
        })
}
