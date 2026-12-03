//! A small hexagon button with a centered Phosphor icon, and the icon font it needs.

use eframe::egui::{
    self, Align2, Color32, Context, CursorIcon, FontId, Response, Sense, Stroke, Ui, WidgetInfo,
    WidgetType, vec2,
};

const SIZE: f32 = 30.0;
const RADIUS: f32 = 14.0;
/// The fill of a selected, enabled button.
pub(in crate::app) const SELECTED_FILL: Color32 = Color32::from_gray(78);

/// Add the Phosphor icon font after the default text fonts.
pub(in crate::app) fn install_fonts(ctx: &Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
}

/// Draw a pointy-top hexagon button that shows `icon` and names itself with `hover`.
///
/// A selected button keeps its highlight while the pointer is over it, and a dim
/// highlight while it is disabled.
pub(in crate::app) fn hex_button(ui: &mut Ui, icon: &str, hover: &str, selected: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(SIZE, SIZE), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, selected, hover));
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let points: Vec<egui::Pos2> = (0..6)
        .map(|index| {
            let angle = -std::f32::consts::FRAC_PI_2 + index as f32 * std::f32::consts::TAU / 6.0;
            center + vec2(angle.cos(), angle.sin()) * RADIUS
        })
        .collect();
    let (fill, stroke, ink) = match (enabled, selected) {
        (true, true) => (
            SELECTED_FILL,
            Stroke::new(1.5, Color32::from_gray(190)),
            Color32::WHITE,
        ),
        (true, false) => (
            Color32::from_gray(if response.hovered() { 62 } else { 38 }),
            Stroke::new(1.0, Color32::from_gray(105)),
            Color32::from_gray(190),
        ),
        (false, true) => (
            Color32::from_gray(52),
            Stroke::new(1.5, Color32::from_gray(120)),
            Color32::from_gray(160),
        ),
        (false, false) => (
            Color32::from_gray(32),
            Stroke::new(1.0, Color32::from_gray(70)),
            Color32::from_gray(100),
        ),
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

#[cfg(test)]
mod tests {
    use eframe::egui::{CentralPanel, Shape};

    use super::*;

    fn fills(enabled: bool) -> Vec<Color32> {
        let ctx = Context::default();
        let output = ctx.run(Default::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    hex_button(ui, "A", "Selected", true);
                    hex_button(ui, "B", "Other", false);
                });
            });
        });
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Path(path) if path.points.len() == 6 => Some(path.fill),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_selected_button_stays_distinct_while_disabled() {
        let enabled = fills(true);
        assert_eq!(enabled.len(), 2, "both enabled buttons are drawn");
        assert_eq!(enabled[0], SELECTED_FILL);
        assert_ne!(enabled[0], enabled[1]);
        let disabled = fills(false);
        assert_eq!(disabled.len(), 2, "both disabled buttons are drawn");
        assert_ne!(
            disabled[0], disabled[1],
            "the disabled tabs show the selection"
        );
        assert_ne!(disabled[0], SELECTED_FILL, "the disabled selection is dim");
    }
}
