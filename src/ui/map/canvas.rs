//! Camera (pan, zoom) and painting.

use std::sync::Arc;
use std::time::Duration;

use eframe::egui::epaint::CircleShape;
use eframe::egui::{
    self, Align2, Color32, FontId, Galley, Painter, Pos2, Rect, Shape, Stroke, Ui, Vec2, vec2,
};

use super::keys::Zoom;
use super::marks::{Icon, MarkAtlas};
use super::scene::{Status, World};
use super::{CORNERS, ROOT_3, TILT, basis};
use crate::core::geom::{HexCell, hex_line, nearest_cell, neighbors};
use crate::ui::task_feed::{Activity, RunAppearance};

const LIFT: f32 = 0.23;
const MIN_SCALE: f32 = 3.0;
const GRID_SCALE: f32 = 12.0;
const DEFAULT_SCALE: f32 = 60.0;
const MAX_SCALE: f32 = 118.0;
const TITLE_SCALE: f32 = 42.0;
const MARK_SHARE: f32 = 0.7;
const MARK_TEXELS: f32 = 2.0 * MARK_SHARE * ROOT_3 * MAX_SCALE;
const ZOOM_STEP: f32 = 1.25;
const PROJECT_COLORS: [Color32; 4] = [
    Color32::from_rgb(52, 88, 77),
    Color32::from_rgb(86, 68, 51),
    Color32::from_rgb(62, 77, 103),
    Color32::from_rgb(83, 67, 88),
];
const GRID_OUTLINE: Color32 = Color32::from_gray(58);
pub(crate) const GOLD: Color32 = Color32::from_rgb(240, 187, 107);
pub(crate) const CURSOR: Color32 = Color32::from_rgb(118, 196, 255);
const GREEN_HEX: Color32 = Color32::from_rgb(46, 132, 75);
const RED_HEX: Color32 = Color32::from_rgb(165, 61, 70);
const RED_MARK: Color32 = Color32::from_rgb(145, 54, 62);
const YELLOW_HEX: Color32 = Color32::from_rgb(164, 125, 36);
const YELLOW_MARK: Color32 = Color32::from_rgb(144, 110, 32);
const TITLE_SHADOW: Color32 = Color32::from_black_alpha(225);
const UNSTARTED_HEX: Color32 = Color32::from_rgba_premultiplied(98, 98, 98, 192);
const UNSTARTED_EDGE: Color32 = Color32::from_rgba_premultiplied(135, 135, 135, 210);
const LINK: Color32 = Color32::from_rgb(236, 236, 228);
const LINK_EDGE: Color32 = Color32::from_black_alpha(150);
const RUNNING_PULSE_PERIOD: f64 = 2.6;
const SELECTED_PULSE_PERIOD: f64 = 3.2;

pub(super) struct Camera {
    center: Vec2,
    scale: f32,
    fit_on_open: bool,
    pan_from: Option<Pos2>,
    grid_texture: Option<egui::TextureHandle>,
    marks: Option<MarkAtlas>,
    view: Option<Rect>,
}

struct Title {
    rect: Rect,
    clear: Rect,
    text: Arc<Galley>,
    shadow: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HexHighlight {
    Selected,
    Cursor,
    Hover,
}

// Highest rank first: a hex with two highlights shows the first one.
struct HexHighlights([(Option<HexCell>, HexHighlight); 3]);

impl HexHighlights {
    fn new(selected: Option<HexCell>, cursor: Option<HexCell>, hover: Option<HexCell>) -> Self {
        Self([
            (selected, HexHighlight::Selected),
            (cursor, HexHighlight::Cursor),
            (hover, HexHighlight::Hover),
        ])
    }

    fn of(&self, cell: HexCell) -> Option<HexHighlight> {
        self.0
            .iter()
            .find(|&&(highlighted, _)| highlighted == Some(cell))
            .map(|&(_, highlight)| highlight)
    }

    // Lowest rank first, so the selection is painted on top.
    fn cells(&self) -> impl Iterator<Item = (HexCell, HexHighlight)> + '_ {
        self.0.iter().rev().filter_map(|&(cell, highlight)| {
            cell.filter(|&cell| self.of(cell) == Some(highlight))
                .map(|cell| (cell, highlight))
        })
    }
}

impl Camera {
    pub(super) fn new(world: &World) -> Self {
        let center = world
            .projects
            .first()
            .map_or(Vec2::ZERO, |value| basis(value.anchor));
        Self {
            center,
            scale: DEFAULT_SCALE,
            fit_on_open: world.projects.len() >= 10,
            pan_from: None,
            grid_texture: None,
            marks: None,
            view: None,
        }
    }

    pub(super) fn view(&self) -> Option<Rect> {
        self.view
    }

    pub(super) fn shows(&self, cell: HexCell) -> bool {
        self.view
            .is_some_and(|view| view.contains(self.center_of(view, cell)))
    }

    pub(super) fn center_hex(&self) -> Option<HexCell> {
        self.view.map(|view| self.ground_hex(view, view.center()))
    }

    pub(super) fn reveal(&mut self, cell: HexCell, covered: Option<Rect>) {
        let Some(view) = self.view else {
            return;
        };
        let clear = covered.map_or(view, |panel| uncovered(view, panel, 2.0 * self.scale));
        if !clear.is_positive() {
            return;
        }
        let point = self.center_of(view, cell);
        let target = if clear.contains(point) {
            // At most a quarter of each side, so `inner` cannot invert and make `clamp` panic.
            let margin = (1.5 * self.scale).min(0.25 * clear.width().min(clear.height()));
            let inner = clear.shrink(margin);
            point.clamp(inner.min, inner.max)
        } else {
            clear.center()
        };
        self.center += (point - target) / self.scale;
    }

    pub(super) fn zoom_step(&mut self, zoom: Zoom, focus: Option<HexCell>) {
        let Some(view) = self.view else {
            return;
        };
        let pointer = focus.map_or(view.center(), |cell| self.center_of(view, cell));
        let amount = match zoom {
            Zoom::In => ZOOM_STEP,
            Zoom::Out => ZOOM_STEP.recip(),
        };
        self.zoom(view, pointer, amount);
    }

    pub(super) fn viewpoint(&self) -> (Vec2, f32) {
        (self.center, self.scale / DEFAULT_SCALE * 100.0)
    }

    pub(super) fn recenter(&mut self, center: Vec2) {
        self.center = center;
    }

    // A large map has no view to save until a frame with a positive size fits it.
    pub(super) fn center_and_scale(&self) -> Option<(Vec2, f32)> {
        (!self.fit_on_open).then_some((self.center, self.scale))
    }

    pub(super) fn restore(&mut self, center: Vec2, scale: f32) {
        self.center = center;
        self.scale = scale.clamp(MIN_SCALE, MAX_SCALE);
        self.fit_on_open = false;
    }

    fn origin(&self, rect: Rect) -> Pos2 {
        rect.center() - self.center * self.scale
    }

    fn center_of(&self, rect: Rect, cell: HexCell) -> Pos2 {
        self.origin(rect) + basis(cell) * self.scale
    }

    fn zoom(&mut self, rect: Rect, pointer: Pos2, amount: f32) {
        let focus = (pointer - self.origin(rect)) / self.scale;
        self.scale = (self.scale * amount).clamp(MIN_SCALE, MAX_SCALE);
        self.center = focus - (pointer - rect.center()) / self.scale;
    }

    fn visible(&self, rect: Rect) -> Vec<HexCell> {
        let origin = self.origin(rect);
        let q_min = ((rect.left() - origin.x) / (1.5 * self.scale)).floor() as i32 - 1;
        let q_max = ((rect.right() - origin.x) / (1.5 * self.scale)).ceil() as i32 + 1;
        let dy = ROOT_3 * TILT * self.scale;
        let mut out = Vec::new();
        for q in q_min..=q_max {
            let base = origin.y + dy * q as f32 * 0.5;
            let r_min = ((rect.top() - base) / dy).floor() as i32 - 1;
            let r_max = ((rect.bottom() - base) / dy).ceil() as i32 + 1;
            out.extend((r_min..=r_max).map(|r| (q, r)));
        }
        out.sort_unstable_by_key(|&(q, r)| (q + 2 * r, q));
        out
    }

    fn pan(&mut self, view: &egui::Response) {
        let clicked = view.clicked();
        view.ctx.input(|input| {
            let pointer = &input.pointer;
            if view.is_pointer_button_down_on() && pointer.primary_pressed() {
                self.pan_from = pointer.press_origin();
            }
            // A release can arrive in the same frame as the last motion. Egui
            // clears its drag flag before the canvas sees that frame.
            if let (Some(from), Some(to)) = (self.pan_from, pointer.interact_pos())
                && (view.dragged() || (pointer.primary_released() && !clicked))
            {
                self.center -= (to - from) / self.scale;
                self.pan_from = Some(to);
            }
            if !pointer.primary_down() {
                self.pan_from = None;
            }
        });
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        world: &World,
        selected: Option<HexCell>,
        cursor: Option<HexCell>,
        animation_time: Option<f64>,
    ) -> Option<HexCell> {
        let (view, painter) = ui.allocate_painter(
            ui.available_size(),
            egui::Sense::click_and_drag() - egui::Sense::FOCUSABLE,
        );
        self.view = Some(view.rect);
        if self.fit_on_open && view.rect.is_positive() {
            self.fit_on_open = false;
            self.fit(view.rect, world);
        }
        self.pan(&view);
        if view.hovered()
            && let Some(pointer) = view.hover_pos()
        {
            let scroll = ui.input(|input| input.smooth_scroll_delta.y);
            self.zoom(view.rect, pointer, (scroll * 0.0038).exp());
        }
        let visible = if self.scale >= GRID_SCALE {
            self.visible(view.rect)
        } else {
            // The repeated grid texture does not need individual empty hexes.
            let margin = view.rect.expand(self.scale * 2.0);
            let mut cells: Vec<_> = world
                .tiles
                .keys()
                .copied()
                .filter(|&cell| margin.contains(self.center_of(view.rect, cell)))
                .collect();
            cells.sort_unstable_by_key(|&(q, r)| (q + 2 * r, q));
            cells
        };
        painter.rect_filled(view.rect, 0.0, Color32::BLACK);
        let outline = Stroke::new(0.8, GRID_OUTLINE);
        if self.scale >= GRID_SCALE {
            for &cell in &visible {
                let corners = self.top(view.rect, cell, 0.0);
                // Adjacent hexes share an edge. Draw just one side of each pair.
                for i in 0..3 {
                    painter.line_segment([corners[i], corners[i + 1]], outline);
                }
            }
        } else {
            self.paint_far_grid(&painter, view.rect);
        }
        let mut overlays = Vec::new();
        let animation_area = view.rect.expand(self.scale);
        let tile_lift = |cell, activity: Option<&Activity>| {
            let period = match activity?.run {
                RunAppearance::Running => RUNNING_PULSE_PERIOD,
                _ if selected == Some(cell) => SELECTED_PULSE_PERIOD,
                _ => return None,
            };
            let time = animation_time?;
            animation_area
                .contains(self.center_of(view.rect, cell))
                .then(|| pulse_lift(self.scale, time, cell, period))
        };
        let pick = |pointer: Pos2| {
            visible
                .iter()
                .rev()
                .find(|&&cell| {
                    world.tiles.get(&cell).is_some_and(|tile| {
                        let activity = tile.task.map(|i| &world.tasks[i].activity);
                        let lift = tile_lift(cell, activity).unwrap_or(LIFT);
                        contains(&self.top(view.rect, cell, lift), pointer)
                    })
                })
                .copied()
                .or_else(|| {
                    let ground = self.ground_hex(view.rect, pointer);
                    (!world.tiles.contains_key(&ground)).then_some(ground)
                })
        };
        let hover = view.hover_pos().and_then(pick);
        let clicked = if view.clicked() {
            view.interact_pointer_pos().and_then(pick)
        } else {
            None
        };
        let highlights = HexHighlights::new(selected, cursor, hover);
        self.paint_reserves(&painter, view.rect, world, &highlights);
        for (cell, highlight) in highlights.cells() {
            if !world.tiles.contains_key(&cell) && !world.reserves.contains_key(&cell) {
                let color = match highlight {
                    HexHighlight::Selected => GOLD,
                    HexHighlight::Cursor => CURSOR,
                    HexHighlight::Hover => GRID_OUTLINE,
                };
                polygon(
                    &painter,
                    &self.top(view.rect, cell, 0.0),
                    Color32::TRANSPARENT,
                    Stroke::new(1.6, color),
                );
            }
        }
        let mut animating = false;
        for &cell in &visible {
            let Some(tile) = world.tiles.get(&cell) else {
                continue;
            };
            let task = tile.task.map(|index| &world.tasks[index]);
            let activity = task.map(|task| &task.activity);
            let pulse = tile_lift(cell, activity);
            animating |= pulse.is_some();
            let lift = pulse.unwrap_or(LIFT);
            let base = self.top(view.rect, cell, 0.0);
            let top = self.top(view.rect, cell, lift);
            let color = tile_color(activity, PROJECT_COLORS[world.projects[tile.project].color]);
            for i in 0..3 {
                polygon(
                    &painter,
                    &[top[i], top[i + 1], base[i + 1], base[i]],
                    color.gamma_multiply(if i == 0 { 0.65 } else { 0.42 }),
                    Stroke::NONE,
                );
            }
            let highlight = highlights.of(cell);
            let edge = match highlight {
                Some(HexHighlight::Selected) => GOLD,
                Some(HexHighlight::Cursor) => CURSOR,
                Some(HexHighlight::Hover) => Color32::WHITE,
                None if color == UNSTARTED_HEX => UNSTARTED_EDGE,
                None => color.gamma_multiply(1.5),
            };
            polygon(
                &painter,
                &top,
                color,
                Stroke::new(if highlight.is_some() { 2.5 } else { 1.1 }, edge),
            );
            if let Some(task) = task {
                let mark = status_mark(self.scale, task.activity.kind);
                if mark.is_some() || self.scale >= TITLE_SCALE {
                    let at = |level: f32| {
                        self.center_of(view.rect, cell) - vec2(0.0, level * self.scale)
                    };
                    let peak = pulse.map_or(LIFT, |_| LIFT + pulse_height(self.scale));
                    let travel = Rect::from_two_pos(at(LIFT), at(peak));
                    overlays.push((at(lift), &task.title, mark, travel));
                }
            }
        }
        let titles: Vec<_> = if self.scale >= TITLE_SCALE {
            overlays
                .iter()
                .map(|&(center, title, mark, travel)| {
                    let caption: String = title.chars().take(17).collect();
                    let text = painter.layout_no_wrap(
                        caption,
                        FontId::proportional((self.scale * 0.19).clamp(9.0, 17.0)),
                        Color32::PLACEHOLDER,
                    );
                    Title {
                        rect: Align2::CENTER_CENTER.anchor_size(center, text.size()),
                        clear: travel.expand2(text.size() / 2.0),
                        text,
                        shadow: mark.is_some(),
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let labels: Vec<_> = world
            .projects
            .iter()
            .filter_map(|project| {
                let at = self.center_of(view.rect, project.anchor) - vec2(0.0, self.scale * 0.92);
                view.rect.expand(40.0).contains(at).then(|| {
                    let text = painter.layout_no_wrap(
                        project.name.to_uppercase(),
                        FontId::proportional(14.0),
                        Color32::WHITE,
                    );
                    (Align2::CENTER_CENTER.anchor_size(at, text.size()), text)
                })
            })
            .collect();
        let title_rects: Vec<_> = titles.iter().map(|title| title.clear).collect();
        let label_rects: Vec<_> = labels.iter().map(|&(rect, _)| rect).collect();
        // Each texture switch is a draw call, so all marks share one mesh and titles follow it.
        if overlays.iter().any(|(_, _, mark, _)| mark.is_some()) {
            let atlas = self
                .marks
                .get_or_insert_with(|| MarkAtlas::load(ui.ctx(), MARK_TEXELS));
            let mut mesh = egui::Mesh::with_texture(atlas.texture_id());
            let longer = MARK_SHARE * ROOT_3 * self.scale;
            let pixels_per_point = ui.ctx().pixels_per_point();
            for &(center, _, mark, _) in &overlays {
                if let Some((icon, color)) = mark {
                    let (rect, uv) = atlas.quad(icon, center, longer, pixels_per_point);
                    mesh.add_rect_with_uv(rect, uv, color);
                }
            }
            painter.add(mesh);
        }
        self.paint_links(&painter, view.rect, world, &title_rects, &label_rects);
        for title in titles {
            if title.shadow {
                painter.galley(
                    title.rect.min + vec2(0.0, 1.0),
                    title.text.clone(),
                    TITLE_SHADOW,
                );
            }
            painter.galley(title.rect.min, title.text, Color32::from_rgb(244, 238, 217));
        }
        if animating {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }
        for (cell, highlight) in highlights.cells() {
            if let Some(&owner) = world.reserves.get(&cell) {
                let color = PROJECT_COLORS[world.projects[owner].color];
                let (fill, border) = match highlight {
                    HexHighlight::Selected => (0.84, color.gamma_multiply(1.55)),
                    HexHighlight::Cursor => (0.68, CURSOR),
                    HexHighlight::Hover => (0.68, color.gamma_multiply(1.35)),
                };
                polygon(
                    &painter,
                    &self.top(view.rect, cell, 0.0),
                    color.gamma_multiply(fill),
                    Stroke::new(1.6, border),
                );
            }
        }
        for (rect, text) in labels {
            painter.galley(rect.min, text, Color32::WHITE);
        }
        clicked
    }

    fn paint_reserves(
        &self,
        painter: &Painter,
        rect: Rect,
        world: &World,
        highlights: &HexHighlights,
    ) {
        let margin = rect.expand(self.scale * 2.0);
        let mut dashes = Vec::new();
        let width = if self.scale >= GRID_SCALE { 1.2 } else { 0.75 };
        for (&cell, &owner) in &world.reserves {
            if highlights.of(cell).is_some() || !margin.contains(self.center_of(rect, cell)) {
                continue;
            }
            let points = self.top(rect, cell, 0.0);
            let color = PROJECT_COLORS[world.projects[owner].color].gamma_multiply(1.15);
            for edge in reserve_frontier(world, cell) {
                let start = points[edge];
                let end = points[(edge + 1) % points.len()];
                let count = (start.distance(end) / 13.0).round().max(1.0) as u32;
                let step = (end - start) / count as f32;
                for dash in 0..count {
                    let start = start + step * dash as f32;
                    dashes.push(Shape::line_segment(
                        [start + step * 0.28, start + step * 0.72],
                        Stroke::new(width, color),
                    ));
                }
            }
        }
        painter.extend(dashes);
    }

    fn paint_links(
        &self,
        painter: &Painter,
        rect: Rect,
        world: &World,
        titles: &[Rect],
        labels: &[Rect],
    ) {
        let dot = (self.scale * 0.05).clamp(0.8, 4.5);
        let spacing = (self.scale * 0.22).max(dot * 3.0);
        let arrow = (self.scale * 0.3).clamp(2.5, 30.0);
        let gap = self.scale * 0.24;
        let edge = Stroke::new((dot * 0.3).max(0.5), LINK_EDGE);
        let clearance = dot + edge.width;
        let area = rect.expand(self.scale * 2.0);
        let lifted = |cell| self.center_of(rect, cell) - vec2(0.0, LIFT * self.scale);
        let mut shapes = Vec::new();
        for &(from, to) in &world.links {
            let bounds = Rect::from_two_pos(lifted(from), lifted(to)).expand(self.scale);
            if !area.intersects(bounds) {
                continue;
            }
            let points: Vec<Pos2> = hex_line(from, to).map(lifted).collect();
            let [.., before, last] = points[..] else {
                continue;
            };
            let near = |texts: &[Rect]| -> Vec<Rect> {
                texts
                    .iter()
                    .copied()
                    .filter(|text| text.intersects(bounds))
                    .collect()
            };
            let (near_titles, near_labels) = (near(titles), near(labels));
            let head = arrowhead(before, last, gap, arrow, &near_titles, &near_labels);
            let length: f32 = points
                .windows(2)
                .map(|pair| pair[0].distance(pair[1]))
                .sum();
            let end = head.map_or(length - gap, |(_, base_distance)| {
                length - base_distance - 0.5 * spacing
            });
            let run = end - gap;
            if run >= 0.0 {
                let steps = (run / spacing).round();
                let distances =
                    (0..=steps as usize).map(|step| gap + run * step as f32 / steps.max(1.0));
                shapes.extend(
                    along(&points, distances)
                        .filter(|&center| {
                            area.contains(center)
                                && !near_titles
                                    .iter()
                                    .chain(&near_labels)
                                    .any(|text| text.expand(clearance).contains(center))
                        })
                        .map(|center| {
                            Shape::Circle(CircleShape {
                                center,
                                radius: dot,
                                fill: LINK,
                                stroke: edge,
                            })
                        }),
                );
            }
            if let Some((head, _)) = head {
                shapes.push(Shape::convex_polygon(head.to_vec(), LINK, edge));
            }
        }
        painter.extend(shapes);
    }

    fn paint_far_grid(&mut self, painter: &Painter, rect: Rect) {
        let origin = self.origin(rect);
        let period = self.scale * vec2(3.0, ROOT_3 * TILT);
        let uv = |point: Pos2| {
            let delta = point - origin;
            egui::pos2(delta.x / period.x, delta.y / period.y)
        };
        let texture = self.grid_texture.get_or_insert_with(|| {
            painter.ctx().load_texture(
                "surveyor-grid-tile",
                grid_tile(),
                egui::TextureOptions {
                    wrap_mode: egui::TextureWrapMode::Repeat,
                    ..egui::TextureOptions::LINEAR
                },
            )
        });
        painter.image(
            texture.id(),
            rect,
            Rect::from_min_max(uv(rect.min), uv(rect.max)),
            Color32::from_gray(52),
        );
    }

    fn ground_hex(&self, rect: Rect, pointer: Pos2) -> HexCell {
        let point = (pointer - self.origin(rect)) / self.scale;
        let q = point.x / 1.5;
        let r = point.y / (ROOT_3 * TILT) - q * 0.5;
        nearest_cell(f64::from(q), f64::from(r))
    }

    fn fit(&mut self, rect: Rect, world: &World) {
        let Some(&first) = world.tiles.keys().next() else {
            return;
        };
        let (mut min, mut max) = (basis(first), basis(first));
        for cell in world.tiles.keys().copied() {
            let point = basis(cell);
            min = min.min(point);
            max = max.max(point);
        }
        self.center = (min + max) / 2.0;
        let span = max - min + vec2(10.0, 9.0);
        self.scale = (rect.width() / span.x)
            .min(rect.height() / span.y)
            .clamp(MIN_SCALE, MAX_SCALE);
    }

    fn top(&self, rect: Rect, cell: HexCell, height: f32) -> [Pos2; 6] {
        let center = self.center_of(rect, cell);
        CORNERS.map(|(x, y)| center + self.scale * vec2(x, y * TILT - height))
    }
}

// The strips above and below the panel are a fallback for narrow views.
fn uncovered(view: Rect, panel: Rect, hex_width: f32) -> Rect {
    if !view.intersects(panel) {
        return view;
    }
    let left = Rect::from_min_max(view.min, egui::pos2(panel.left(), view.bottom()));
    let right = Rect::from_min_max(egui::pos2(panel.right(), view.top()), view.max);
    let above = Rect::from_min_max(view.min, egui::pos2(view.right(), panel.top()));
    let below = Rect::from_min_max(egui::pos2(view.left(), panel.bottom()), view.max);
    let side = if left.width() >= right.width() {
        left
    } else {
        right
    };
    let row = if above.height() >= below.height() {
        above
    } else {
        below
    };
    [side, row]
        .into_iter()
        .find(|strip| strip.width().min(strip.height()) >= hex_width)
        .unwrap_or(view)
}

fn reserve_frontier(world: &World, cell: HexCell) -> impl Iterator<Item = usize> + '_ {
    // The clockwise order of the six neighbor offsets matches the sides of CORNERS.
    neighbors(cell).enumerate().filter_map(move |(edge, next)| {
        (!world.tiles.contains_key(&next) && !world.reserves.contains_key(&next)).then_some(edge)
    })
}

// The projected lattice repeats every two columns and one row.
fn grid_tile() -> egui::ColorImage {
    let dimensions = [144, 54];
    let mut image = egui::ColorImage::new(dimensions, Color32::TRANSPARENT);
    let mut edges = Vec::new();
    for q in -1..=3 {
        for r in -2..=2 {
            let base = basis((q, r));
            let corners = CORNERS.map(|(x, y)| base + vec2(x, y * TILT));
            edges.extend((0..3).map(|i| (corners[i], corners[i + 1])));
        }
    }
    for y in 0..dimensions[1] {
        for x in 0..dimensions[0] {
            let point = vec2(
                (x as f32 + 0.5) / dimensions[0] as f32 * 3.0,
                (y as f32 + 0.5) / dimensions[1] as f32 * ROOT_3 * TILT,
            );
            let distance_sq = edges
                .iter()
                .map(|&(a, b)| {
                    let edge = b - a;
                    let fraction = ((point - a).dot(edge) / edge.length_sq()).clamp(0.0, 1.0);
                    (point - a - fraction * edge).length_sq()
                })
                .fold(f32::INFINITY, f32::min);
            let alpha = ((0.09 - distance_sq.sqrt()) / 0.035).clamp(0.0, 1.0);
            image.pixels[y * dimensions[0] + x] = Color32::from_white_alpha((255.0 * alpha) as u8);
        }
    }
    image
}

fn arrowhead(
    before: Pos2,
    last: Pos2,
    gap: f32,
    arrow: f32,
    titles: &[Rect],
    labels: &[Rect],
) -> Option<([Pos2; 3], f32)> {
    let direction = (last - before).normalized();
    let edge_distance = last.distance(before) / 2.0;
    let step = (arrow * 0.1).max(0.5);
    let clear = |head: &[Pos2; 3], texts: &[Rect]| {
        !texts.iter().any(|text| overlaps(head, text.expand(1.5)))
    };
    [labels, &[]].into_iter().find_map(|avoided_labels| {
        [1.0, 0.8, 0.64, 0.51, 0.41].into_iter().find_map(|share| {
            let length = arrow * share;
            let limit = (edge_distance - length).max(gap);
            (0..)
                .map(|index| gap + step * index as f32)
                .take_while(|&back| back <= limit)
                .find_map(|back| {
                    let tip = last - direction * back;
                    let base = tip - direction * length;
                    let side = direction.rot90() * (length * 0.35);
                    let head = [tip, base + side, base - side];
                    (clear(&head, titles) && clear(&head, avoided_labels))
                        .then_some((head, back + length))
                })
        })
    })
}

fn overlaps(triangle: &[Pos2; 3], rect: Rect) -> bool {
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    Rect::from_points(triangle).intersects(rect)
        && (0..3).all(|i| {
            let [a, b, c] = [triangle[i], triangle[(i + 1) % 3], triangle[(i + 2) % 3]];
            let normal = (b - a).rot90();
            let inside = normal.dot(c - a);
            corners
                .iter()
                .any(|&corner| normal.dot(corner - a) * inside > 0.0)
        })
}

fn along(points: &[Pos2], distances: impl Iterator<Item = f32>) -> impl Iterator<Item = Pos2> {
    let mut segments = points.windows(2).peekable();
    let mut walked = 0.0;
    distances.map_while(move |distance| {
        loop {
            let pair = segments.peek()?;
            let length = pair[0].distance(pair[1]);
            if distance <= walked + length {
                return Some(pair[0].lerp(pair[1], (distance - walked) / length));
            }
            walked += length;
            segments.next();
        }
    })
}

fn pulse_lift(scale: f32, time: f64, (q, r): HexCell, period: f64) -> f32 {
    let offset = (i64::from(q) * 37 + i64::from(r) * 53).rem_euclid(97) as f64 / 97.0;
    let angle = (time / period + offset) * std::f64::consts::TAU;
    LIFT + pulse_height(scale) * (0.5 - 0.5 * angle.cos()) as f32
}

fn pulse_height(scale: f32) -> f32 {
    (scale * 0.10).clamp(0.6, 8.0) / scale
}

fn tile_color(activity: Option<&Activity>, territory: Color32) -> Color32 {
    let Some(activity) = activity else {
        return territory;
    };
    match activity.kind {
        Status::Running => GREEN_HEX,
        Status::Blocked | Status::Failed => RED_HEX,
        Status::Waiting => YELLOW_HEX,
        Status::Idle | Status::Queued => match activity.run {
            RunAppearance::Unstarted => UNSTARTED_HEX,
            RunAppearance::Running => GREEN_HEX,
            RunAppearance::Started => territory,
        },
        _ => territory,
    }
}

fn status_mark(scale: f32, kind: Status) -> Option<(Icon, Color32)> {
    if scale < 7.0 {
        return None;
    }
    match kind {
        Status::Blocked => Some((Icon::Prohibit, RED_MARK)),
        Status::Failed => Some((Icon::X, RED_MARK)),
        Status::Waiting => Some((Icon::HandPalm, YELLOW_MARK)),
        _ => None,
    }
}

pub(super) fn status_color(kind: Status) -> Color32 {
    match kind {
        Status::Running => Color32::from_rgb(128, 237, 161),
        Status::Waiting => Color32::from_rgb(255, 210, 92),
        Status::Blocked | Status::Failed => Color32::from_rgb(255, 120, 129),
        _ => Color32::from_gray(170),
    }
}

fn polygon(painter: &Painter, points: &[Pos2], color: Color32, stroke: Stroke) {
    painter.add(Shape::convex_polygon(points.to_vec(), color, stroke));
}

fn contains(points: &[Pos2; 6], pointer: Pos2) -> bool {
    (0..6).all(|i| {
        let edge = points[(i + 1) % 6] - points[i];
        let delta = pointer - points[i];
        edge.x * delta.y - edge.y * delta.x >= 0.0
    })
}

#[cfg(test)]
mod tests {
    use eframe::egui::epaint::{ColorMode, Mesh, PathShape, Vertex};
    use eframe::egui::{Event, RawInput};

    use super::*;
    use crate::ui::map::scene::{SceneTask, SceneTerritory, Tile};

    const VIEW: Rect = Rect {
        min: Pos2::ZERO,
        max: Pos2::new(800.0, 500.0),
    };

    // A 60 point hex radius puts (0, 0) at the view center and each column 90 points apart.
    fn camera_over(view: Rect) -> Camera {
        Camera {
            center: Vec2::ZERO,
            scale: 60.0,
            fit_on_open: false,
            pan_from: None,
            grid_texture: None,
            marks: None,
            view: Some(view),
        }
    }

    fn revealed(cell: HexCell, covered: Option<Rect>) -> Pos2 {
        let mut camera = camera_over(VIEW);
        camera.reveal(cell, covered);
        camera.center_of(VIEW, cell)
    }

    fn assert_near(actual: Pos2, expected: Pos2) {
        assert!(
            actual.distance(expected) < 0.01,
            "{actual:?} is not at {expected:?}"
        );
    }

    fn task_world(tasks: &[(HexCell, Status)]) -> World {
        World::from_territories(vec![SceneTerritory {
            name: "Fixture".into(),
            anchor: (0, 0),
            workspace: "/fixture".into(),
            tasks: tasks
                .iter()
                .map(|&(cell, status)| SceneTask {
                    cell,
                    title: "Task".into(),
                    objective: String::new(),
                    status,
                    detail: None,
                    linked_from: Vec::new(),
                })
                .collect(),
        }])
        .expect("fixture world")
    }

    fn frame(
        ctx: &egui::Context,
        pointer: Option<Pos2>,
        mut show: impl FnMut(&mut Ui),
    ) -> Vec<Shape> {
        let output = ctx.run(
            RawInput {
                screen_rect: Some(VIEW),
                events: pointer.map(Event::PointerMoved).into_iter().collect(),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| show(ui));
            },
        );
        output
            .shapes
            .into_iter()
            .map(|clipped| clipped.shape)
            .collect()
    }

    fn painted(
        selected: Option<HexCell>,
        cursor: Option<HexCell>,
        hover: Option<HexCell>,
    ) -> Vec<PathShape> {
        let world = task_world(&[((0, 0), Status::Idle)]);
        let ctx = egui::Context::default();
        let mut camera = Camera::new(&world);
        let mut shapes = Vec::new();
        for pointer in [
            None,
            hover.map(|cell| camera_over(VIEW).center_of(VIEW, cell)),
        ] {
            shapes = frame(&ctx, pointer, |ui| {
                camera.show(ui, &world, selected, cursor, None);
            });
        }
        shapes
            .into_iter()
            .filter_map(|shape| match shape {
                Shape::Path(path) if path.points.len() == 6 => Some(path),
                _ => None,
            })
            .collect()
    }

    fn painted_task(ctx: &egui::Context, status: Status) -> (Vec<Shape>, Camera) {
        let world = task_world(&[((0, 0), status)]);
        let mut camera = camera_over(VIEW);
        let shapes = frame(ctx, None, |ui| {
            camera.show(ui, &world, None, None, None);
        });
        (shapes, camera)
    }

    fn title_shadows(shapes: &[Shape]) -> usize {
        shapes
            .iter()
            .filter(
                |shape| matches!(shape, Shape::Text(text) if text.fallback_color == TITLE_SHADOW),
            )
            .count()
    }

    fn stroked(paths: &[PathShape], color: Color32) -> Vec<&PathShape> {
        paths
            .iter()
            .filter(|path| matches!(path.stroke.color, ColorMode::Solid(stroke) if stroke == color))
            .collect()
    }

    fn center(path: &PathShape) -> Pos2 {
        Rect::from_points(&path.points).center()
    }

    #[test]
    fn reveal_pans_only_as_far_as_the_margin() {
        assert_near(revealed((2, -1), None), Pos2::new(580.0, 250.0));
        assert_near(revealed((4, -2), None), Pos2::new(800.0 - 90.0, 250.0));
        assert_near(revealed((-4, 2), None), Pos2::new(90.0, 250.0));
        let below = revealed((0, 3), None);
        assert_near(below, Pos2::new(400.0, 500.0 - 90.0));
    }

    #[test]
    fn reveal_centers_a_hex_that_is_out_of_sight() {
        assert_near(revealed((10, -5), None), VIEW.center());
        assert_near(revealed((0, -40), None), VIEW.center());
    }

    #[test]
    fn reveal_keeps_the_hex_clear_of_the_panel() {
        let right = Rect::from_min_max(Pos2::new(600.0, 0.0), Pos2::new(800.0, 500.0));
        assert_near(
            revealed((2, -1), Some(right)),
            Pos2::new(600.0 - 90.0, 250.0),
        );
        assert_near(revealed((4, -2), Some(right)), Pos2::new(300.0, 250.0));
        let short = Rect::from_min_max(Pos2::new(600.0, 400.0), Pos2::new(800.0, 500.0));
        assert_near(revealed((4, -2), Some(short)), Pos2::new(300.0, 250.0));
        let left = Rect::from_min_max(Pos2::ZERO, Pos2::new(200.0, 500.0));
        assert_near(
            revealed((-2, 1), Some(left)),
            Pos2::new(200.0 + 90.0, 250.0),
        );
        let elsewhere = Rect::from_min_max(Pos2::new(900.0, 0.0), Pos2::new(1000.0, 100.0));
        assert_near(revealed((4, -2), Some(elsewhere)), Pos2::new(710.0, 250.0));
    }

    #[test]
    fn uncovered_is_the_wider_side_beside_the_panel_column() {
        let left_part = Rect::from_min_max(Pos2::ZERO, Pos2::new(600.0, 500.0));
        let tall = Rect::from_min_max(Pos2::new(600.0, 100.0), Pos2::new(780.0, 480.0));
        assert_eq!(uncovered(VIEW, tall, 120.0), left_part);
        let short = Rect::from_min_max(Pos2::new(600.0, 420.0), Pos2::new(780.0, 480.0));
        assert_eq!(
            uncovered(VIEW, short, 120.0),
            left_part,
            "the column above counts too"
        );
        let top_left = Rect::from_min_max(Pos2::new(-20.0, -20.0), Pos2::new(300.0, 100.0));
        assert_eq!(
            uncovered(VIEW, top_left, 120.0),
            Rect::from_min_max(Pos2::new(300.0, 0.0), VIEW.max)
        );
    }

    #[test]
    fn a_panel_with_no_room_beside_it_leaves_the_strip_above_or_below() {
        let view = Rect::from_min_max(Pos2::ZERO, Pos2::new(360.0, 300.0));
        let low = Rect::from_min_max(Pos2::new(0.0, 183.0), Pos2::new(352.0, 282.0));
        let above = Rect::from_min_max(Pos2::ZERO, Pos2::new(360.0, 183.0));
        assert_eq!(uncovered(view, low, 120.0), above);
        let high = Rect::from_min_max(Pos2::new(50.0, 10.0), Pos2::new(402.0, 100.0));
        assert_eq!(
            uncovered(view, high, 120.0),
            Rect::from_min_max(Pos2::new(0.0, 100.0), view.max)
        );
        let tall = Rect::from_min_max(Pos2::new(0.0, 8.0), Pos2::new(352.0, 292.0));
        assert_eq!(uncovered(view, tall, 120.0), view, "no strip has room");

        let mut camera = camera_over(view);
        camera.reveal((0, 0), Some(low));
        let margin = 0.25 * above.height();
        assert_near(
            camera.center_of(view, (0, 0)),
            Pos2::new(180.0, above.bottom() - margin),
        );
    }

    #[test]
    fn reveal_survives_tiny_and_covered_views() {
        let tiny = Rect::from_min_size(Pos2::ZERO, vec2(10.0, 10.0));
        let mut camera = camera_over(tiny);
        camera.reveal((0, 0), None);
        assert_near(camera.center_of(tiny, (0, 0)), tiny.center());
        camera.reveal((1, 0), None);
        assert_near(camera.center_of(tiny, (1, 0)), tiny.center());

        let all = VIEW.expand(10.0);
        assert_near(revealed((4, -2), Some(all)), Pos2::new(710.0, 250.0));

        let empty = Rect::from_min_size(Pos2::new(5.0, 5.0), Vec2::ZERO);
        let mut camera = camera_over(empty);
        camera.reveal((3, 0), None);
        assert_eq!(camera.center, Vec2::ZERO, "an empty view does not move");

        let mut camera = camera_over(VIEW);
        camera.view = None;
        camera.reveal((30, 0), None);
        assert_eq!(
            camera.center,
            Vec2::ZERO,
            "nothing moves before the first frame"
        );
    }

    #[test]
    fn zoom_steps_scale_by_a_quarter_around_the_focus() {
        let mut camera = camera_over(VIEW);
        let focus = camera.center_of(VIEW, (3, -1));
        camera.zoom_step(Zoom::In, Some((3, -1)));
        assert_eq!(camera.scale, 75.0);
        assert_near(camera.center_of(VIEW, (3, -1)), focus);

        camera.zoom_step(Zoom::Out, Some((3, -1)));
        assert!((camera.scale - 60.0).abs() < 1e-3);
        assert_near(camera.center_of(VIEW, (3, -1)), focus);

        let mut camera = camera_over(VIEW);
        camera.zoom_step(Zoom::Out, None);
        assert_eq!(camera.scale, 48.0);
        assert_near(camera.center_of(VIEW, (0, 0)), VIEW.center());
        let spread = VIEW.center() + (focus - VIEW.center()) * 0.8;
        assert_near(camera.center_of(VIEW, (3, -1)), spread);
    }

    #[test]
    fn zoom_steps_stop_at_the_scale_limits() {
        let mut camera = camera_over(VIEW);
        for _ in 0..20 {
            camera.zoom_step(Zoom::In, None);
        }
        assert_eq!(camera.scale, MAX_SCALE);
        for _ in 0..40 {
            camera.zoom_step(Zoom::Out, None);
        }
        assert_eq!(camera.scale, MIN_SCALE);
        camera.view = None;
        camera.zoom_step(Zoom::In, None);
        assert_eq!(
            camera.scale, MIN_SCALE,
            "nothing changes before the first frame"
        );
    }

    #[test]
    fn a_restored_scale_stays_inside_the_scale_limits() {
        let mut camera = camera_over(VIEW);
        camera.restore(vec2(4.0, -2.0), 500.0);
        assert_eq!(
            camera.center_and_scale(),
            Some((vec2(4.0, -2.0), MAX_SCALE))
        );
        camera.restore(Vec2::ZERO, 0.5);
        assert_eq!(camera.center_and_scale(), Some((Vec2::ZERO, MIN_SCALE)));
    }

    #[test]
    fn the_cursor_has_its_own_outline_on_each_kind_of_hex() {
        let paths = painted(None, None, None);
        assert!(stroked(&paths, CURSOR).is_empty(), "no cursor, no outline");

        let camera = camera_over(VIEW);
        let paths = painted(None, Some((0, 0)), None);
        let [face] = stroked(&paths, CURSOR)[..] else {
            panic!("one cursor outline on the task");
        };
        let lifted = camera.center_of(VIEW, (0, 0)) - vec2(0.0, LIFT * 60.0);
        assert_near(center(face), lifted);
        assert_eq!(face.stroke.width, 2.5, "as wide as the hover edge");

        for cell in [(0, 1), (3, 0)] {
            let paths = painted(None, Some(cell), None);
            let [outline] = stroked(&paths, CURSOR)[..] else {
                panic!("one cursor outline at {cell:?}");
            };
            assert_near(center(outline), camera.center_of(VIEW, cell));
        }
    }

    #[test]
    fn the_selection_outranks_the_cursor_and_the_cursor_outranks_hover() {
        let paths = painted(Some((0, 0)), Some((0, 0)), None);
        assert!(stroked(&paths, CURSOR).is_empty());
        assert_eq!(stroked(&paths, GOLD).len(), 1);

        let paths = painted(None, None, Some((3, 0)));
        assert_eq!(
            stroked(&paths, GRID_OUTLINE).len(),
            1,
            "hover outlines empty ground"
        );
        let paths = painted(None, Some((3, 0)), Some((3, 0)));
        assert!(stroked(&paths, GRID_OUTLINE).is_empty());
        assert_eq!(stroked(&paths, CURSOR).len(), 1);

        let paths = painted(None, Some((0, 0)), Some((0, 0)));
        assert!(stroked(&paths, Color32::WHITE).is_empty());
        assert_eq!(stroked(&paths, CURSOR).len(), 1);
    }

    #[test]
    fn blocked_failed_and_waiting_tasks_show_a_tilted_icon_at_the_hex_center() {
        let ctx = egui::Context::default();
        let camera = camera_over(VIEW);
        let center = camera.center_of(VIEW, (0, 0)) - vec2(0.0, LIFT * camera.scale);
        let longer = 0.7 * ROOT_3 * camera.scale;
        for (status, expected) in [
            (Status::Blocked, Some((Icon::Prohibit, RED_MARK, 1.0))),
            (Status::Failed, Some((Icon::X, RED_MARK, 1.0))),
            (Status::Waiting, Some((Icon::HandPalm, YELLOW_MARK, 0.79))),
            (Status::Idle, None),
            (Status::Queued, None),
            (Status::Running, None),
            (Status::Updated, None),
            (Status::Completed, None),
            (Status::Cancelling, None),
            (Status::Stopped, None),
        ] {
            let (shapes, camera) = painted_task(&ctx, status);
            assert_eq!(
                title_shadows(&shapes),
                usize::from(expected.is_some()),
                "{status:?} title shadows"
            );
            let meshes: Vec<&Mesh> = shapes
                .iter()
                .filter_map(|shape| match shape {
                    Shape::Mesh(mesh) => Some(&**mesh),
                    _ => None,
                })
                .collect();
            let Some((icon, color, aspect)) = expected else {
                assert!(
                    meshes.is_empty(),
                    "{status:?} shows {} marks, not none",
                    meshes.len()
                );
                continue;
            };
            let [mesh] = meshes[..] else {
                panic!("{status:?} shows {} marks, not one", meshes.len());
            };
            let atlas = camera.marks.as_ref().expect("a mark loads the atlas");
            assert_eq!(mesh.texture_id, atlas.texture_id(), "{status:?} texture");
            assert!(
                mesh.vertices.iter().all(|vertex| vertex.color == color),
                "{status:?} tint"
            );
            let corners = |point: fn(&Vertex) -> Pos2| {
                Rect::from_points(&mesh.vertices.iter().map(point).collect::<Vec<_>>())
            };
            assert_eq!(
                corners(|vertex| vertex.uv),
                atlas.quad(icon, center, longer, ctx.pixels_per_point()).1,
                "{status:?} icon"
            );
            let rect = corners(|vertex| vertex.pos);
            assert!(
                rect.center().distance(center) < 0.01,
                "{status:?} mark is centered at {:?}, not {center:?}",
                rect.center()
            );
            let face = if aspect >= 1.0 {
                vec2(longer, longer / aspect)
            } else {
                vec2(longer * aspect, longer)
            };
            let tilted = vec2(face.x, face.y * TILT);
            assert!(
                (rect.width() / tilted.x - 1.0).abs() < 0.02,
                "{status:?} mark is {} wide, not {}",
                rect.width(),
                tilted.x
            );
            assert!(
                (rect.height() / tilted.y - 1.0).abs() < 0.02,
                "{status:?} mark is {} high, not {}",
                rect.height(),
                tilted.y
            );
        }
    }

    #[test]
    fn marks_show_without_titles_down_to_the_cutoff_scale() {
        let world = task_world(&[((0, 0), Status::Blocked)]);
        let mut camera = Camera {
            scale: 20.0,
            ..camera_over(VIEW)
        };
        let shapes = frame(&egui::Context::default(), None, |ui| {
            camera.show(ui, &world, None, None, None);
        });
        let meshes = shapes
            .iter()
            .filter(|shape| matches!(shape, Shape::Mesh(_)))
            .count();
        let titles = shapes
            .iter()
            .filter(|shape| matches!(shape, Shape::Text(text) if text.galley.text() == "Task"))
            .count();
        assert_eq!((meshes, titles), (1, 0), "one mark and no title");
        assert_eq!(status_mark(6.9, Status::Blocked), None);
        assert!(status_mark(7.0, Status::Blocked).is_some());
    }

    #[test]
    fn the_marks_share_one_mesh_under_the_titles() {
        let world = task_world(&[
            ((0, 0), Status::Blocked),
            ((1, 0), Status::Failed),
            ((0, 1), Status::Waiting),
            ((1, -1), Status::Idle),
        ]);
        let ctx = egui::Context::default();
        let mut camera = camera_over(VIEW);
        let shapes = frame(&ctx, None, |ui| {
            camera.show(ui, &world, None, None, None);
        });
        let meshes: Vec<_> = shapes
            .iter()
            .enumerate()
            .filter_map(|(index, shape)| match shape {
                Shape::Mesh(mesh) => Some((index, mesh)),
                _ => None,
            })
            .collect();
        let [(index, mesh)] = meshes[..] else {
            panic!("the marks are in {} meshes, not one", meshes.len());
        };
        assert_eq!(mesh.vertices.len(), 12, "three marks");
        let titles: Vec<_> = shapes
            .iter()
            .enumerate()
            .filter(|(_, shape)| matches!(shape, Shape::Text(text) if text.galley.text() == "Task"))
            .map(|(title, _)| title)
            .collect();
        assert_eq!(titles.len(), 7, "four titles and three shadows");
        assert!(titles.iter().all(|&title| title > index), "{titles:?}");
    }

    #[test]
    fn links_paint_between_the_marks_and_the_titles_and_keep_clear_of_text() {
        let task = |cell, status, linked_from| SceneTask {
            cell,
            title: "Linked task".into(),
            objective: String::new(),
            status,
            detail: None,
            linked_from,
        };
        let world = World::from_territories(vec![SceneTerritory {
            name: "Fixture".into(),
            anchor: (0, 0),
            workspace: "/fixture".into(),
            tasks: vec![
                task((0, 0), Status::Waiting, Vec::new()),
                task((1, 0), Status::Running, vec![(0, 0)]),
                task((0, 2), Status::Idle, vec![(0, 0)]),
            ],
        }])
        .expect("linked world");
        let ctx = egui::Context::default();
        let mut camera = camera_over(VIEW);
        let mut first = None;
        for step in 0..12 {
            let time = RUNNING_PULSE_PERIOD * f64::from(step) / 12.0;
            let shapes = frame(&ctx, None, |ui| {
                camera.show(ui, &world, None, None, Some(time));
            });
            let links: Vec<_> = shapes
                .iter()
                .enumerate()
                .filter(|(_, shape)| match shape {
                    Shape::Circle(dot) => dot.fill == LINK,
                    Shape::Path(head) => head.fill == LINK,
                    _ => false,
                })
                .collect();
            let heads = links
                .iter()
                .filter(|(_, shape)| matches!(shape, Shape::Path(_)))
                .count();
            assert_eq!(heads, 2, "one arrowhead for each link");
            let mesh = shapes
                .iter()
                .position(|shape| matches!(shape, Shape::Mesh(_)))
                .expect("mark mesh");
            let first_text = shapes
                .iter()
                .position(|shape| matches!(shape, Shape::Text(_)))
                .expect("titles");
            assert!(
                links
                    .iter()
                    .all(|&(index, _)| mesh < index && index < first_text),
                "links after mesh {mesh} and before text {first_text}"
            );
            let texts: Vec<Rect> = shapes
                .iter()
                .filter_map(|shape| match shape {
                    Shape::Text(text) => Some(Rect::from_min_size(text.pos, text.galley.size())),
                    _ => None,
                })
                .collect();
            assert_eq!(
                texts.len(),
                5,
                "three titles, a shadow, and the territory name"
            );
            for (_, shape) in &links {
                for &text in &texts {
                    let clear = match shape {
                        Shape::Circle(dot) => !text.intersects(Rect::from_center_size(
                            dot.center,
                            Vec2::splat(2.0 * dot.radius),
                        )),
                        Shape::Path(head) => !head.points.iter().any(|&point| text.contains(point)),
                        _ => true,
                    };
                    assert!(clear, "{shape:?} overlaps the text at {text:?}");
                }
            }
            let links: Vec<_> = links.into_iter().map(|(_, shape)| shape.clone()).collect();
            match &first {
                Some(first) => assert_eq!(first, &links, "the links move at {time}"),
                None => first = Some(links),
            }
        }
    }

    #[test]
    fn reserve_frontier_excludes_edges_against_claims_and_reserves() {
        let anchor = (0, 0);
        let mut world = World {
            projects: Vec::new(),
            tasks: Vec::new(),
            tiles: [(
                anchor,
                Tile {
                    project: 0,
                    task: None,
                },
            )]
            .into(),
            reserves: neighbors(anchor).map(|cell| (cell, 0)).collect(),
            links: Vec::new(),
            scene_links: Vec::new(),
        };
        assert_eq!(
            reserve_frontier(&world, (0, 1)).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        world.reserves.insert((1, 1), 1);
        assert_eq!(reserve_frontier(&world, (0, 1)).collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn zoom_keeps_pointer_on_same_world_position() {
        let mut camera = Camera {
            center: vec2(-12.0, 20.0),
            scale: 40.0,
            fit_on_open: false,
            pan_from: None,
            grid_texture: None,
            marks: None,
            view: None,
        };
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 500.0));
        let cell = (-7, 15);
        let before = camera.center_of(rect, cell);
        camera.zoom(rect, before, 1.3);
        assert!(
            before.distance(camera.center_of(rect, cell)) < 0.01,
            "pointer must stay anchored"
        );
    }

    #[test]
    fn visible_range_and_hit_test_work_at_negative_coordinates() {
        let camera = Camera {
            center: basis((-100, -50)),
            scale: 55.0,
            fit_on_open: false,
            pan_from: None,
            grid_texture: None,
            marks: None,
            view: None,
        };
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 500.0));
        let cell = (-100, -50);
        let top = camera.top(rect, cell, LIFT);
        assert!(
            camera.visible(rect).contains(&cell),
            "center hex must be drawn"
        );
        assert!(
            contains(
                &top,
                camera.center_of(rect, cell) - vec2(0.0, LIFT * camera.scale)
            ),
            "raised top center is selectable"
        );
        assert!(
            !contains(&top, rect.left_top()),
            "outside does not select the hex"
        );
    }
}
