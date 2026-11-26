//! A compact projection of recorded work, including repeated transitions.

use ratatui::{
    Frame,
    layout::Rect,
    text::Line,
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

mod layout;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum NodeKey {
    Role(Step),
    Demo(u32),
    Task,
}
impl NodeKey {
    pub fn step(self) -> Option<Step> {
        if let Self::Role(step) = self {
            Some(step)
        } else {
            None
        }
    }
}
#[derive(Debug)]
pub(super) struct Node {
    pub(super) step: Option<Step>,
    pub(super) label: String,
    pub(super) key: NodeKey,
    pub(super) status: &'static str,
}

#[derive(Debug, Default)]
pub(super) struct Graph {
    pub(super) nodes: Vec<Node>,
    pub(super) edges: Vec<(usize, usize)>,
}

impl Graph {
    fn visit(&mut self, step: Step, status: &'static str, previous: &mut Option<usize>) {
        let index = self.nodes.iter().position(|n| n.step == Some(step));
        let index = index.unwrap_or_else(|| {
            self.nodes.push(Node {
                step: Some(step),
                label: step.label().into(),
                key: NodeKey::Role(step),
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

    pub(super) fn recorded(task: &Task, executions: &[Execution], attempts: &[Attempt]) -> Self {
        let mut graph = Self::default();
        let mut previous = None;
        if let Some(record) = &task.record {
            if record.exec.is_some() {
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
        } else if let Some(fixture) = &task.demo_graph {
            graph.nodes = fixture
                .nodes
                .iter()
                .map(|node| Node {
                    step: None,
                    key: NodeKey::Demo(node.id),
                    label: node.label.clone(),
                    status: node.status,
                })
                .collect();
            graph.edges = fixture.edges.clone();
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
                label: "Task".into(),
                key: NodeKey::Task,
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

pub(super) fn blocked_reason(task: &Task) -> Option<&str> {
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
            .position(|node| Some(node.key) == self.graph_node)
            .unwrap_or(0);
        let next = layout::move_selection(self.graph_area, &graph, index, code);
        self.graph_node = graph.nodes.get(next).map(|node| node.key);
    }
}

pub(super) fn render(frame: &mut Frame, body: Rect, app: &mut App) {
    let Some(index) = app.selected() else { return };
    let task = &app.source.tasks[index];
    let width = body.width.saturating_sub(4).min(100);
    let height = if body.height <= 22 {
        body.height
    } else {
        body.height.saturating_sub(2).min(26)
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
    let bordered = block.inner(modal);
    let horizontal = if bordered.width >= 50 {
        2
    } else if bordered.width >= 24 {
        1
    } else {
        0
    };
    let vertical = u16::from(bordered.height >= 22);
    let inner = Rect::new(
        bordered.x + horizontal,
        bordered.y + vertical,
        bordered.width.saturating_sub(horizontal * 2),
        bordered.height.saturating_sub(vertical * 2),
    );
    frame.render_widget(Clear, modal);
    frame.render_widget(block, modal);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let graph = app.task_graph();
    let selected = graph
        .nodes
        .iter()
        .position(|node| Some(node.key) == app.graph_node)
        .unwrap_or(0);
    app.graph_node = Some(graph.nodes[selected].key);
    let open_row = if inner.width < 24 { 0 } else { 1 };
    let title_width = if open_row == 0 {
        inner.width.saturating_sub(6)
    } else {
        inner.width
    };
    frame.render_widget(
        Paragraph::new(Line::styled(task.draft.title.as_str(), super::view::ACCENT)),
        Rect::new(inner.x, inner.y, title_width, 1),
    );
    frame.render_widget(
        Paragraph::new(task.status.label()),
        Rect::new(
            inner.x,
            inner.y + 1,
            inner
                .width
                .saturating_sub(if open_row == 1 { 6 } else { 0 }),
            1,
        ),
    );
    frame.render_widget(
        Paragraph::new("Open").style(super::style::MUTED),
        Rect::new(
            inner.right().saturating_sub(4),
            inner.y + open_row,
            4.min(inner.width),
            1,
        ),
    );
    let reason = blocked_reason(task);
    let attention = Paragraph::new(reason.unwrap_or("")).wrap(Wrap { trim: false });
    let attention_height = if reason.is_some() {
        attention
            .line_count(inner.width)
            .min(usize::from(inner.height.saturating_sub(9)))
            .min(3) as u16
    } else {
        0
    };
    let (session, source, text) = super::spatial::node_text(app, task, app.graph_node);
    let preview = if inner.height >= 22 {
        format!(
            "\n{session}\n{}",
            super::spatial::short_line(&format!("{source}: {text}"), usize::from(inner.width))
        )
    } else {
        String::new()
    };
    let results_text = Paragraph::new(format!(
        "Results:\nPR: —\nBranch: {}{preview}",
        branch(task)
    ))
    .wrap(Wrap { trim: false });
    // Reserve the selected graph node and all three result labels at compact sizes.
    let results_height = results_text.line_count(inner.width).min(usize::from(
        inner.height.saturating_sub(6 + attention_height),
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
    let gap = u16::from(
        inner
            .height
            .saturating_sub(2 + attention_height + results_height)
            >= 6,
    );
    let graph_area = Rect::new(
        inner.x,
        inner.y + 2 + attention_height + gap,
        inner.width,
        inner
            .height
            .saturating_sub(2 + attention_height + results_height + gap * 2),
    );
    app.graph_area = graph_area;
    layout::render(frame, graph_area, &graph, selected);
}

#[cfg(test)]
mod tests;
