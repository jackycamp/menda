//! All stuff for drawing the minimap.

use eframe::egui::{self, Align2, Color32, Frame, Rect, Sense, Stroke, vec2};

use super::map::{CORNERS, TILT, World, basis};

const MAP_SIZE: egui::Vec2 = vec2(230.0, 146.0);
const BORDER: Color32 = Color32::from_gray(70);
const RESERVED_HEX: Color32 = Color32::from_gray(48);
const OCCUPIED_HEX: Color32 = Color32::from_gray(92);
const VIEW_BORDER: Color32 = Color32::from_gray(190);

struct Projection {
    center: egui::Vec2,
    scale: f32,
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

pub(super) fn show(
    ctx: &egui::Context,
    world: &World,
    center: egui::Vec2,
    zoom_percent: f32,
) -> Option<egui::Vec2> {
    egui::Area::new(egui::Id::new("map-minimap"))
        .anchor(Align2::LEFT_BOTTOM, [18.0, -18.0])
        .order(egui::Order::Foreground)
        // An anchored Area senses a focusable click by default. Tab focus on
        // the minimap would take the map keys away from the map.
        .sense(Sense::click() - Sense::FOCUSABLE)
        .show(ctx, |ui| {
            Frame::new()
                .fill(Color32::BLACK)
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
                    let destination = surface(ui, world, center);
                    ui.label(
                        egui::RichText::new(format!("Zoom {zoom_percent:.0}%"))
                            .monospace()
                            .small()
                            .color(Color32::from_gray(175)),
                    );
                    destination
                })
                .inner
        })
        .inner
}

fn surface(ui: &mut egui::Ui, world: &World, center: egui::Vec2) -> Option<egui::Vec2> {
    ui.set_width(MAP_SIZE.x);
    let (rect, response) = ui.allocate_exact_size(MAP_SIZE, Sense::click() - Sense::FOCUSABLE);
    let painter = ui.painter_at(rect);
    let Some(projection) = Projection::new(world, rect) else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "No projects yet",
            egui::FontId::proportional(12.0),
            Color32::from_gray(160),
        );
        return None;
    };
    for (&cell, fill, stroke) in world
        .reserves
        .keys()
        .map(|cell| (cell, RESERVED_HEX, Stroke::NONE))
        .chain(world.tiles.keys().map(|cell| {
            (
                cell,
                OCCUPIED_HEX,
                Stroke::new(0.5, Color32::from_gray(120)),
            )
        }))
    {
        let center = projection.point(rect, basis(cell));
        let points = CORNERS.map(|(x, y)| center + projection.scale * vec2(x, y * TILT));
        painter.add(egui::Shape::convex_polygon(points.to_vec(), fill, stroke));
    }
    let marker = projection.point(rect, center);
    painter.circle_stroke(marker, 5.0, Stroke::new(1.2, VIEW_BORDER));
    painter.circle_filled(marker, 1.5, VIEW_BORDER);
    response
        .interact_pointer_pos()
        .filter(|_| response.clicked())
        .map(|pointer| projection.world(rect, pointer))
}
