//! A compact projection of recorded work, including repeated transitions.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph, Wrap},
};

use super::{App, KeyCode};
use crate::core::{
    execution::{Execution, Phase as ExecutionPhase},
    models::{Attempt, AttemptResult},
    outcomes::{Outcome, Verdict},
    provider::ResultContract,
    workflow::{Phase, Step},
};
use crate::model::Task;

#[derive(Debug)]
struct Node {
    step: Option<Step>,
    label: &'static str,
    status: &'static str,
}

#[derive(Debug, Default)]
pub(super) struct Graph {
    nodes: Vec<Node>,
    edges: Vec<(usize, usize)>,
}

impl Graph {
    fn visit(&mut self, step: Step, status: &'static str, previous: &mut Option<usize>) {
        let index = self.nodes.iter().position(|n| n.step == Some(step));
        let index = index.unwrap_or_else(|| {
            self.nodes.push(Node {
                step: Some(step),
                label: step.label(),
                status,
            });
            self.nodes.len() - 1
        });
        self.nodes[index].status = status;
        if let Some(from) = *previous
            && !self.edges.contains(&(from, index))
        {
            self.edges.push((from, index));
        }
        *previous = Some(index);
    }

    fn recorded(task: &Task, executions: &[Execution], attempts: &[Attempt]) -> Self {
        let mut graph = Self::default();
        let mut previous = None;
        if let Some(record) = &task.record {
            if record.production.is_some() {
                let mut visits: Vec<_> = executions.iter().collect();
                if let Some(current) = &record.execution {
                    if let Some(index) = visits
                        .iter()
                        .position(|execution| execution.id == current.id)
                    {
                        visits[index] = current;
                    } else {
                        visits.push(current);
                    }
                }
                let mut seen = std::collections::HashSet::new();
                for execution in visits {
                    if !seen.insert(&execution.id) {
                        continue;
                    }
                    if let ResultContract::Codex(contract) = &execution.contract {
                        graph.visit(contract.step, execution_status(execution), &mut previous);
                    }
                }
            } else if record.workflow.as_ref().is_some_and(|w| w.simulated) {
                for attempt in attempts {
                    let status = match &attempt.result {
                        None => "Running",
                        Some(AttemptResult::Interrupted) => "Interrupted",
                        Some(AttemptResult::Invalid { .. }) => "Invalid",
                        Some(AttemptResult::Completed { outcome }) => outcome_status(outcome),
                    };
                    graph.visit(attempt.step, status, &mut previous);
                }
                if let Some(Phase::Running { step, attempt_id }) =
                    record.workflow.as_ref().map(|w| &w.phase)
                    && !attempts.iter().any(|attempt| attempt.id == *attempt_id)
                {
                    graph.visit(*step, "Running", &mut previous);
                }
            }
        } else {
            // Demo history is explicitly static; it never represents provider sessions.
            for (step, _) in [Step::Plan, Step::Implement, Step::Review, Step::Assess]
                .into_iter()
                .zip(&task.history)
            {
                graph.visit(step, "Done", &mut previous);
            }
            if let Some(step) = task.step.and_then(|index| {
                [Step::Plan, Step::Implement, Step::Review, Step::Assess]
                    .get(index)
                    .copied()
            }) {
                if let Some(node) = graph.nodes.iter_mut().find(|node| node.step == Some(step)) {
                    node.status = task.status.label();
                } else {
                    graph.visit(step, task.status.label(), &mut previous);
                }
            }
        }
        if graph.nodes.is_empty() {
            graph.nodes.push(Node {
                step: None,
                label: "Task",
                status: task.status.label(),
            });
        }
        graph
    }
}

fn execution_status(execution: &Execution) -> &'static str {
    match &execution.phase {
        ExecutionPhase::LaunchIntended => "Queued",
        ExecutionPhase::Running => "Running",
        ExecutionPhase::Cancelling => "Cancelling",
        ExecutionPhase::Interrupted { .. } => "Interrupted",
        ExecutionPhase::Finished { stopped: true, .. } => "Stopped",
        ExecutionPhase::Finished { success: true, .. } if execution.native_result.is_some() => {
            outcome_status(
                &execution
                    .native_result
                    .as_ref()
                    .expect("native result checked")
                    .outcome,
            )
        }
        ExecutionPhase::Finished { .. } => "Failed",
    }
}

fn outcome_status(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::NeedsIntervention { .. } => "Blocked",
        Outcome::SafeProcessFailure { .. } => "Failed",
        Outcome::Review(review) if review.verdict == Verdict::ChangesRequested => {
            "Changes requested"
        }
        _ => "Done",
    }
}

pub(super) fn branch(task: &Task) -> &str {
    task.record
        .as_ref()
        .and_then(|record| {
            record
                .checkout
                .as_ref()
                .map(|checkout| checkout.branch.as_str())
                .or_else(|| {
                    record
                        .managed
                        .as_ref()
                        .map(|managed| managed.branch.as_str())
                })
        })
        .unwrap_or("—")
}

fn blocked_reason(task: &Task) -> Option<&str> {
    if task.status != crate::model::Status::Blocked {
        return None;
    }
    let Some(record) = &task.record else {
        return Some(task.attention);
    };
    if let Some(Phase::Blocked { reason, .. }) =
        record.workflow.as_ref().map(|workflow| &workflow.phase)
    {
        return Some(reason);
    }
    if let Some(crate::core::checkout::State::Blocked { reason }) =
        record.checkout.as_ref().map(|checkout| &checkout.state)
    {
        return Some(reason);
    }
    if let Some(crate::core::workspace::State::Blocked { reason }) =
        record.managed.as_ref().map(|managed| &managed.state)
    {
        return Some(reason);
    }
    match record.execution.as_ref().map(|execution| &execution.phase) {
        Some(ExecutionPhase::Interrupted { reason } | ExecutionPhase::Finished { reason, .. }) => {
            Some(reason)
        }
        _ => None,
    }
}

impl App {
    fn task_graph(&self) -> Graph {
        let Some(task) = self.selected().and_then(|i| self.source.tasks.get(i)) else {
            return Graph::default();
        };
        let id = task.record.as_ref().map(|r| r.id.as_str()).unwrap_or("");
        Graph::recorded(
            task,
            self.executions.get(id).map(Vec::as_slice).unwrap_or(&[]),
            self.histories.get(id).map(Vec::as_slice).unwrap_or(&[]),
        )
    }

    pub(super) fn move_graph(&mut self, code: KeyCode) {
        let graph = self.task_graph();
        let index = graph
            .nodes
            .iter()
            .position(|node| node.step == self.graph_node)
            .unwrap_or(0);
        let next = match code {
            KeyCode::Up | KeyCode::Left => index.saturating_sub(1),
            KeyCode::Down | KeyCode::Right => (index + 1).min(graph.nodes.len().saturating_sub(1)),
            _ => index,
        };
        self.graph_node = graph.nodes.get(next).and_then(|node| node.step);
    }
}

pub(super) fn render(frame: &mut Frame, body: Rect, app: &mut App) {
    let Some(index) = app.selected() else { return };
    let task = &app.source.tasks[index];
    let width = body.width.saturating_sub(4).min(100);
    let height = if body.height < 14 {
        body.height
    } else {
        body.height.saturating_sub(2).min(30)
    };
    let modal = Rect::new(
        body.x + (body.width - width) / 2,
        body.y + (body.height - height) / 2,
        width,
        height,
    );
    let label = if app.live.is_none() {
        "Demo details"
    } else if app.simulation {
        "SIMULATION"
    } else if app.fixture_execution {
        "FIXTURE EXECUTION"
    } else {
        "Task details"
    };
    let block = Block::bordered().title(label);
    let inner = block.inner(modal);
    frame.render_widget(Clear, modal);
    frame.render_widget(block, modal);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let graph = app.task_graph();
    let selected = graph
        .nodes
        .iter()
        .position(|node| node.step == app.graph_node)
        .unwrap_or(0);
    app.graph_node = graph.nodes[selected].step;
    let lines = [
        Line::styled(task.draft.title.as_str(), super::view::ACCENT),
        Line::from(vec![
            Span::raw(task.status.label()),
            Span::raw("  "),
            Span::styled("Open", Style::new().fg(Color::DarkGray)),
        ]),
    ];
    frame.render_widget(Paragraph::new(lines.to_vec()), inner);
    let reason = blocked_reason(task);
    let attention = Paragraph::new(reason.unwrap_or("")).wrap(Wrap { trim: false });
    let attention_height = if reason.is_some() {
        attention
            .line_count(inner.width)
            .min(usize::from(inner.height.saturating_sub(6)))
            .min(3) as u16
    } else {
        0
    };
    let results_text = Paragraph::new(format!("Results:\nPR: —\nBranch: {}", branch(task)))
        .wrap(Wrap { trim: false });
    // Reserve the selected graph node and all three result labels at compact sizes.
    let results_height = results_text.line_count(inner.width).min(usize::from(
        inner.height.saturating_sub(3 + attention_height),
    )) as u16;
    let results = Rect::new(
        inner.x,
        inner.bottom() - results_height,
        inner.width,
        results_height,
    );
    frame.render_widget(results_text, results);
    frame.render_widget(
        attention,
        Rect::new(inner.x, inner.y + 2, inner.width, attention_height),
    );
    let graph_area = Rect::new(
        inner.x,
        inner.y + 2 + attention_height,
        inner.width,
        inner
            .height
            .saturating_sub(2 + attention_height + results_height),
    );
    draw_graph(frame, graph_area, &graph, selected);
}

fn draw_graph(frame: &mut Frame, area: Rect, graph: &Graph, selected: usize) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let spacing = if area.height >= graph.nodes.len() as u16 * 3 {
        3
    } else {
        2
    };
    let capacity = usize::from(area.height.div_ceil(spacing)).max(1);
    let first = selected.saturating_sub(capacity - 1);
    let visible = &graph.nodes[first..graph.nodes.len().min(first + capacity)];
    let routes: Vec<_> = graph
        .edges
        .iter()
        .filter(|(from, to)| from != to && *to != from + 1)
        .copied()
        .collect();
    let gutter = (routes.len() as u16 * 2 + 2).min(area.width / 3);
    let label_width = graph
        .nodes
        .iter()
        .map(|node| node.label.len() + node.status.len() + 7)
        .max()
        .unwrap_or(1) as u16;
    let node_width = label_width.min(area.width.saturating_sub(gutter)).max(1);
    let center = area.x + node_width / 2;
    for (slot, node) in visible.iter().enumerate() {
        let index = first + slot;
        let y = area.y + slot as u16 * spacing;
        let style = if index == selected {
            super::view::ACCENT
        } else {
            Style::default()
        };
        frame.render_widget(
            Paragraph::new(format!(
                "{} [{} · {}]{}",
                if index == selected { "›" } else { " " },
                node.label,
                node.status,
                if graph.edges.contains(&(index, index)) {
                    " ↺"
                } else {
                    ""
                }
            ))
            .style(style),
            Rect::new(area.x, y, node_width, 1),
        );
        if graph.edges.contains(&(index, index + 1)) {
            for offset in 1..spacing {
                if y + offset < area.bottom() {
                    frame.render_widget(
                        Paragraph::new(if offset == spacing - 1 { "↓" } else { "│" }),
                        Rect::new(center, y + offset, 1, 1),
                    );
                }
            }
        }
    }
    for (lane, &(from, to)) in routes.iter().enumerate() {
        if from < first
            || to < first
            || from >= first + visible.len()
            || to >= first + visible.len()
        {
            continue;
        }
        let x = (area.right().saturating_sub(1 + lane as u16 * 2)).max(area.x + node_width);
        if x >= area.right() {
            continue;
        }
        let from_y = area.y + (from - first) as u16 * spacing;
        let to_y = area.y + (to - first) as u16 * spacing;
        for y in from_y.min(to_y)..=from_y.max(to_y) {
            frame.render_widget(Paragraph::new("│"), Rect::new(x, y, 1, 1));
        }
        for y in [from_y, to_y] {
            frame.render_widget(
                Paragraph::new("─".repeat(usize::from(x - area.x - node_width + 1))),
                Rect::new(area.x + node_width, y, x - area.x - node_width + 1, 1),
            );
        }
        frame.render_widget(
            Paragraph::new("←"),
            Rect::new(area.x + node_width, to_y, 1, 1),
        );
        frame.render_widget(
            Paragraph::new(if from_y < to_y { "┐" } else { "┘" }),
            Rect::new(x, from_y, 1, 1),
        );
        frame.render_widget(
            Paragraph::new(if from_y < to_y { "┘" } else { "┐" }),
            Rect::new(x, to_y, 1, 1),
        );
    }
}

#[cfg(test)]
mod tests;
