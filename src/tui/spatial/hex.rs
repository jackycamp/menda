//! Stable world-space hexagons shared by the empty field and populated projects.
use super::geometry::Camera;
use ratatui::layout::Rect;

const ROOT_THREE: f64 = 1.732_050_807_568_877_2;
pub(super) const BASE_RADIUS: f64 = 256.0;

#[derive(Clone, Copy, Debug)]
pub(super) struct Hex {
    pub x: f64,
    pub y: f64,
    pub radius: f64,
}
impl Hex {
    pub fn half_height(self) -> f64 {
        self.radius * ROOT_THREE / 2.0
    }
    pub fn row(self, y: f64) -> Option<(f64, f64)> {
        let dy = (y - self.y).abs();
        if dy > self.half_height() + 1e-8 {
            return None;
        }
        let width = self.radius - dy / ROOT_THREE;
        Some((self.x - width, self.x + width))
    }
    pub fn screen_row(self, camera: &Camera, area: Rect, row: i32) -> (i32, i32, f64) {
        let center_y = f64::from(area.y + area.height / 2);
        let world_y = (camera.y + (f64::from(row) - center_y) * 2.0 / camera.scale())
            .clamp(self.y - self.half_height(), self.y + self.half_height());
        let (left, right) = self.row(world_y).expect("clamped polygon row");
        let (left, _) = camera.point(area, left, world_y);
        let (right, _) = camera.point(area, right, world_y);
        (left, right, world_y)
    }
    pub fn contains(self, x: f64, y: f64) -> bool {
        self.row(y)
            .is_some_and(|(left, right)| x >= left - 1e-8 && x <= right + 1e-8)
    }
    pub fn enclosing(center: (f64, f64), bounds: (f64, f64, f64, f64)) -> Self {
        let (x, y) = center;
        let (left, top, right, bottom) = bounds;
        let dx = (left - x).abs().max((right - x).abs());
        let dy = (top - y).abs().max((bottom - y).abs());
        let radius = (dx + dy / ROOT_THREE).max(2.0 * dy / ROOT_THREE).max(192.0);
        Self {
            x,
            y,
            radius: (radius / 64.0).ceil() * 64.0,
        }
    }
}

/// Coarsen only guides at a distant overview; the field origin and saved entities never change.
pub(super) fn visible(camera: &Camera, area: Rect) -> Vec<Hex> {
    let scale = camera.scale();
    let mut radius = BASE_RADIUS;
    while radius * scale < 6.0 {
        radius *= 2.0;
    }
    let height = radius * ROOT_THREE;
    let half_width = f64::from(area.width) / scale / 2.0;
    let half_height = f64::from(area.height) / scale;
    let left = camera.x - half_width;
    let right = camera.x + half_width;
    let top = camera.y - half_height;
    let bottom = camera.y + half_height;
    let first = ((left - radius) / (1.5 * radius)).floor() as i32;
    let last = ((right + radius) / (1.5 * radius)).ceil() as i32;
    let mut output = Vec::new();
    for column in first..=last {
        let offset = f64::from(column) / 2.0;
        let first = ((top - height / 2.0) / height - offset).floor() as i32;
        let last = ((bottom + height / 2.0) / height - offset).ceil() as i32;
        for row in first..=last {
            output.push(Hex {
                x: 1.5 * radius * f64::from(column),
                y: height * (f64::from(row) + offset),
                radius,
            });
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neighbours_share_vertices_and_edges_on_one_fixed_grid() {
        let a = Hex {
            x: 0.0,
            y: 0.0,
            radius: BASE_RADIUS,
        };
        let b = Hex {
            x: 1.5 * BASE_RADIUS,
            y: a.half_height(),
            radius: BASE_RADIUS,
        };
        let top = b.row(0.0).expect("neighbour top");
        assert!((top.0 - a.radius).abs() < 1e-8);
        for fraction in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let y = a.half_height() * fraction;
            assert!(
                (a.row(y).expect("a").1 - b.row(y).expect("b").0).abs() < 1e-8,
                "shared shoulder at {fraction}"
            );
        }
    }
    #[test]
    fn enclosure_contains_complete_rectangles_and_keeps_its_center() {
        for (left, top, right, bottom) in [
            (-58.0, -40.0, 278.0, 120.0),
            (-1_000_058.0, -1_000_040.0, 1_000_058.0, 1_000_040.0),
        ] {
            let hex = Hex::enclosing((110.0, 40.0), (left, top, right, bottom));
            for (x, y) in [(left, top), (left, bottom), (right, top), (right, bottom)] {
                assert!(hex.contains(x, y), "full padded corner {x},{y}");
            }
            assert_eq!((hex.x, hex.y), (110.0, 40.0));
            let upper = hex.row(hex.y - hex.half_height()).expect("top span");
            let lower = hex.row(hex.y + hex.half_height()).expect("bottom span");
            assert!((upper.0 - lower.0).abs() < 1e-8 && (upper.1 - lower.1).abs() < 1e-8);
        }
    }
    #[test]
    fn visible_guides_are_bounded_independent_of_coordinate_distance() {
        for zoom in [-64, -24, 0, 40] {
            for center in [-2_000_000.0, 0.0, 2_000_000.0] {
                let camera = Camera {
                    x: center,
                    y: center,
                    zoom,
                };
                let cells = visible(&camera, Rect::new(0, 0, 140, 40));
                assert!(
                    !cells.is_empty() && cells.len() < 400,
                    "only visible density at zoom {zoom}"
                );
                assert!(
                    cells.iter().any(|hex| hex.contains(center, center)),
                    "field covers the camera"
                );
            }
        }
    }
}
