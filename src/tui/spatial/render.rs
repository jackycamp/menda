//! A clipped map viewport and a separate minimap; every workflow comes from saved visits.
use super::super::App;
use super::{
    geometry::BoxArea,
    paint::Paint,
    scene::{self, Scene},
};
use crate::core::{
    execution::Execution,
    layout::{Placement, Target},
    provider::ResultContract,
    workflow::Step,
};
use crate::model::Task;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    widgets::Paragraph,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const DIM: Style = Style::new().fg(Color::DarkGray);
const ACTIVE: Style = Style::new().fg(Color::Green);
const ATTENTION: Style = Style::new().fg(Color::Yellow);
const SELECTED: Style = Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD);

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
    step: Option<Step>,
) -> (String, String, String) {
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
    let sidebar = if area.width >= 100 { 24 } else { 19 };
    let map = Rect::new(area.x, area.y, area.width - sidebar, area.height);
    let mut scene = Scene::new(&app.source);
    if app.live.is_none() {
        for island in &scene.islands {
            if app.source.placements.iter().any(|p| {
                p.target
                    == Target::Project {
                        id: island.id.clone(),
                    }
            }) {
                continue;
            }
            app.source.placements.push(Placement {
                target: Target::Project {
                    id: island.id.clone(),
                },
                x: island.x as i32,
                y: island.y as i32,
                revision: 1,
            });
        }
        for tile in &scene.tiles {
            if app.source.placements.iter().any(|p| {
                p.target
                    == Target::Task {
                        id: tile.key.clone(),
                    }
            }) {
                continue;
            }
            if let Some(parent) = scene.islands.iter().find(|p| p.id == tile.project) {
                app.source.placements.push(Placement {
                    target: Target::Task {
                        id: tile.key.clone(),
                    },
                    x: (tile.x - parent.x) as i32,
                    y: (tile.y - parent.y) as i32,
                    revision: 1,
                });
            }
        }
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
        app.spatial.camera.x = (min_x + max_x) / 2.0;
        app.spatial.camera.y = (min_y + max_y) / 2.0;
        let fit = ((f64::from(map.width) - 6.0) / (max_x - min_x))
            .min((f64::from(map.height) - 6.0) * 2.0 / (max_y - min_y))
            .min(0.18);
        app.spatial.camera.zoom = (8.0 * (fit / 0.125).log2()).floor().clamp(-24.0, 40.0) as i32;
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
            "Surveyor  {:.2}x  ({:.0},{:.0})",
            scale, app.spatial.camera.x, app.spatial.camera.y
        ),
        i32::from(map.width) - 2,
        DIM,
    );
    paint.clip.y += 2;
    paint.clip.h -= 2;
    let xoffset = (-(app.spatial.camera.x * scale).round() as i32).rem_euclid(6);
    let yoffset = (-(app.spatial.camera.y * scale * 0.5).round() as i32).rem_euclid(3);
    for y in (i32::from(map.y) + 2 + yoffset..i32::from(map.bottom())).step_by(3) {
        for x in (i32::from(map.x) + xoffset..i32::from(map.right())).step_by(6) {
            paint.text(x, y, "·", DIM, false);
        }
    }
    for island in &scene.islands {
        let (x, y) = app
            .spatial
            .camera
            .point(map, island.x + island.left, island.y + island.top);
        let b = BoxArea {
            x,
            y,
            w: (island.width * scale).round().max(18.0) as i32,
            h: (island.height * scale * 0.5).round().max(6.0) as i32,
        };
        paint.box_at(b, &island.name, DIM);
        if scale < 0.22 {
            let count = scene
                .tiles
                .iter()
                .filter(|t| t.project == island.id)
                .count();
            paint.line(x + 2, y + 2, &format!("{count} tasks"), b.w - 4, DIM);
        }
    }
    let mut under_cursor = false;
    let mut selected_step = None;
    if scale >= 0.22 {
        for tile in &scene.tiles {
            let task = &app.source.tasks[tile.index];
            let (cx, cy) = app.spatial.camera.point(map, tile.x, tile.y);
            let bounds = BoxArea {
                x: cx - (84.0 * scale).round() as i32 / 2,
                y: cy - (48.0 * scale * 0.5).round() as i32 / 2,
                w: (84.0 * scale).round().max(18.0) as i32,
                h: (48.0 * scale * 0.5).round().max(5.0) as i32,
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
                let step = graph_in_tile(
                    &mut paint,
                    app,
                    task,
                    &graph,
                    bounds,
                    map,
                    selected && matches!(app.screen, super::super::Screen::Map),
                );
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
    sidebar_render(
        frame,
        Rect::new(map.right(), area.y, sidebar, area.height),
        app,
        &scene,
    );
}

fn graph_in_tile(
    paint: &mut Paint,
    app: &App,
    task: &Task,
    graph: &super::super::task_graph::Graph,
    b: BoxArea,
    map: Rect,
    selected: bool,
) -> Option<Step> {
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
            .and_then(|(index, _)| graph.nodes[index].step)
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
            node.label.into()
        };
        paint.box_at(rect, &label, style);
        paint.line(rect.x + 2, rect.y + 1, node.status, rect.w - 4, style);
        if detailed {
            let (session, source, text) = node_text(app, task, node.step);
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

fn sidebar_render(frame: &mut Frame, area: Rect, app: &App, scene: &Scene) {
    let mut paint = Paint::new(area);
    let x = i32::from(area.x);
    let y = i32::from(area.y);
    let width = i32::from(area.width);
    for yy in y..i32::from(area.bottom()) {
        paint.text(x, yy, "│", DIM, false);
    }
    paint.line(x + 2, y, "MINIMAP", width - 3, SELECTED);
    let mini = BoxArea {
        x: x + 2,
        y: y + 2,
        w: width - 3,
        h: 7,
    };
    paint.box_at(mini, "", DIM);
    if !scene.islands.is_empty() {
        let min_x = scene
            .islands
            .iter()
            .map(|p| p.x)
            .fold(app.spatial.camera.x, f64::min)
            - 50.0;
        let max_x = scene
            .islands
            .iter()
            .map(|p| p.x + p.width)
            .fold(app.spatial.camera.x, f64::max)
            + 50.0;
        let min_y = scene
            .islands
            .iter()
            .map(|p| p.y)
            .fold(app.spatial.camera.y, f64::min)
            - 40.0;
        let max_y = scene
            .islands
            .iter()
            .map(|p| p.y + p.height)
            .fold(app.spatial.camera.y, f64::max)
            + 40.0;
        let point = |wx: f64, wy: f64| {
            (
                mini.x
                    + 1
                    + ((wx - min_x) / (max_x - min_x) * (f64::from(mini.w) - 3.0)).round() as i32,
                mini.y + 1 + ((wy - min_y) / (max_y - min_y) * 4.0).round() as i32,
            )
        };
        for island in &scene.islands {
            let (px, py) = point(island.x + 100.0, island.y + 50.0);
            paint.text(px, py, "#", DIM, false);
        }
        let (px, py) = point(app.spatial.camera.x, app.spatial.camera.y);
        paint.text(px, py, "+", SELECTED, false);
    }
    paint.line(x + 2, y + 10, "+ camera  # repo", width - 3, DIM);
    if let Some(index) = app.selected() {
        let task = &app.source.tasks[index];
        paint.line(x + 2, y + 12, "SELECTED TASK", width - 3, DIM);
        for (row, line) in wrap_excerpt(&task.draft.title, (width - 3) as usize, 3)
            .iter()
            .enumerate()
        {
            paint.line(x + 2, y + 13 + row as i32, line, width - 3, SELECTED);
        }
        paint.line(
            x + 2,
            y + 17,
            task.status.label(),
            width - 3,
            super::super::view::status_style(task.status),
        );
        if let Some(reason) = super::super::task_graph::blocked_reason(task) {
            for (row, line) in wrap_excerpt(reason, (width - 3) as usize, 4)
                .iter()
                .enumerate()
            {
                paint.line(x + 2, y + 19 + row as i32, line, width - 3, ATTENTION);
            }
        }
    } else {
        paint.line(x + 2, y + 12, "Tab: next task", width - 3, DIM);
    }
    frame.buffer_mut().merge(&paint.buffer);
}

pub(super) fn wrap_excerpt(text: &str, width: usize, rows: usize) -> Vec<String> {
    if width == 0 || rows == 0 {
        return vec![];
    }
    let mut output = vec![String::new()];
    for word in text.split_whitespace() {
        if !output.last().expect("one initial line").is_empty() {
            let last = output.last().expect("one initial line");
            if last.width() + 1 + word.width() <= width {
                output.last_mut().expect("line exists").push(' ');
            } else {
                output.push(String::new());
            }
        }
        for grapheme in word.graphemes(true) {
            let cells = grapheme.width();
            if cells > width {
                continue;
            }
            if output.last().expect("line exists").width() + cells > width {
                output.push(String::new());
            }
            output.last_mut().expect("line exists").push_str(grapheme);
        }
    }
    if output.len() > rows {
        output.truncate(rows);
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
    }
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
