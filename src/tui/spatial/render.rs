//! A clipped map viewport and a separate minimap; every workflow comes from saved visits.
use super::super::App;
use super::{
    geometry::BoxArea,
    paint::{Interior, Paint},
    scene::{self, Scene},
};
use crate::core::{
    execution::Execution,
    layout::{Placement, Target},
    provider::ResultContract,
    workflow::Step,
};
use crate::model::Task;
use ratatui::{Frame, layout::Rect, style::Style, widgets::Paragraph};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const DIM: Style = super::super::style::MUTED;
const ACTIVE: Style = super::super::style::NORMAL;
const ATTENTION: Style = super::super::style::EMPHASIS;
const SELECTED: Style = super::super::style::EMPHASIS;

pub(super) fn latest_execution<'a>(
    app: &'a App,
    task: &'a Task,
    step: Option<Step>,
) -> Option<&'a Execution> {
    let record = task.record.as_ref()?;
    let matches = |execution: &&Execution| match &execution.contract {
        ResultContract::Codex(contract) => Some(contract.step) == step,
        ResultContract::Fixture => step.is_none(),
    };
    record
        .execution
        .iter()
        .chain(
            app.executions
                .get(&record.id)
                .into_iter()
                .flat_map(|v| v.iter())
                .rev(),
        )
        .find(matches)
}
pub(in crate::tui) fn node_text(
    app: &App,
    task: &Task,
    key: Option<super::super::task_graph::NodeKey>,
) -> (String, String, String) {
    if task.record.is_none()
        && let Some(super::super::task_graph::NodeKey::Demo(id)) = key
        && let Some(node) = task
            .demo_graph
            .as_ref()
            .and_then(|graph| graph.nodes.iter().find(|node| node.id == id))
    {
        return (
            format!("Fictional session: {}", node.session),
            "Fictional output".into(),
            node.output.clone(),
        );
    }
    let step = key.and_then(super::super::task_graph::NodeKey::step);
    if let Some(execution) = latest_execution(app, task, step) {
        let session = app
            .spatial
            .previews
            .get(&execution.id)
            .and_then(|p| p.session_id.as_deref())
            .or_else(|| {
                execution
                    .native_result
                    .as_ref()
                    .map(|r| r.session_id.as_str())
            });
        let session = session
            .map(|id| format!("Session: {id}"))
            .unwrap_or_else(|| "Session: not yet available".into());
        if let Some(preview) = app.spatial.previews.get(&execution.id) {
            return (session, preview.source.label().into(), preview.text.clone());
        }
        if let Some(result) = &execution.native_result {
            return (
                session,
                "Last result".into(),
                crate::core::preview::summary(&result.outcome),
            );
        }
        return (
            session,
            "Output unavailable".into(),
            "No retained assistant message loaded yet.".into(),
        );
    }
    if let Some(record) = &task.record {
        if let Some(attempt) = app
            .histories
            .get(&record.id)
            .into_iter()
            .flat_map(|v| v.iter())
            .rev()
            .find(|a| Some(a.step) == step)
        {
            let text = match &attempt.result {
                Some(crate::core::models::AttemptResult::Completed { outcome }) => {
                    crate::core::preview::summary(outcome)
                }
                Some(crate::core::models::AttemptResult::Invalid { reason }) => reason.clone(),
                Some(crate::core::models::AttemptResult::Interrupted) => {
                    "Simulation interrupted.".into()
                }
                None => "Simulated work is running; no provider process exists.".into(),
            };
            return (
                format!("Simulated session: {}", attempt.session_id),
                "Simulation result".into(),
                text,
            );
        }
        return (
            "Session: unavailable".into(),
            "No output".into(),
            "This task has no recorded agent output.".into(),
        );
    }
    (
        "Demo fixture; no session".into(),
        "Illustrative activity".into(),
        task.activity.into(),
    )
}

pub(in crate::tui) fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    if area.width < 60 || area.height < 16 {
        frame.render_widget(Paragraph::new("Surveyor\nResize to at least 60 columns and 22 rows.\nTab: next task | Enter: details | n: new Todo\nq: quit"),area);
        return;
    }
    let map = area;
    let mut scene = Scene::new(&app.source);
    if app.live.is_none() {
        let known: std::collections::HashSet<_> = app
            .source
            .placements
            .iter()
            .map(|p| (p.target.kind(), p.target.id()))
            .collect();
        let parents: std::collections::HashMap<_, _> =
            scene.islands.iter().map(|p| (p.id.as_str(), p)).collect();
        let mut missing = Vec::new();
        for island in &scene.islands {
            if !known.contains(&("project", island.id.as_str())) {
                missing.push(Placement {
                    target: Target::Project {
                        id: island.id.clone(),
                    },
                    x: island.x as i32,
                    y: island.y as i32,
                    revision: 1,
                });
            }
        }
        for tile in &scene.tiles {
            if !known.contains(&("task", tile.key.as_str()))
                && let Some(parent) = parents.get(tile.project.as_str())
            {
                missing.push(Placement {
                    target: Target::Task {
                        id: tile.key.clone(),
                    },
                    x: (tile.x - parent.x) as i32,
                    y: (tile.y - parent.y) as i32,
                    revision: 1,
                });
            }
        }
        app.source.placements.extend(missing);
    }
    if !app.spatial.initialized && !scene.tiles.is_empty() {
        let min_x = scene
            .islands
            .iter()
            .map(|p| p.x + p.left)
            .fold(f64::INFINITY, f64::min);
        let max_x = scene
            .islands
            .iter()
            .map(|p| p.x + p.left + p.width)
            .fold(f64::NEG_INFINITY, f64::max);
        let min_y = scene
            .islands
            .iter()
            .map(|p| p.y + p.top)
            .fold(f64::INFINITY, f64::min);
        let max_y = scene
            .islands
            .iter()
            .map(|p| p.y + p.top + p.height)
            .fold(f64::NEG_INFINITY, f64::max);
        let fit_area = if app.large_demo {
            Rect::new(map.x + 27, map.y, map.width.saturating_sub(27), map.height)
        } else {
            map
        };
        let fit = ((f64::from(fit_area.width) - 6.0) / (max_x - min_x))
            .min((f64::from(fit_area.height) - 6.0) * 2.0 / (max_y - min_y))
            .min(0.18);
        app.spatial.camera.zoom = (8.0 * (fit / 0.125).log2()).floor().clamp(-64.0, 40.0) as i32;
        let scale = app.spatial.camera.scale();
        app.spatial.camera.x = (min_x + max_x) / 2.0
            - f64::from(fit_area.x + fit_area.width / 2 - map.x - map.width / 2) / scale;
        app.spatial.camera.y = (min_y + max_y) / 2.0;
        let first = &scene.tiles[0];
        if app.spatial.selection.is_none() {
            app.spatial.selection = Some(first.key.clone());
        }
        app.spatial.last_focus = app.spatial.selection.clone();
        app.spatial.initialized = true;
    }
    if let Some(grab) = &app.spatial.grab {
        scene.placement(&grab.preview);
    }
    let mut paint = Paint::new(map);
    let scale = app.spatial.camera.scale();
    paint.line(
        i32::from(map.x) + 1,
        i32::from(map.y),
        &format!(
            "Surveyor  {}x  ({:.0},{:.0})",
            if scale < 0.01 {
                format!("{scale:.4}")
            } else {
                format!("{scale:.2}")
            },
            app.spatial.camera.x,
            app.spatial.camera.y
        ),
        i32::from(map.width) - 2,
        DIM,
    );
    paint.clip.y += 2;
    paint.clip.h -= 2;
    for hex in super::hex::visible(&app.spatial.camera, map) {
        paint.hex(hex, &app.spatial.camera, map, Interior::Preserve, DIM);
    }
    for (index, island) in scene.islands.iter().enumerate() {
        paint.hex(
            island.hex,
            &app.spatial.camera,
            map,
            Interior::Clear,
            ATTENTION,
        );
        let label_y = if island.hex.radius * scale < 12.0 {
            island.hex.y
        } else {
            island.hex.y - island.hex.half_height() * 0.72
        };
        let (_, y) = app.spatial.camera.point(map, island.hex.x, label_y);
        let (left, right, _) = island.hex.screen_row(&app.spatial.camera, map, y);
        let (previous_left, previous_right, _) =
            island.hex.screen_row(&app.spatial.camera, map, y - 1);
        // A sloping stroke bridges two raster rows. Leave a blank cell inside both edges.
        let start = left.max(previous_left) + 2;
        let end = right.min(previous_right) - 2;
        let width = (end - start + 1).max(0);
        let label = if width >= island.name.width() as i32 {
            island.name.clone()
        } else {
            format!("P{}", index + 1)
        };
        if width >= label.width() as i32 {
            paint.line(start, y, &label, width, ATTENTION);
        }
    }
    let mut under_cursor = false;
    let mut selected_step = None;
    if scale >= 0.22 {
        for tile in &scene.tiles {
            let task = &app.source.tasks[tile.index];
            let (cx, cy) = app.spatial.camera.point(map, tile.x, tile.y);
            let bounds = BoxArea {
                x: cx - (tile.width * scale).round() as i32 / 2,
                y: cy - (tile.height * scale * 0.5).round() as i32 / 2,
                w: (tile.width * scale).round().max(18.0) as i32,
                h: (tile.height * scale * 0.5).round().max(5.0) as i32,
            };
            if bounds.x + bounds.w < paint.clip.x
                || bounds.x > paint.clip.x + paint.clip.w
                || bounds.y + bounds.h < paint.clip.y
                || bounds.y > paint.clip.y + paint.clip.h
            {
                continue;
            }
            let selected = app.spatial.selection.as_deref() == Some(tile.key.as_str());
            let style = if selected {
                SELECTED
            } else {
                super::super::view::status_style(task.status)
            };
            paint.box_at(bounds, &task.draft.title, style);
            let graph = scene::task_graph(app, task);
            if bounds.w < 34 || bounds.h < 9 {
                paint.line(
                    bounds.x + 2,
                    bounds.y + 1,
                    task.status.label(),
                    bounds.w - 4,
                    style,
                );
            } else {
                let step = if task.record.is_none() && task.demo_graph.is_some() {
                    super::demo_graph::render(
                        &mut paint,
                        app,
                        task,
                        tile,
                        bounds,
                        map,
                        selected && matches!(app.screen, super::super::Screen::Map),
                    )
                } else {
                    graph_in_tile(
                        &mut paint,
                        app,
                        task,
                        &graph,
                        bounds,
                        map,
                        selected && matches!(app.screen, super::super::Screen::Map),
                    )
                };
                if selected {
                    selected_step = step;
                }
            }
            let (mx, my) = (
                i32::from(map.x + map.width / 2),
                i32::from(map.y + map.height / 2),
            );
            under_cursor |= bounds.contains(mx, my);
        }
    }
    if selected_step.is_some() {
        app.graph_node = selected_step;
    }
    paint.crosshair(
        i32::from(map.x + map.width / 2),
        i32::from(map.y + map.height / 2),
        under_cursor,
        SELECTED,
    );
    frame.buffer_mut().merge(&paint.buffer);
    minimap_render(frame, area, app, &scene);
}

fn graph_in_tile(
    paint: &mut Paint,
    app: &App,
    task: &Task,
    graph: &super::super::task_graph::Graph,
    b: BoxArea,
    map: Rect,
    selected: bool,
) -> Option<super::super::task_graph::NodeKey> {
    let count = graph.nodes.len() as i32;
    if count == 0 {
        return None;
    }
    let old = paint.clip;
    let inner = b.inner();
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
    let width = ((b.w - 6 - (count - 1) * 2) / count).max(5);
    let height = (b.h / 3).clamp(3, 9);
    let detailed = width >= 18 && height >= 8;
    let center = b.x + b.w / 2;
    let top = b.y + b.h / 2 - height / 2 - if height == 3 { 1 } else { 0 };
    let start = center - (count * width + (count - 1) * 2) / 2;
    let boxes: Vec<_> = (0..count)
        .map(|i| BoxArea {
            x: start + i * (width + 2),
            y: top,
            w: width,
            h: height,
        })
        .collect();
    let mut paths = Vec::new();
    let mut arrows = Vec::new();
    for (index, &(from, to)) in graph.edges.iter().enumerate() {
        let a = boxes[from];
        let z = boxes[to];
        if to == from + 1 {
            paths.push(vec![(a.x + a.w, a.y + a.h / 2), (z.x - 1, z.y + z.h / 2)]);
            arrows.push((z.x - 1, z.y + z.h / 2, ">"));
        } else {
            let lane = (top + height + 1 + index as i32 % 3).min(b.y + b.h - 2);
            if from == to {
                let side = a.x + a.w + 1;
                paths.push(vec![
                    (a.x + a.w, a.y + 1),
                    (side, a.y + 1),
                    (side, lane),
                    (a.x + a.w / 2, lane),
                    (a.x + a.w / 2, a.y + a.h),
                ]);
            } else {
                paths.push(vec![
                    (a.x + a.w / 2, a.y + a.h),
                    (a.x + a.w / 2, lane),
                    (z.x + z.w / 2, lane),
                    (z.x + z.w / 2, z.y + z.h),
                ]);
            }
            arrows.push((z.x + z.w / 2, z.y + z.h, "^"));
        }
    }
    paint.routes(&paths, DIM);
    for (x, y, arrow) in arrows {
        paint.text(x, y, arrow, ACTIVE, false);
    }
    let cursor = (
        i32::from(map.x + map.width / 2),
        i32::from(map.y + map.height / 2),
    );
    let selected_step = if selected && detailed {
        boxes
            .iter()
            .enumerate()
            .min_by_key(|(_, node)| {
                (node.x + node.w / 2 - cursor.0).abs() + (node.y + node.h / 2 - cursor.1).abs()
            })
            .map(|(index, _)| graph.nodes[index].key)
    } else {
        None
    };
    for (index, node) in graph.nodes.iter().enumerate() {
        let rect = boxes[index];
        let style = if matches!(
            node.status,
            "Blocked" | "Changes requested" | "Needs review"
        ) {
            ATTENTION
        } else {
            ACTIVE
        };
        let label = if width < node.label.len() as i32 + 4 {
            node.label
                .chars()
                .take((width - 4).max(1) as usize)
                .collect::<String>()
        } else {
            node.label.clone()
        };
        paint.box_at(rect, &label, style);
        paint.line(rect.x + 2, rect.y + 1, node.status, rect.w - 4, style);
        if detailed {
            let (session, source, text) = node_text(app, task, Some(node.key));
            paint.line(rect.x + 2, rect.y + 2, &session, rect.w - 4, DIM);
            paint.line(
                rect.x + 2,
                rect.y + 3,
                &format!("{source}:"),
                rect.w - 4,
                DIM,
            );
            for (row, text) in wrap_excerpt(&text, (rect.w - 4) as usize, (rect.h - 5) as usize)
                .into_iter()
                .enumerate()
            {
                paint.line(
                    rect.x + 2,
                    rect.y + 4 + row as i32,
                    &text,
                    rect.w - 4,
                    Style::default(),
                );
            }
        }
    }
    // No synthetic stages or edges are introduced for an unstarted task.
    paint.clip = old;
    selected_step
}

fn minimap_area(area: Rect) -> Rect {
    let width = area.width.saturating_sub(2).min(24);
    let height = area.height.saturating_sub(2).min(8);
    Rect::new(area.x + 1, area.bottom() - height - 1, width, height)
}
fn minimap_render(frame: &mut Frame, area: Rect, app: &App, scene: &Scene) {
    let area = minimap_area(area);
    let mut paint = Paint::new(area);
    let mini = BoxArea {
        x: i32::from(area.x),
        y: i32::from(area.y),
        w: i32::from(area.width),
        h: i32::from(area.height),
    };
    // The overlay owns every covered cell, including spaces beneath routes and labels.
    paint.box_at(mini, "MINIMAP", DIM);
    if !scene.islands.is_empty() {
        let min_x = scene
            .islands
            .iter()
            .map(|p| p.x + p.left)
            .fold(f64::INFINITY, f64::min);
        let max_x = scene
            .islands
            .iter()
            .map(|p| p.x + p.left + p.width)
            .fold(f64::NEG_INFINITY, f64::max);
        let min_y = scene
            .islands
            .iter()
            .map(|p| p.y + p.top)
            .fold(f64::INFINITY, f64::min);
        let max_y = scene
            .islands
            .iter()
            .map(|p| p.y + p.top + p.height)
            .fold(f64::NEG_INFINITY, f64::max);
        // The scene defines a stable extent. An off-map camera is marked at its nearest edge.
        let point = |wx: f64, wy: f64| {
            (
                mini.x
                    + 1
                    + (((wx - min_x) / (max_x - min_x)).clamp(0.0, 1.0) * f64::from(mini.w - 3))
                        .round() as i32,
                mini.y
                    + 1
                    + (((wy - min_y) / (max_y - min_y)).clamp(0.0, 1.0) * f64::from(mini.h - 3))
                        .round() as i32,
            )
        };
        for island in &scene.islands {
            let (x, y) = point(
                island.x + island.left + island.width / 2.0,
                island.y + island.top + island.height / 2.0,
            );
            paint.text(x, y, "#", DIM, false);
        }
        let (x, y) = point(app.spatial.camera.x, app.spatial.camera.y);
        paint.text(x, y, "+", SELECTED, false);
    }
    frame.buffer_mut().merge(&paint.buffer);
}

pub(super) fn wrap_excerpt(text: &str, width: usize, rows: usize) -> Vec<String> {
    if width == 0 || rows == 0 {
        return vec![];
    }
    let mut output = vec![String::new()];
    let mut line_width = 0;
    let mut ascii_line = true;
    for word in text.split_whitespace() {
        if !output.last().expect("initial line").is_empty() {
            if line_width + 1 + word.width() <= width {
                output.last_mut().expect("line exists").push(' ');
                line_width += 1;
            } else {
                if output.len() == rows {
                    return truncated_excerpt(output, width);
                }
                output.push(String::new());
                line_width = 0;
                ascii_line = true;
            }
        }
        for grapheme in word.graphemes(true) {
            let ascii = grapheme.len() == 1 && grapheme.as_bytes()[0].is_ascii_graphic();
            let cells = if ascii { 1 } else { grapheme.width() };
            if cells > width {
                continue;
            }
            if line_width + cells > width {
                if output.len() == rows {
                    return truncated_excerpt(output, width);
                }
                output.push(String::new());
                line_width = 0;
                ascii_line = true;
            }
            let line = output.last_mut().expect("line exists");
            line.push_str(grapheme);
            if ascii_line && ascii {
                line_width += 1;
            } else {
                // Unicode string widths can depend on adjacent graphemes, such as ligatures.
                ascii_line = false;
                line_width = line.width();
            }
        }
    }
    output
}
fn truncated_excerpt(mut output: Vec<String>, width: usize) -> Vec<String> {
    let last = output.last_mut().expect("positive row count");
    while last.width() >= width {
        let index = last
            .grapheme_indices(true)
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0);
        last.truncate(index);
    }
    last.push('…');
    output
}

pub(in crate::tui) fn short_line(text: &str, width: usize) -> String {
    wrap_excerpt(text, width, 1)
        .into_iter()
        .next()
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "wrap_tests.rs"]
mod wrap_tests;
