//! Stable dependency layout and native plan graph rendering.
use crate::core::task_plan::{Plan, Step};
use eframe::egui::{
    Color32, CornerRadius, FontId, Galley, Painter, Rect, RichText, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2, epaint::CubicBezierShape, pos2, vec2,
};
use std::{collections::HashMap, sync::Arc};

/// Input has passed Plan::validate, so every dependency exists and recursion is bounded to 32.
pub(crate) fn layout(steps: &[Step]) -> Vec<Vec<usize>> {
    let index: HashMap<_, _> = steps
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();
    fn depth(
        i: usize,
        steps: &[Step],
        index: &HashMap<&str, usize>,
        cache: &mut [Option<usize>],
    ) -> usize {
        if let Some(level) = cache[i] {
            return level;
        }
        let level = steps[i]
            .depends_on
            .iter()
            .map(|dep| depth(index[dep.as_str()], steps, index, cache) + 1)
            .max()
            .unwrap_or(0);
        cache[i] = Some(level);
        level
    }
    let mut cache = vec![None; steps.len()];
    let mut layers: Vec<Vec<usize>> = Vec::new();
    for i in 0..steps.len() {
        let row = depth(i, steps, &index, &mut cache);
        if layers.len() <= row {
            layers.resize_with(row + 1, Vec::new);
        }
        layers[row].push(i);
    }
    let mut column = vec![0.0f32; steps.len()];
    for layer in &mut layers {
        let key = |i: usize| {
            let deps = &steps[i].depends_on;
            if deps.is_empty() {
                0.0
            } else {
                deps.iter()
                    .map(|dep| column[index[dep.as_str()]])
                    .sum::<f32>()
                    / deps.len() as f32
            }
        };
        layer.sort_by(|a, b| key(*a).total_cmp(&key(*b)));
        for (k, &i) in layer.iter().enumerate() {
            column[i] = k as f32 - (layer.len() - 1) as f32 / 2.0;
        }
    }
    layers
}
use crate::core::task_plan::StepState;
const GOLD: Color32 = Color32::from_rgb(240, 187, 107);
const GREEN: Color32 = Color32::from_rgb(46, 132, 75);
const YELLOW: Color32 = Color32::from_rgb(214, 165, 52);
const RED: Color32 = Color32::from_rgb(165, 61, 70);
pub(crate) fn graph(
    ui: &mut Ui,
    plan: &Plan,
    states: &std::collections::BTreeMap<String, StepState>,
    layers: &[Vec<usize>],
    node: Vec2,
    salt: &str,
) {
    let gap = vec2(10.0, 22.0);
    let widest = layers.iter().map(Vec::len).max().unwrap_or(1) as f32;
    let rows = layers.len() as f32;
    let size = vec2(
        (widest * node.x + (widest - 1.0) * gap.x).max(ui.available_width()),
        rows * node.y + (rows - 1.0).max(0.0) * gap.y + 2.0,
    );
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect.expand(1.0));

    let mut rects = vec![Rect::NOTHING; plan.steps.len()];
    for (row, layer) in layers.iter().enumerate() {
        let count = layer.len() as f32;
        let row_width = count * node.x + (count - 1.0) * gap.x;
        let left = rect.center().x - row_width / 2.0;
        let top = rect.top() + 1.0 + row as f32 * (node.y + gap.y);
        for (k, &i) in layer.iter().enumerate() {
            rects[i] = Rect::from_min_size(pos2(left + k as f32 * (node.x + gap.x), top), node);
        }
    }

    let index: HashMap<&str, usize> = plan
        .steps
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();
    for (i, step) in plan.steps.iter().enumerate() {
        for dep in &step.depends_on {
            let j = index[dep.as_str()];
            let from = rects[j].center_bottom();
            let to = rects[i].center_top() - vec2(0.0, 2.0);
            let bend = (to.y - from.y) * 0.5;
            let color = if states.get(&plan.steps[j].id) == Some(&StepState::Done) {
                GREEN.gamma_multiply(0.8)
            } else {
                Color32::from_gray(70)
            };
            painter.add(CubicBezierShape::from_points_stroke(
                [from, from + vec2(0.0, bend), to - vec2(0.0, bend), to],
                false,
                Color32::TRANSPARENT,
                Stroke::new(1.2, color),
            ));
            painter.add(Shape::convex_polygon(
                vec![
                    to + vec2(0.0, 2.0),
                    to + vec2(-3.5, -3.5),
                    to + vec2(3.5, -3.5),
                ],
                color,
                Stroke::NONE,
            ));
        }
    }

    let time = ui.input(|i| i.time);
    if states.values().any(|s| *s == StepState::Started) {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
    }
    let pulse = (0.6 + 0.4 * (time * 4.0).sin()) as f32;
    let font = FontId::proportional(if node.y > 34.0 { 13.0 } else { 11.0 });
    for (i, step) in plan.steps.iter().enumerate() {
        let r = rects[i];
        let state = states.get(&step.id).copied();
        let accent = match state {
            Some(StepState::Done) => GREEN,
            Some(StepState::Blocked) => YELLOW,
            Some(StepState::Started) => GOLD,
            Some(StepState::Failed) => RED,
            None => Color32::from_gray(110),
        };
        let fill = match state {
            Some(StepState::Done) => GREEN.gamma_multiply(0.3),
            Some(StepState::Blocked) => YELLOW.gamma_multiply(0.25),
            Some(StepState::Started) => GOLD.gamma_multiply(0.12),
            _ => Color32::from_gray(16),
        };
        let stroke = match state {
            Some(StepState::Started) => Stroke::new(1.5, accent.gamma_multiply(pulse)),
            Some(StepState::Blocked) => Stroke::new(1.5, accent),
            _ => Stroke::new(1.0, accent.gamma_multiply(0.7)),
        };
        painter.rect_filled(r, CornerRadius::same(4), fill);
        painter.rect_stroke(r, CornerRadius::same(4), stroke, StrokeKind::Inside);
        let dot = pos2(r.left() + 9.0, r.center().y);
        painter.circle_filled(dot, 3.5, accent);
        let text_color = if state.is_none() {
            Color32::from_gray(150)
        } else {
            Color32::from_rgb(235, 235, 228)
        };
        let galley = fit(&painter, &step.name, &font, text_color, r.width() - 22.0);
        let text_pos = pos2(r.left() + 17.0, r.center().y - galley.size().y / 2.0);
        painter.galley(text_pos, galley, text_color);

        ui.interact(r, ui.id().with((salt, i)), Sense::hover())
            .on_hover_ui(|ui| {
                ui.label(RichText::new(&step.name).strong());
                ui.label(format!(
                    "{} · {}",
                    step.id,
                    match state {
                        Some(StepState::Started) => "Running",
                        Some(StepState::Done) => "Done",
                        Some(StepState::Failed) => "Failed",
                        Some(StepState::Blocked) => "Waiting on you",
                        None => "Pending",
                    }
                ));
                if !step.depends_on.is_empty() {
                    ui.label(format!("After: {}", step.depends_on.join(", ")));
                }
            });
    }
}

/// Lay out one line, ending with an ellipsis if it is too wide.
fn fit(painter: &Painter, text: &str, font: &FontId, color: Color32, max: f32) -> Arc<Galley> {
    let full = painter.layout_no_wrap(text.to_owned(), font.clone(), color);
    if full.size().x <= max {
        return full;
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let candidate = format!("{}…", chars.iter().collect::<String>().trim_end());
        let galley = painter.layout_no_wrap(candidate, font.clone(), color);
        if galley.size().x <= max {
            return galley;
        }
    }
    painter.layout_no_wrap("…".into(), font.clone(), color)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn step(id: &str, deps: &[&str]) -> Step {
        Step {
            id: id.into(),
            name: id.into(),
            depends_on: deps.iter().map(|s| s.to_string()).collect(),
        }
    }
    #[test]
    fn longest_path_centers_parallel_rows_and_keeps_reported_ties() {
        let mut steps = vec![
            step("join", &["a", "c", "root"]),
            step("c", &["root"]),
            step("root", &[]),
            step("a", &["root"]),
        ];
        assert_eq!(layout(&steps), vec![vec![2], vec![1, 3], vec![0]]);
        steps[1].name = "renamed".into();
        assert_eq!(layout(&steps), vec![vec![2], vec![1, 3], vec![0]]);
    }
    #[test]
    fn reversed_maximum_length_chain_has_one_node_per_row() {
        let mut steps = vec![step("0", &[])];
        for n in 1..32 {
            steps.push(step(&n.to_string(), &[&(n - 1).to_string()]));
        }
        steps.reverse();
        assert_eq!(
            layout(&steps),
            (0..32).rev().map(|i| vec![i]).collect::<Vec<_>>()
        );
    }
    #[test]
    fn elided_unicode_labels_fit_the_panel_node() {
        let ctx = eframe::egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            eframe::egui::CentralPanel::default().show(ctx, |ui| {
                let text = "Check the plan and verify a résumé for the latest session";
                let galley = fit(
                    ui.painter(),
                    text,
                    &FontId::proportional(11.0),
                    Color32::WHITE,
                    74.0,
                );
                assert!(galley.text().ends_with('…'));
                assert!(galley.size().x <= 74.0);
            });
        });
    }
}
