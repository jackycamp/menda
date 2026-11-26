//! Explicit fictional work graphs; these never become execution or attempt records.
pub(crate) const NODE_WIDTH: f64 = 48.0;
pub(crate) const NODE_HEIGHT: f64 = 32.0;
pub(crate) const COLUMN: f64 = 64.0;
pub(crate) const ROW: f64 = 56.0;
pub(crate) const PADDING: f64 = 16.0;
#[derive(Debug)]
pub(crate) struct Node {
    pub id: u32,
    pub label: String,
    pub status: &'static str,
    pub session: String,
    pub output: String,
    pub column: usize,
    pub row: usize,
}
#[derive(Debug)]
pub(crate) struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<(usize, usize)>,
}
impl Graph {
    pub fn footprint(&self) -> (f64, f64) {
        let rows = self.nodes.len().div_ceil(4);
        (
            3.0 * COLUMN + NODE_WIDTH + 2.0 * PADDING,
            (rows - 1) as f64 * ROW + NODE_HEIGHT + 2.0 * PADDING,
        )
    }
    pub fn rectangle(&self, index: usize) -> (f64, f64, f64, f64) {
        let size = self.footprint();
        let node = &self.nodes[index];
        (
            -size.0 / 2.0 + PADDING + node.column as f64 * COLUMN,
            -size.1 / 2.0 + PADDING + node.row as f64 * ROW,
            NODE_WIDTH,
            NODE_HEIGHT,
        )
    }
    pub fn routes(&self) -> Vec<Vec<(f64, f64)>> {
        self.edges
            .iter()
            .enumerate()
            .map(|(index, &(from, to))| {
                let (x, y, w, h) = self.rectangle(from);
                let (tx, ty, tw, th) = self.rectangle(to);
                if from + 1 == to && self.nodes[from].row == self.nodes[to].row {
                    vec![(x + w, y + h / 2.0), (tx, ty + th / 2.0)]
                } else if self.nodes[from].row < self.nodes[to].row {
                    let lane = y + h + 8.0;
                    vec![
                        (x + w / 2.0, y + h),
                        (x + w / 2.0, lane),
                        (tx + tw / 2.0, lane),
                        (tx + tw / 2.0, ty),
                    ]
                } else if self.nodes[from].row == self.nodes[to].row && from != to {
                    let lane = y + h + 8.0 + (index % 3) as f64 * 2.0;
                    vec![
                        (x + w / 2.0, y + h),
                        (x + w / 2.0, lane),
                        (tx + tw / 2.0, lane),
                        (tx + tw / 2.0, ty + th),
                    ]
                } else {
                    let lane = -self.footprint().0 / 2.0 + 6.0;
                    vec![
                        (x + w / 2.0, y + h),
                        (x + w / 2.0, y + h + 10.0),
                        (lane, y + h + 10.0),
                        (lane, ty - 8.0),
                        (tx + tw / 2.0, ty - 8.0),
                        (tx + tw / 2.0, ty),
                    ]
                }
            })
            .collect()
    }
}
