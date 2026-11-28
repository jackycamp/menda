//! Multirow rendering for explicitly fictional graphs on no-record demo tasks only.
use super::{geometry::BoxArea, paint::Paint, scene::Tile};
use crate::{
    model::Task,
    tui::{App, style, task_graph::NodeKey},
};
use ratatui::layout::Rect;

pub(super) fn render(
    paint: &mut Paint,
    app: &App,
    task: &Task,
    tile: &Tile,
    bounds: BoxArea,
    map: Rect,
    selected: bool,
) -> Option<NodeKey> {
    let graph = task.demo_graph.as_ref()?;
    let old = paint.clip;
    let inner = bounds.inner();
    paint.clip = BoxArea {
        x: old.x.max(inner.x),
        y: old.y.max(inner.y),
        w: 0,
        h: 0,
    };
    paint.clip.w = (old.x + old.w)
        .min(inner.x + inner.w)
        .saturating_sub(paint.clip.x)
        .max(0);
    paint.clip.h = (old.y + old.h)
        .min(inner.y + inner.h)
        .saturating_sub(paint.clip.y)
        .max(0);
    let camera = &app.spatial.camera;
    let point = |x: f64, y: f64| camera.point(map, tile.x + x, tile.y + y);
    let boxes: Vec<_> = (0..graph.nodes.len())
        .map(|index| {
            let (x, y, w, h) = graph.rectangle(index);
            let (right, bottom) = point(x + w, y + h);
            let (x, y) = point(x, y);
            BoxArea {
                x,
                y,
                w: (right - x).max(3),
                h: (bottom - y).max(3),
            }
        })
        .collect();
    let world_routes = graph.routes();
    let mut paths: Vec<Vec<_>> = world_routes
        .iter()
        .map(|path| path.iter().map(|&(x, y)| point(x, y)).collect())
        .collect();
    for (index, &(from, to)) in graph.edges.iter().enumerate() {
        let path = &mut paths[index];
        let source = boxes[from];
        let target = boxes[to];
        let source_world = graph.rectangle(from);
        let target_world = graph.rectangle(to);
        let route = &world_routes[index];
        let source_port = if route[0].0 == source_world.0 + source_world.2 {
            (source.x + source.w, source.y + source.h / 2)
        } else {
            (source.x + source.w / 2, source.y + source.h)
        };
        let last = path.len() - 1;
        let target_port = if route[last].0 == target_world.0 {
            (target.x - 1, target.y + target.h / 2)
        } else if route[last].1 == target_world.1 {
            (target.x + target.w / 2, target.y - 1)
        } else {
            (target.x + target.w / 2, target.y + target.h)
        };
        let first_vertical = path[0].0 == path[1].0;
        let last_vertical = path[last].0 == path[last - 1].0;
        path[0] = source_port;
        path[last] = target_port;
        if first_vertical {
            path[1].0 = source_port.0;
        } else {
            path[1].1 = source_port.1;
        }
        if last_vertical {
            path[last - 1].0 = target_port.0;
        } else {
            path[last - 1].1 = target_port.1;
        }
    }
    paint.routes(&paths, style::MUTED);
    for (index, _) in graph.edges.iter().enumerate() {
        let path = &paths[index];
        if let (Some(&last), Some(&previous)) =
            (path.last(), path.get(path.len().saturating_sub(2)))
        {
            let symbol = if last.0 > previous.0 {
                ">"
            } else if last.0 < previous.0 {
                "<"
            } else if last.1 > previous.1 {
                "v"
            } else {
                "^"
            };
            let position = last;
            paint.text(position.0, position.1, symbol, style::EMPHASIS, false);
        }
    }
    let cursor = (
        i32::from(map.x + map.width / 2),
        i32::from(map.y + map.height / 2),
    );
    let selection = selected
        .then(|| {
            boxes
                .iter()
                .enumerate()
                .min_by_key(|(_, b)| {
                    (b.x + b.w / 2 - cursor.0).abs() + (b.y + b.h / 2 - cursor.1).abs()
                })
                .map(|(index, _)| NodeKey::Demo(graph.nodes[index].id))
        })
        .flatten();
    for (index, node) in graph.nodes.iter().enumerate() {
        let b = boxes[index];
        if b.x + b.w < paint.clip.x
            || b.x > paint.clip.x + paint.clip.w
            || b.y + b.h < paint.clip.y
            || b.y > paint.clip.y + paint.clip.h
        {
            continue;
        }
        let emphasis = if selection == Some(NodeKey::Demo(node.id)) {
            style::EMPHASIS
        } else {
            style::NORMAL
        };
        let label = super::render::short_line(&node.label, (b.w - 4).max(1) as usize);
        paint.box_at(b, &label, emphasis);
        if b.w >= 12 && b.h >= 4 {
            paint.line(b.x + 2, b.y + 1, node.status, b.w - 4, emphasis);
        }
        if b.w >= 20 && b.h >= 8 {
            paint.line(
                b.x + 2,
                b.y + 2,
                &format!("Fictional: {}", node.session),
                b.w - 4,
                style::MUTED,
            );
            for (row, text) in
                super::render::wrap_excerpt(&node.output, (b.w - 4) as usize, (b.h - 4) as usize)
                    .iter()
                    .enumerate()
            {
                paint.line(b.x + 2, b.y + 3 + row as i32, text, b.w - 4, style::NORMAL);
            }
        } else if b.w >= 8 && b.h == 3 {
            let text = super::render::short_line(node.status, (b.w - 4) as usize);
            paint.line(b.x + 2, b.y + 1, &text, b.w - 4, style::NORMAL);
        }
    }
    paint.clip = old;
    selection
}
