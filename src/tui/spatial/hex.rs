//! One fixed axial lattice, stable cell identities, and canonical shared edges.
use super::geometry::Camera;
use ratatui::layout::Rect;
pub(super) const BASE_RADIUS: f64 = 512.0;
pub(in crate::tui) const HEX_VERTICES: [(i32, i32); 6] =
    [(2, 0), (1, 1), (-1, 1), (-2, 0), (-1, -1), (1, -1)];
const ROOT_THREE: f64 = 1.732_050_807_568_877_2;
pub(in crate::tui) const HEX_DIRECTIONS: [(i32, i32); 6] =
    [(1, 0), (0, 1), (-1, 1), (-1, 0), (0, -1), (1, -1)];
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Bounds {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}
impl Bounds {
    pub fn include(&mut self, other: Self) {
        self.left = self.left.min(other.left);
        self.top = self.top.min(other.top);
        self.right = self.right.max(other.right);
        self.bottom = self.bottom.max(other.bottom);
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct Cell {
    pub q: i32,
    pub r: i32,
}
impl Cell {
    pub fn at(x: f64, y: f64) -> Self {
        let q = x / (1.5 * BASE_RADIUS);
        let r = y / (ROOT_THREE * BASE_RADIUS) - q / 2.0;
        let s = -q - r;
        let (mut rq, mut rr, rs) = (q.round(), r.round(), s.round());
        if (rq - q).abs() > (rr - r).abs() && (rq - q).abs() > (rs - s).abs() {
            rq = -rr - rs;
        } else if (rr - r).abs() > (rs - s).abs() {
            rr = -rq - rs;
        }
        Self {
            q: rq as i32,
            r: rr as i32,
        }
    }
    pub fn center(self) -> (f64, f64) {
        (
            1.5 * BASE_RADIUS * f64::from(self.q),
            ROOT_THREE * BASE_RADIUS * (f64::from(self.r) + f64::from(self.q) / 2.0),
        )
    }
    pub fn neighbor(self, side: usize) -> Self {
        let (q, r) = HEX_DIRECTIONS[side];
        Self {
            q: self.q + q,
            r: self.r + r,
        }
    }
    pub fn vertices(self) -> [(f64, f64); 6] {
        let h = ROOT_THREE * BASE_RADIUS / 2.0;
        HEX_VERTICES.map(|(x, y)| {
            (
                f64::from(3 * self.q + x) * BASE_RADIUS / 2.0,
                f64::from(2 * self.r + self.q + y) * h,
            )
        })
    }
    pub fn bounds(self) -> Bounds {
        let (x, y) = self.center();
        let h = ROOT_THREE * BASE_RADIUS / 2.0;
        Bounds {
            left: x - BASE_RADIUS,
            top: y - h,
            right: x + BASE_RADIUS,
            bottom: y + h,
        }
    }
    /// Separating axes include both sloping normals; edge crossings count as intersections.
    pub fn intersects(self, b: Bounds) -> bool {
        let (x, y) = self.center();
        let dx = (b.left + b.right) / 2.0 - x;
        let dy = (b.top + b.bottom) / 2.0 - y;
        let hw = (b.right - b.left) / 2.0;
        let hh = (b.bottom - b.top) / 2.0;
        dx.abs() <= BASE_RADIUS + hw + 1e-8
            && dy.abs() <= ROOT_THREE * BASE_RADIUS / 2.0 + hh + 1e-8
            && (ROOT_THREE * dx + dy).abs()
                <= ROOT_THREE * BASE_RADIUS + ROOT_THREE * hw + hh + 1e-8
            && (ROOT_THREE * dx - dy).abs()
                <= ROOT_THREE * BASE_RADIUS + ROOT_THREE * hw + hh + 1e-8
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct Edge {
    pub a: Cell,
    pub b: Cell,
}
impl Edge {
    pub fn new(a: Cell, b: Cell) -> Self {
        if a < b {
            Self { a, b }
        } else {
            Self { a: b, b: a }
        }
    }
    pub fn points(self) -> ((f64, f64), (f64, f64)) {
        let side = (0..6)
            .find(|&side| self.a.neighbor(side) == self.b)
            .expect("adjacent cells");
        let v = self.a.vertices();
        (v[side], v[(side + 1) % 6])
    }
}
pub(super) fn intersecting(bounds: Bounds) -> Vec<Cell> {
    let height = ROOT_THREE * BASE_RADIUS;
    let mut cells = Vec::new();
    let first = ((bounds.left - BASE_RADIUS) / (1.5 * BASE_RADIUS)).floor() as i32;
    let last = ((bounds.right + BASE_RADIUS) / (1.5 * BASE_RADIUS)).ceil() as i32;
    for q in first..=last {
        let offset = f64::from(q) / 2.0;
        let first = ((bounds.top - height / 2.0) / height - offset).floor() as i32;
        let last = ((bounds.bottom + height / 2.0) / height - offset).ceil() as i32;
        for r in first..=last {
            let cell = Cell { q, r };
            if cell.intersects(bounds) {
                cells.push(cell);
            }
        }
    }
    cells
}
pub(super) fn readable(camera: &Camera) -> bool {
    BASE_RADIUS * camera.scale() >= 4.0
}
pub(super) fn visible(camera: &Camera, area: Rect) -> Vec<Cell> {
    if !readable(camera) {
        return vec![];
    }
    let half_width = f64::from(area.width) / camera.scale() / 2.0;
    let half_height = f64::from(area.height) / camera.scale();
    intersecting(Bounds {
        left: camera.x - half_width - BASE_RADIUS,
        top: camera.y - half_height - BASE_RADIUS,
        right: camera.x + half_width + BASE_RADIUS,
        bottom: camera.y + half_height + BASE_RADIUS,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_neighbors_share_exact_vertex_coordinates_and_edge_identity() {
        let cell = Cell { q: -13, r: 27 };
        for side in 0..6 {
            let neighbor = cell.neighbor(side);
            let edge = Edge::new(cell, neighbor);
            assert_eq!(edge, Edge::new(neighbor, cell));
            let points = edge.points();
            assert!(cell.vertices().contains(&points.0) && cell.vertices().contains(&points.1));
            assert!(
                neighbor.vertices().contains(&points.0) && neighbor.vertices().contains(&points.1)
            );
        }
        let cells: Vec<_> = std::iter::once(cell)
            .chain((0..6).map(|side| cell.neighbor(side)))
            .collect();
        let edges: std::collections::BTreeSet<_> = cells
            .iter()
            .flat_map(|&c| (0..6).map(move |side| Edge::new(c, c.neighbor(side))))
            .collect();
        assert_eq!(edges.len(), 30, "shared sides have one canonical key");
    }
    #[test]
    fn polygon_intersection_detects_edge_crossings_missed_by_center_and_corners() {
        let cell = Cell { q: 0, r: 0 };
        let ratio = BASE_RADIUS / 256.0;
        let bounds = Bounds {
            left: -600.0 * ratio,
            top: 190.0 * ratio,
            right: 300.0 * ratio,
            bottom: 210.0 * ratio,
        };
        assert!(cell.intersects(bounds));
        for (x, y) in [
            (-600.0, 190.0),
            (-600.0, 210.0),
            (300.0, 190.0),
            (300.0, 210.0),
            (-150.0, 200.0),
        ] {
            assert!(
                !cell.intersects(Bounds {
                    left: x * ratio,
                    top: y * ratio,
                    right: x * ratio,
                    bottom: y * ratio
                }),
                "sample {x},{y} is outside"
            );
        }
        assert!(intersecting(bounds).contains(&cell));
    }
    #[test]
    fn zoom_never_changes_the_lattice_or_enumerates_unresolved_empty_world() {
        let cell = Cell { q: 3210, r: -4012 };
        let center = cell.center();
        assert_eq!(Cell::at(center.0, center.1), cell);
        for zoom in [-64, -24, 0, 40] {
            let camera = Camera {
                x: center.0,
                y: center.1,
                zoom,
            };
            let cells = visible(&camera, Rect::new(0, 0, 234, 66));
            if readable(&camera) {
                assert!(cells.contains(&cell) && cells.len() < 2000);
            } else {
                assert!(cells.is_empty());
            }
            assert_eq!(Cell::at(center.0, center.1), cell);
        }
    }
}
