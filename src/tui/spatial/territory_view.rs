//! One ownership-aware edge pass, with honest aggregate silhouettes below cell resolution.
use super::{
    geometry::Camera,
    hex::{self, Cell, Edge},
    paint::Paint,
    raster::{Mode, Stroke, Weight},
    territory::Territories,
};
use ratatui::layout::Rect;
use std::collections::{BTreeSet, HashMap};
use unicode_width::UnicodeWidthStr;
pub(super) fn render(paint: &mut Paint, territories: &Territories, camera: &Camera, map: Rect) {
    let cells = hex::visible(camera, map);
    if hex::readable(camera) {
        let strokes: Vec<_> = borders(territories, &cells)
            .into_iter()
            .map(|(edge, weight)| {
                let (from, to) = edge.points();
                Stroke { from, to, weight }
            })
            .collect();
        paint.strokes(&strokes, camera, map, Mode::Edges);
    } else {
        let mut strokes = Vec::new();

        for project in &territories.projects {
            for &cell in &project.cells {
                let point = cell.center();
                strokes.push(Stroke {
                    from: point,
                    to: point,
                    weight: Weight::Boundary,
                });
            }
            for run in &project.runs {
                strokes.push(Stroke {
                    from: run.start.center(),
                    to: run.end.center(),
                    weight: Weight::Boundary,
                });
            }
        }
        paint.strokes(&strokes, camera, map, Mode::Region);
    }
    for (index, project) in territories.projects.iter().enumerate() {
        if territories.owners(project.seed) != [index] {
            continue;
        }
        let (x, y) = camera.point(map, project.seed.center().0, project.seed.center().1);
        if !paint.available(x, y) {
            continue;
        }
        let owned = |px: i32| {
            let world_x =
                camera.x + f64::from(px - i32::from(map.x + map.width / 2)) / camera.scale();
            let world_y =
                camera.y + f64::from(y - i32::from(map.y + map.height / 2)) * 2.0 / camera.scale();
            paint.available(px, y) && territories.owners(Cell::at(world_x, world_y)) == [index]
        };
        let mut left = x;
        let mut right = x;
        while owned(left - 1) {
            left -= 1;
        }
        while owned(right + 1) {
            right += 1;
        }
        let width = (right - left - 1).max(0);
        let code = format!("P{}", index + 1);
        let label = if project.name.width() as i32 <= width {
            project.name.as_str()
        } else if code.width() as i32 <= width {
            code.as_str()
        } else {
            continue;
        };
        let start = (x - label.width() as i32 / 2).clamp(left + 1, right - label.width() as i32);
        paint.line(start, y, label, width, crate::tui::style::EMPHASIS);
    }
}
pub(super) fn conflict(territories: &Territories, camera: &Camera) -> Option<String> {
    let owners = territories.owners(Cell::at(camera.x, camera.y));
    (owners.len() > 1).then(|| {
        owners
            .iter()
            .map(|&i| territories.projects[i].name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    })
}

pub(super) fn markers(paint: &mut Paint, territories: &Territories, camera: &Camera, map: Rect) {
    let mut cells: BTreeSet<_> = hex::visible(camera, map).into_iter().collect();
    if cells.is_empty() {
        for project in &territories.projects {
            cells.extend(&project.cells);
        }
    }
    cells.insert(Cell::at(camera.x, camera.y));
    for cell in cells {
        if territories.owners(cell).len() < 2 {
            continue;
        }
        let (x, y) = cell.center();
        for (dx, dy) in [
            (0.0, 0.0),
            (0.0, 110.0),
            (0.0, -110.0),
            (128.0, 0.0),
            (-128.0, 0.0),
        ] {
            let (x, y) = camera.point(map, x + dx, y + dy);
            if paint.conflict_marker(x, y) {
                break;
            }
        }
    }
}

pub(super) fn borders(territories: &Territories, cells: &[Cell]) -> Vec<(Edge, Weight)> {
    let edges: BTreeSet<_> = cells
        .iter()
        .flat_map(|&cell| (0..6).map(move |side| Edge::new(cell, cell.neighbor(side))))
        .collect();
    let mut owners = HashMap::new();
    let mut output = Vec::new();
    for edge in edges {
        let a = owners
            .entry(edge.a)
            .or_insert_with(|| territories.owners(edge.a))
            .clone();
        let b = owners
            .entry(edge.b)
            .or_insert_with(|| territories.owners(edge.b))
            .clone();
        if a.len() == 1 && a == b {
            continue;
        }
        output.push((
            edge,
            if a.is_empty() && b.is_empty() {
                Weight::Guide
            } else {
                Weight::Boundary
            },
        ));
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::{source::TaskCache, spatial::scene::Scene};
    #[test]
    fn same_owner_internal_side_disappears_and_boundary_is_generated_once() {
        let source = TaskCache::demo();
        let mut territory = Territories::new(&Scene::new(&source));
        let a = territory.projects[0].seed;
        let b = a.neighbor(0);
        territory.projects[0].cells.insert(b);
        territory.projects[0].bounds.include(b.bounds());
        let sides = borders(&territory, &[a, b]);
        assert!(
            !sides.iter().any(|(edge, _)| *edge == Edge::new(a, b)),
            "claimed neighbors form one union"
        );
        let boundary = Edge::new(b, b.neighbor(0));
        assert_eq!(
            sides.iter().filter(|(edge, _)| *edge == boundary).count(),
            1
        );
        assert!(sides.contains(&(boundary, Weight::Boundary)));
        assert_eq!(
            sides
                .iter()
                .map(|&(edge, _)| edge)
                .collect::<BTreeSet<_>>()
                .len(),
            sides.len()
        );
    }
}
