//! Draw reported dependencies and provider observations in separate groups.

use std::collections::HashMap;

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo, WidgetType,
    pos2, vec2,
};

use crate::core::execution::Summary;
use crate::core::run_activity::{Observation, Transition};
use crate::core::task_plan::Plan;

use super::Details;

const CAPTION: f32 = 21.0;
const NODE_HEIGHT: f32 = 37.0;
const ROW_HEIGHT: f32 = 46.0;
const PLANNED: Color32 = Color32::from_rgb(218, 178, 105);
const OBSERVED: Color32 = Color32::from_rgb(101, 197, 196);

pub(super) fn show(ui: &mut Ui, run: &Summary, details: Option<&Details>) {
    let plan = details
        .and_then(|details| details.workflow.as_ref())
        .map(|workflow| &workflow.plan)
        .filter(|plan| !plan.steps.is_empty());
    let children = latest_children(details.map_or(&[][..], |data| &data.observations));
    let row_count = plan
        .map_or(0, |plan| plan.steps.len())
        .max(1 + children.len());
    let height = CAPTION + row_count as f32 * ROW_HEIGHT;
    let (region, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());

    let observed = if let Some(plan) = plan {
        let divider = region.left() + region.width() / 2.0;
        let reported = Rect::from_min_max(region.min, pos2(divider - 6.0, region.bottom()));
        show_plan(ui, reported, plan);
        Rect::from_min_max(pos2(divider + 2.0, region.top()), region.max)
    } else {
        region
    };
    show_observed(ui, observed, run, &children);
}

fn latest_children(observations: &[Observation]) -> Vec<&Observation> {
    let mut positions = HashMap::new();
    let mut children = Vec::new();
    for observation in observations {
        match positions.get(&observation.child_id).copied() {
            Some(index) => children[index] = observation,
            None => {
                positions.insert(observation.child_id, children.len());
                children.push(observation);
            }
        }
    }
    children
}

fn caption(ui: &Ui, region: Rect, title: &str, color: Color32) {
    text(ui, region.min, region.width(), title, 11.0, color);
}

fn node_rect(region: Rect, row: usize, left: f32, right: f32) -> Rect {
    Rect::from_min_size(
        region.min + vec2(left, CAPTION + ROW_HEIGHT * row as f32),
        vec2((region.width() - left - right).max(1.0), NODE_HEIGHT),
    )
}

fn show_plan(ui: &mut Ui, region: Rect, plan: &Plan) {
    caption(ui, region, "Reported dependencies", PLANNED);
    let positions: HashMap<_, _> = plan
        .steps
        .iter()
        .enumerate()
        .map(|(row, step)| (step.id.as_str(), row))
        .collect();
    let inset = 34.0;
    let stroke = Stroke::new(1.2, PLANNED);
    for (row, step) in plan.steps.iter().enumerate() {
        let end = node_rect(region, row, 0.0, inset).right_center();
        for (index, dependency) in step.depends_on.iter().enumerate() {
            let Some(&source) = positions.get(dependency.as_str()) else {
                continue;
            };
            let start = node_rect(region, source, 0.0, inset).right_center();
            let rail = end.x + 9.0 + 4.0 * ((source + index) % 5) as f32;
            let line = [start, pos2(rail, start.y), pos2(rail, end.y), end];
            ui.painter()
                .extend(Shape::dashed_line(&line, stroke, 3.5, 2.5));
            arrowhead(ui, end, 1.0, stroke);
        }
        node(
            ui,
            node_rect(region, row, 0.0, inset),
            &step.name,
            &step.id,
            format!("{}\nStep ID: {}", step.name, step.id),
            PLANNED,
        );
    }
}

fn show_observed(ui: &mut Ui, region: Rect, run: &Summary, children: &[&Observation]) {
    caption(ui, region, "Observed sessions", OBSERVED);
    let inset = if children.is_empty() { 0.0 } else { 19.0 };
    let lead = node_rect(region, 0, inset, 0.0);
    let stroke = Stroke::new(1.4, OBSERVED);
    if !children.is_empty() {
        let start = lead.left_center();
        let spine = region.left() + 6.0;
        let low = node_rect(region, children.len(), inset, 0.0).center().y;
        ui.painter().add(Shape::line(
            vec![start, pos2(spine, start.y), pos2(spine, low)],
            stroke,
        ));
        for (index, _) in children.iter().enumerate() {
            let end = node_rect(region, index + 1, inset, 0.0).left_center();
            ui.painter().line_segment([pos2(spine, end.y), end], stroke);
            arrowhead(ui, end, -1.0, stroke);
        }
    }
    let status = super::super::run_label(run);
    let tooltip = run
        .session_id
        .as_deref()
        .unwrap_or("The provider has not reported its session ID.");
    node(
        ui,
        lead,
        "Lead · Codex",
        status,
        tooltip.to_owned(),
        OBSERVED,
    );
    for (index, child) in children.iter().enumerate() {
        let title = child
            .agent_path
            .rsplit('/')
            .find(|part| !part.is_empty())
            .unwrap_or(&child.agent_path);
        let detail = match child.transition {
            Transition::Started => "Start observed",
            Transition::Completed => "Completion observed",
        };
        let tooltip = format!(
            "{}\nSession: {}\nNo reported plan step link.",
            child.agent_path, child.child_id
        );
        node(
            ui,
            node_rect(region, index + 1, inset, 0.0),
            title,
            detail,
            tooltip,
            OBSERVED,
        );
    }
}

fn node(ui: &mut Ui, rect: Rect, title: &str, detail: &str, tooltip: String, color: Color32) {
    ui.painter().rect(
        rect,
        4.0,
        Color32::from_gray(24),
        Stroke::new(1.0, color.gamma_multiply(0.6)),
        StrokeKind::Inside,
    );
    let width = (rect.width() - 12.0).max(1.0);
    text(
        ui,
        rect.min + vec2(6.0, 4.0),
        width,
        title,
        12.0,
        Color32::WHITE,
    );
    text(
        ui,
        rect.min + vec2(6.0, 21.0),
        width,
        detail,
        10.0,
        Color32::LIGHT_GRAY,
    );
    let response = ui.interact(
        rect,
        ui.id().with((rect.min.x.to_bits(), rect.min.y.to_bits())),
        Sense::hover(),
    );
    response
        .widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, format!("{title}, {detail}")));
    response.on_hover_text(tooltip);
}

fn text(ui: &Ui, at: Pos2, width: f32, label: &str, size: f32, color: Color32) {
    let mut job = LayoutJob::simple_singleline(label.to_owned(), FontId::proportional(size), color);
    job.wrap.max_width = width;
    job.wrap.max_rows = 1;
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(at, galley, color);
}

fn arrowhead(ui: &Ui, tip: Pos2, tail_direction: f32, stroke: Stroke) {
    let tail = 5.0 * tail_direction;
    ui.painter()
        .line_segment([tip + vec2(tail, -3.0), tip], stroke);
    ui.painter()
        .line_segment([tip + vec2(tail, 3.0), tip], stroke);
}

#[cfg(test)]
mod tests {
    use eframe::egui::{CentralPanel, Context, FullOutput, RawInput};
    use uuid::Uuid;

    use crate::core::execution::Phase;
    use crate::core::settings::Provider;
    use crate::core::task_plan::{SavedPlan, Step};

    use super::*;

    fn render(details: Option<&Details>) -> FullOutput {
        let context = Context::default();
        let run = Summary {
            id: "lead-run".into(),
            phase: Phase::Running,
            cancellation_requested: false,
            provider: Provider::Codex,
            directory: "/fixture".into(),
            session_id: None,
            activity_revision: 0,
        };
        context.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(322.0, 480.0))),
                ..RawInput::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| show(ui, &run, details));
            },
        )
    }

    fn text_labels(output: &FullOutput) -> Vec<&str> {
        output
            .shapes
            .iter()
            .filter_map(|item| match &item.shape {
                Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn simple_run_draws_one_lead_and_no_plan() {
        let output = render(None);
        let labels = text_labels(&output);
        assert_eq!(labels, ["Observed sessions", "Lead · Codex", "Running"]);
    }

    #[test]
    fn reported_edges_are_dashed_and_observed_edges_stay_in_their_group() {
        let step = |id: &str, name: &str, after: Vec<String>| Step {
            id: id.into(),
            name: name.into(),
            depends_on: after,
        };
        let observe = |record: &str, transition| Observation {
            record_id: record.into(),
            child_id: Uuid::from_u128(1),
            agent_path: "/root/review".into(),
            transition,
        };
        let output = render(Some(&Details {
            workflow: Some(SavedPlan {
                id: 1,
                run_id: "lead-run".into(),
                reported_at: 0,
                plan: Plan {
                    steps: vec![
                        step("inspect", "Inspect patch", vec![]),
                        step("review", "Review patch", vec!["inspect".into()]),
                    ],
                },
            }),
            observations: vec![
                observe("start", Transition::Started),
                observe("done", Transition::Completed),
            ],
        }));
        let labels = text_labels(&output);
        assert!(labels.contains(&"Reported dependencies"));
        assert!(labels.contains(&"Review patch"));
        assert!(labels.contains(&"Observed sessions"));
        assert!(labels.contains(&"Completion observed"));
        assert!(
            !labels.contains(&"Start observed"),
            "use the latest fact for the same child"
        );
        let mut planned_dashes = 0;
        let mut observed_segments = 0;
        for item in output.shapes {
            if let Shape::LineSegment { points, stroke } = item.shape {
                if stroke.color == PLANNED {
                    planned_dashes += 1;
                    assert!(points.iter().all(|point| point.x < 161.0));
                } else if stroke.color == OBSERVED {
                    observed_segments += 1;
                    assert!(points.iter().all(|point| point.x > 161.0));
                }
            }
        }
        assert!(planned_dashes > 4, "the planned edge is drawn in dashes");
        assert!(
            observed_segments >= 3,
            "the observed child has a solid arrow from its lead"
        );
    }
}
