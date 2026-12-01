//! A small, live overview of the occupied map and the current camera view.

use eframe::egui::{self, Align2, Color32, Frame, Rect, Sense, Stroke, vec2};

use super::{CORNERS, Camera, DEFAULT_SCALE, PROJECT_COLORS, TILT, World, basis, tile_color};

const MAP_SIZE: egui::Vec2 = vec2(230.0, 146.0);
const PANEL_BG: Color32 = Color32::from_rgb(23, 29, 27);
const MAP_BG: Color32 = Color32::from_rgb(31, 40, 36);
const BORDER: Color32 = Color32::from_rgb(155, 130, 82);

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

impl Camera {
    /// Draw the overlay after the canvas so it receives pointer input first.
    pub(in crate::app::map) fn show_minimap(
        &mut self,
        ctx: &egui::Context,
        world: &World,
        canvas: Rect,
    ) {
        egui::Area::new(egui::Id::new("map-minimap"))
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
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("WORLD MAP")
                                    .small()
                                    .strong()
                                    .color(BORDER),
                            );
                            ui.add_space(73.0);
                            ui.button("⚙ Settings").on_hover_text("Settings");
                        });
                        let (rect, response) = ui.allocate_exact_size(MAP_SIZE, Sense::click());
                        let painter = ui.painter_at(rect);
                        painter.rect_filled(rect, 2.0, MAP_BG);
                        let projection = Projection::new(world, rect);
                        if let Some(projection) = &projection {
                            for (&cell, &owner) in &world.reserves {
                                let center = projection.point(rect, basis(cell));
                                let points = CORNERS
                                    .map(|(x, y)| center + projection.scale * vec2(x, y * TILT));
                                painter.add(egui::Shape::convex_polygon(
                                    points.to_vec(),
                                    PROJECT_COLORS[world.projects[owner].color]
                                        .gamma_multiply(0.45),
                                    Stroke::NONE,
                                ));
                            }
                            for (&cell, tile) in &world.tiles {
                                let center = projection.point(rect, basis(cell));
                                let points = CORNERS
                                    .map(|(x, y)| center + projection.scale * vec2(x, y * TILT));
                                let activity = tile.task.map(|index| &world.tasks[index].activity);
                                painter.add(egui::Shape::convex_polygon(
                                    points.to_vec(),
                                    tile_color(
                                        activity,
                                        PROJECT_COLORS[world.projects[tile.project].color],
                                    ),
                                    Stroke::new(0.5, Color32::from_rgb(205, 190, 148)),
                                ));
                            }
                            let half_view = canvas.size() * (0.5 / self.scale);
                            let center = projection.point(rect, self.center);
                            let viewport = Rect::from_center_size(
                                center,
                                half_view * (2.0 * projection.scale),
                            );
                            if let Some(visible) = viewport
                                .intersect(rect)
                                .is_positive()
                                .then(|| viewport.intersect(rect))
                            {
                                painter.rect_stroke(
                                    visible,
                                    1.0,
                                    Stroke::new(1.5, Color32::from_rgb(244, 218, 151)),
                                    egui::StrokeKind::Inside,
                                );
                            }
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
                        painter.rect_stroke(
                            rect,
                            2.0,
                            Stroke::new(1.0, BORDER.gamma_multiply(0.6)),
                            egui::StrokeKind::Inside,
                        );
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
    }
}
