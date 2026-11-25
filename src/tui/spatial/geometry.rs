//! A single camera transform for islands, tasks, nodes, and routes.
use ratatui::layout::Rect;

#[derive(Clone, Debug)]
pub(in crate::tui) struct Camera {
    pub x: f64,
    pub y: f64,
    pub zoom: i32,
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            zoom: 0,
        }
    }
}
impl Camera {
    pub fn scale(&self) -> f64 {
        0.125 * 2_f64.powf(f64::from(self.zoom) / 8.0)
    }
    pub fn point(&self, area: Rect, x: f64, y: f64) -> (i32, i32) {
        (
            (f64::from(area.x + area.width / 2) + (x - self.x) * self.scale()).round() as i32,
            (f64::from(area.y + area.height / 2) + (y - self.y) * self.scale() * 0.5).round()
                as i32,
        )
    }
    pub fn zoom(&mut self, delta: i32) {
        self.zoom = (self.zoom + delta).clamp(-24, 40);
    }
    pub fn pan(&mut self, dx: i32, dy: i32) {
        self.x = (self.x + f64::from(dx) * 3.0 / self.scale()).clamp(-1_000_000.0, 1_000_000.0);
        self.y = (self.y + f64::from(dy) * 6.0 / self.scale()).clamp(-1_000_000.0, 1_000_000.0);
    }
}
#[derive(Clone, Copy, Debug)]
pub(super) struct BoxArea {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl BoxArea {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn inner(&self) -> Self {
        Self {
            x: self.x + 1,
            y: self.y + 1,
            w: (self.w - 2).max(0),
            h: (self.h - 2).max(0),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zoom_does_not_move_the_world_anchor_and_reverse_zoom_restores_it() {
        let area = Rect::new(0, 0, 80, 24);
        let mut camera = Camera {
            x: 103.0,
            y: -16.0,
            zoom: 8,
        };
        let original = camera.point(area, 106.0, -12.0);
        let mut size = 84.0 * camera.scale();
        for _ in 0..24 {
            let before = (camera.x, camera.y);
            camera.zoom(1);
            assert_eq!((camera.x, camera.y), before);
            let next = 84.0 * camera.scale();
            assert!(next >= size && next - size < 20.0);
            size = next;
        }
        for _ in 0..24 {
            camera.zoom(-1);
        }
        assert_eq!(camera.point(area, 106.0, -12.0), original);
    }
}
