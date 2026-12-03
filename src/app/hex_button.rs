//! A small hexagon button with a centered icon.

use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Response, Sense, Stroke, Ui, vec2};

const SIZE: f32 = 30.0;
const RADIUS: f32 = 14.0;

/// Draw a pointy-top hexagon button that shows `icon` and names itself with `hover`.
///
/// A selected button keeps its highlight while the pointer is over it.
pub(in crate::app) fn hex_button(ui: &mut Ui, icon: &str, hover: &str, selected: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(SIZE, SIZE), Sense::click());
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let points: Vec<egui::Pos2> = (0..6)
        .map(|index| {
            let angle = -std::f32::consts::FRAC_PI_2 + index as f32 * std::f32::consts::TAU / 6.0;
            center + vec2(angle.cos(), angle.sin()) * RADIUS
        })
        .collect();
    let (fill, stroke, ink) = if !ui.is_enabled() {
        (
            Color32::from_gray(32),
            Stroke::new(1.0, Color32::from_gray(70)),
            Color32::from_gray(100),
        )
    } else if selected {
        (
            Color32::from_gray(78),
            Stroke::new(1.5, Color32::from_gray(190)),
            Color32::WHITE,
        )
    } else {
        let fill = if response.hovered() { 62 } else { 38 };
        (
            Color32::from_gray(fill),
            Stroke::new(1.0, Color32::from_gray(105)),
            Color32::from_gray(190),
        )
    };
    painter.add(egui::Shape::convex_polygon(points, fill, stroke));
    painter.text(
        center,
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(16.0),
        ink,
    );
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hover)
}
