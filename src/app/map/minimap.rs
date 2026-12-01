//! A small, live overview of the occupied map and the current camera view.

use eframe::egui::{self, Align2, Color32, Frame, Rect, Sense, Stroke, vec2};

use super::{CORNERS, Camera, DEFAULT_SCALE, TILT, World, basis};

const MAP_SIZE: egui::Vec2 = vec2(230.0, 146.0);
const PANEL_BG: Color32 = Color32::from_gray(18);
const BORDER: Color32 = Color32::from_gray(70);
const RESERVED_HEX: Color32 = Color32::from_gray(48);
const OCCUPIED_HEX: Color32 = Color32::from_gray(92);
const VIEW_BORDER: Color32 = Color32::from_gray(190);

struct Projection {
    center: egui::Vec2,
    scale: f32,
}

fn settings_button(ui: &mut egui::Ui) {
    let (rect, response) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let points: [egui::Pos2; 6] = std::array::from_fn(|index| {
        let angle = -std::f32::consts::FRAC_PI_2 + index as f32 * std::f32::consts::TAU / 6.0;
        center + vec2(angle.cos(), angle.sin()) * 14.0
    });
    painter.add(egui::Shape::convex_polygon(
        points.to_vec(),
        Color32::from_gray(if response.hovered() { 62 } else { 38 }),
        Stroke::new(1.0, Color32::from_gray(105)),
    ));
    let icon = Stroke::new(1.8, Color32::from_gray(190));
    for index in 0..8 {
        let angle = index as f32 * std::f32::consts::TAU / 8.0;
        let direction = vec2(angle.cos(), angle.sin());
        painter.line_segment([center + direction * 6.0, center + direction * 9.0], icon);
    }
    painter.circle_stroke(center, 5.0, icon);
    painter.circle_filled(center, 1.6, Color32::from_gray(190));
    response.on_hover_text("Settings");
}

impl Projection {
    fn new(world: &World, rect: Rect) -> Option<Self> {
        let mut cells = world.tiles.keys().chain(world.reserves.keys());
        let first = basis(*cells.next()?);
        let (mut min, mut max) = (first, first);
        for &cell in cells {
            let point = basis(cell);
            min = min.min(point);
            max = max.max(point);
        }
        // Leave room for a complete hex at each edge, even for a single tile.
        let span = max - min + vec2(4.0, 4.0);
        Some(Self {
            center: (min + max) * 0.5,
            scale: (rect.width() / span.x).min(rect.height() / span.y),
        })
    }

    fn point(&self, rect: Rect, world: egui::Vec2) -> egui::Pos2 {
        rect.center() + (world - self.center) * self.scale
    }

    fn world(&self, rect: Rect, point: egui::Pos2) -> egui::Vec2 {
        self.center + (point - rect.center()) / self.scale
    }
}

impl Camera {
    /// Draw the overlay after the canvas so it receives pointer input first.
    pub(in crate::app::map) fn show_minimap(&mut self, ctx: &egui::Context, world: &World) {
        let panel = egui::Area::new(egui::Id::new("map-minimap"))
            .anchor(Align2::LEFT_BOTTOM, [18.0, -18.0])
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(PANEL_BG)
                    .stroke(Stroke::new(1.0, BORDER))
                    .corner_radius(5)
                    .inner_margin(9)
                    .shadow(egui::Shadow {
                        offset: [0, 4],
                        blur: 14,
                        spread: 1,
                        color: Color32::from_black_alpha(120),
                    })
                    .show(ui, |ui| {
                        ui.set_width(MAP_SIZE.x);
                        let (rect, response) = ui.allocate_exact_size(MAP_SIZE, Sense::click());
                        let painter = ui.painter_at(rect);
                        painter.rect_filled(rect, 0.0, PANEL_BG);
                        let projection = Projection::new(world, rect);
                        if let Some(projection) = &projection {
                            for &cell in world.reserves.keys() {
                                let center = projection.point(rect, basis(cell));
                                let points = CORNERS
                                    .map(|(x, y)| center + projection.scale * vec2(x, y * TILT));
                                painter.add(egui::Shape::convex_polygon(
                                    points.to_vec(),
                                    RESERVED_HEX,
                                    Stroke::NONE,
                                ));
                            }
                            for &cell in world.tiles.keys() {
                                let center = projection.point(rect, basis(cell));
                                let points = CORNERS
                                    .map(|(x, y)| center + projection.scale * vec2(x, y * TILT));
                                painter.add(egui::Shape::convex_polygon(
                                    points.to_vec(),
                                    OCCUPIED_HEX,
                                    Stroke::new(0.5, Color32::from_gray(120)),
                                ));
                            }
                            let center = projection.point(rect, self.center);
                            painter.circle_stroke(center, 5.0, Stroke::new(1.2, VIEW_BORDER));
                            painter.circle_filled(center, 1.5, VIEW_BORDER);
                            if response.clicked()
                                && let Some(pointer) = response.interact_pointer_pos()
                            {
                                self.center = projection.world(rect, pointer);
                                ctx.request_repaint();
                            }
                        } else {
                            painter.text(
                                rect.center(),
                                Align2::CENTER_CENTER,
                                "No projects yet",
                                egui::FontId::proportional(12.0),
                                Color32::from_gray(160),
                            );
                        }
                        ui.label(
                            egui::RichText::new(format!(
                                "Zoom {:.0}%",
                                self.scale / DEFAULT_SCALE * 100.0
                            ))
                            .monospace()
                            .small()
                            .color(Color32::from_gray(175)),
                        );
                    });
            });
        egui::Area::new(egui::Id::new("map-settings"))
            .fixed_pos(egui::pos2(
                panel.response.rect.left(),
                panel.response.rect.top() - 38.0,
            ))
            .order(egui::Order::Foreground)
            .show(ctx, settings_button);
    }
}
