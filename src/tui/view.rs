use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Clear, Paragraph, Wrap},
};

use super::{App, COLUMNS, Screen};
use crate::model::{STEPS, Status, Task};

pub(super) const ACCENT: Style = Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD);

fn status_style(status: Status) -> Style {
    let color = match status {
        Status::Todo => Color::Reset,
        Status::Queued | Status::Paused => Color::Gray,
        Status::Blocked => Color::Red,
        Status::Cancelling | Status::Cancelled => Color::Gray,
        Status::Running => Color::Rgb(168, 85, 247),
        Status::NeedsReview => Color::Rgb(245, 158, 11),
        Status::Completed => Color::Green,
    };
    Style::new().fg(color)
}

pub(super) fn render(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    if area.width < 20 || area.height < 14 {
        frame.render_widget(
            Paragraph::new(if app.live.is_none() {
                "Demo\nResize to at least 20 x 14.\nCtrl-C: quit"
            } else {
                "Menda\nResize to at least 20 x 14.\nCtrl-C: quit"
            }),
            area,
        );
        return;
    }
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(1),
        Constraint::Length(4),
    ])
    .areas(area);
    frame.render_widget(
        Paragraph::new(if app.live.is_none() {
            "Menda | Demo | fixtures only; nothing runs or persists"
        } else if app.simulation {
            if app.connected {
                "Menda | SIMULATION | no real agents, code changes, or tests"
            } else {
                "Menda | SIMULATION | reconnecting; input retained"
            }
        } else if app.fixture_execution {
            "Menda | FIXTURE EXECUTION | real local subprocess; no provider"
        } else if app.connected {
            "Menda | Connected | durable Todo preparation"
        } else {
            "Menda | Disconnected | reconnecting; input retained"
        })
        .style(ACCENT)
        .wrap(Wrap { trim: false }),
        header,
    );
    let help = match &app.screen {
        Screen::Board => {
            "Arrows/hjkl: select | Enter: details | n: new Todo | p: register repo | e: edit | d/Del: delete | s: Start/Resume | r: review | a: approve | f: feedback | q/Ctrl-C: quit"
        }
        Screen::Workflow(_) if !app.simulation && !app.fixture_execution => {
            "Enter: confirm | Ctrl-S: submit feedback | Esc: cancel"
        }
        Screen::Workflow(_) if app.fixture_execution => {
            "FIXTURE: Enter: confirm | Tab: scenario | Esc: cancel"
        }
        Screen::Workflow(_) => {
            "SIMULATION: Enter to Start/approve | Tab: scenario | Ctrl-S: submit feedback | Esc: cancel"
        }
        Screen::Delete(_) => "y/Enter: delete task | n/Esc: keep | q/Ctrl-C: quit",
        Screen::Form(_) => {
            "Tab/Shift-Tab: field | Type: append | Backspace: delete | Ctrl-U: clear | Enter: newline in objective/notes | Ctrl-S: save | Esc: discard | Ctrl-C: quit"
        }
        Screen::Details | Screen::Review => {
            "Up/Down/PgUp/PgDn: scroll | Home: top | e: edit Todo | d/Del: delete task | r: review | Esc: board | q/Ctrl-C: quit"
        }
    };
    frame.render_widget(Paragraph::new(help).wrap(Wrap { trim: false }), footer);
    match &app.screen {
        Screen::Board => board(frame, body, app),
        Screen::Workflow(dialog) => {
            board(frame, body, app);
            dialog.render(frame, area);
        }
        Screen::Delete(dialog) => {
            board(frame, body, app);
            dialog.render(frame, area, app.live.is_none());
        }
        Screen::Form(form) => {
            board(frame, body, app);
            let preview=app.config.as_ref().map(|c|format!("Workspace: {} | Roles: {}/{}/{}\nBase: {} | Save grants no execution permission",c.default_workspace_mode,c.default_agent,c.review_agent,c.lead_agent,c.default_base_branch))
                .unwrap_or_else(||if app.live.is_none() {"* Required. Demo repo path; not opened or validated.".into()} else {"Waiting for daemon defaults; input stays editable.".into()});
            let preview = if app.live.is_some() && !app.simulation && !app.fixture_execution {
                "Start options: Current branch (default), New branch; Worktree Coming soon.".into()
            } else {
                preview
            };
            form.render(frame, area, app.live.is_none(), &preview);
        }
        Screen::Details | Screen::Review => {
            if matches!(app.screen, Screen::Details) {
                board(frame, body, app);
            }
            if let Some(index) = app.selected() {
                let text = if app.source.tasks[index]
                    .record
                    .as_ref()
                    .is_some_and(|r| r.production.is_some())
                {
                    let id = app.source.tasks[index]
                        .record
                        .as_ref()
                        .map(|r| r.id.as_str())
                        .unwrap_or("");
                    super::production_view::details(
                        &app.source.tasks[index],
                        app.executions.get(id),
                        &app.logs,
                        matches!(app.screen, Screen::Review),
                        &app.review,
                    )
                } else if app.source.tasks[index]
                    .record
                    .as_ref()
                    .is_some_and(|r| r.execution.is_some())
                {
                    super::execution_view::details(&app.source.tasks[index], &app.logs)
                } else if app.source.tasks[index]
                    .record
                    .as_ref()
                    .is_some_and(|r| r.workflow.is_some())
                {
                    let history = app.source.tasks[index]
                        .record
                        .as_ref()
                        .and_then(|r| app.histories.get(&r.id))
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    super::workflow_view::details(
                        &app.source.tasks[index],
                        history,
                        matches!(app.screen, Screen::Review),
                    )
                } else if matches!(app.screen, Screen::Review) {
                    review(&app.source.tasks[index])
                } else if app.source.tasks[index]
                    .record
                    .as_ref()
                    .is_some_and(|r| r.checkout.is_some())
                {
                    super::checkout_view::details(&app.source.tasks[index])
                } else if app.live.is_some()
                    && !app.simulation
                    && !app.fixture_execution
                    && app.source.tasks[index]
                        .record
                        .as_ref()
                        .is_some_and(|r| r.managed.is_none())
                {
                    super::checkout_view::todo_details(&app.source.tasks[index])
                } else {
                    details(&app.source.tasks[index], &app.notice, app.live.is_none())
                };
                let block = Block::bordered().title(if matches!(app.screen, Screen::Review) {
                    if app.source.tasks[index]
                        .record
                        .as_ref()
                        .is_some_and(|r| r.production.is_some())
                    {
                        if app.source.tasks[index].status == Status::NeedsReview {
                            "Review | a: approve | f: request changes"
                        } else {
                            "Retained review"
                        }
                    } else if app.simulation {
                        "SIMULATED review | a: approve | f: request changes"
                    } else {
                        "Demo review | read only"
                    }
                } else {
                    if app.live.is_none() {
                        "Demo details | read only progress"
                    } else {
                        if app.simulation {
                            "SIMULATION | progress and attempts (h: refresh)"
                        } else {
                            "Task details | read only progress"
                        }
                    }
                });
                let content_area = if matches!(app.screen, Screen::Details) {
                    let width = body.width.saturating_sub(4).min(100);
                    let height = body.height.saturating_sub(2).min(30);
                    let modal = Rect::new(
                        body.x + (body.width - width) / 2,
                        body.y + (body.height - height) / 2,
                        width,
                        height,
                    );
                    frame.render_widget(Clear, modal);
                    modal
                } else {
                    body
                };
                let inner = block.inner(content_area);
                let status = app.source.tasks[index].status;
                let text = Text::from(
                    text.lines()
                        .map(|line| {
                            if line.starts_with("Status:") {
                                Line::styled(line.to_owned(), status_style(status))
                            } else {
                                Line::from(line.to_owned())
                            }
                        })
                        .collect::<Vec<_>>(),
                );
                let paragraph = Paragraph::new(text).wrap(Wrap { trim: false });
                let max_scroll = paragraph
                    .line_count(inner.width)
                    .saturating_sub(usize::from(inner.height))
                    .min(usize::from(u16::MAX)) as u16;
                app.scroll = app.scroll.min(max_scroll);
                frame.render_widget(paragraph.block(block).scroll((app.scroll, 0)), content_area);
            }
        }
    }
}

// Two title lines, three metadata lines, and a border above and below.
const CARD_HEIGHT: u16 = 7;

fn board(frame: &mut Frame, area: Rect, app: &App) {
    let [notice, columns] =
        Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(area);
    frame.render_widget(
        Paragraph::new(format!(
            "{} | {}/3: {}",
            app.notice,
            app.column + 1,
            COLUMNS[app.column]
        ))
        .wrap(Wrap { trim: false }),
        notice,
    );
    let count = usize::from(columns.width / 26).clamp(1, COLUMNS.len());
    let first = app.column.saturating_sub(count - 1);
    let areas = Layout::horizontal(vec![Constraint::Ratio(1, count as u32); count]).split(columns);
    for (offset, area) in areas.iter().enumerate() {
        let column = first + offset;
        let indices = app.column_tasks(column);
        let active = column == app.column;
        let [heading, cards] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(*area);
        frame.render_widget(
            Paragraph::new(format!(
                "{} ({}){}",
                COLUMNS[column],
                indices.len(),
                if active && !indices.is_empty() {
                    format!("  {}/{}", app.row + 1, indices.len())
                } else {
                    String::new()
                }
            ))
            .style(if active { ACCENT } else { Style::default() }),
            heading,
        );
        if indices.is_empty() {
            frame.render_widget(
                Paragraph::new("No tasks\nn: new Todo").block(Block::bordered()),
                cards,
            );
            continue;
        }
        let capacity = usize::from(cards.height / CARD_HEIGHT).max(1);
        let start = if active {
            app.row.saturating_sub(capacity - 1)
        } else {
            0
        };
        for (slot, (row, index)) in indices
            .iter()
            .enumerate()
            .skip(start)
            .take(capacity)
            .enumerate()
        {
            let y = cards.y + slot as u16 * CARD_HEIGHT;
            let card_area = Rect::new(
                cards.x,
                y,
                cards.width,
                CARD_HEIGHT.min(cards.bottom().saturating_sub(y)),
            );
            card(
                frame,
                card_area,
                &app.source.tasks[*index],
                active && row == app.row,
            );
        }
    }
}

fn card(frame: &mut Frame, area: Rect, task: &Task, selected: bool) {
    let block = Block::bordered().border_style(if selected {
        ACCENT
    } else {
        status_style(task.status)
    });
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [title, metadata] =
        Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(inner);
    frame.render_widget(
        Paragraph::new(task.draft.title.as_str())
            .style(Style::new().add_modifier(Modifier::BOLD))
            .wrap(Wrap { trim: false }),
        title,
    );
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(format!("Repo: {}", task.draft.repo)),
            Line::from(vec![
                Span::raw("Status: "),
                Span::styled(
                    task.status.label(),
                    status_style(task.status).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(format!("Time: {}", task.elapsed)),
        ]),
        metadata,
    );
}

fn details(task: &Task, notice: &str, demo: bool) -> String {
    if task.record.as_ref().is_some_and(|r| r.managed.is_some()) {
        return super::workflow_controls::managed_details(task);
    }
    let draft = &task.draft;
    let mut text = format!(
        "{}\nStatus: {}\nRepo: {}\n\nObjective\n{}\n\nAcceptance criteria\n{}\n\nWorkspace: {}\nBase branch: auto (fixture default)\nRoles/models: configured defaults (preview only)\nWorkflow: implement-review v1 (fixed)\nAgent: {}\nActivity: {}\nElapsed: {}\nAttention: {}\n\nProgress (latest fixture pass; read only)\n",
        draft.title,
        task.status.label(),
        draft.repo,
        draft.objective,
        optional(&draft.acceptance),
        if task.status == Status::Todo {
            "Not created; planned managed worktree"
        } else {
            "Demo workspace label; no path is accessed"
        },
        task.agent,
        task.activity,
        task.elapsed,
        task.attention,
    );
    if let Some(planned) = task.record.as_ref().and_then(|r| r.planned.as_ref()) {
        text = format!(
            "{}\nStatus: {}\nRepo: {}\n\nObjective\n{}\n\nAcceptance criteria\n{}\n\nWorkspace: {} (not created)\nBase choice: {} -> {}\n{}\nImplementation: {} / {}\nReview: {} / {}\nLead: {} / {}\nTimeout: {}s | Process retries: {} | Review iterations: {}\nUnattended preference: {} | Task opt-in: no (requires Start)\nPlanned defaults; execution settings will resolve at Start.\n\nProgress (not started)\n",
            draft.title,
            task.status.label(),
            draft.repo,
            draft.objective,
            optional(&draft.acceptance),
            planned.workspace_mode,
            planned.base_branch_choice,
            planned.base_branch,
            planned
                .base_branch_issue
                .as_deref()
                .unwrap_or("Base branch is available"),
            planned.implementation.provider,
            planned
                .implementation
                .agent
                .model
                .as_deref()
                .unwrap_or("provider default"),
            planned.review.provider,
            planned
                .review
                .agent
                .model
                .as_deref()
                .unwrap_or("provider default"),
            planned.lead.provider,
            planned
                .lead
                .agent
                .model
                .as_deref()
                .unwrap_or("provider default"),
            planned.step_timeout_seconds,
            planned.max_process_retries,
            planned.max_review_iterations,
            planned.unattended_default
        );
    } else if !demo {
        text = format!(
            "{}\nStatus: Todo\nRepo: {}\n\nObjective\n{}\n\nAcceptance criteria\n{}\n\nLegacy Todo: edit and save to register its repository and resolve planned defaults.\n\nProgress (not started)\n",
            draft.title,
            draft.repo,
            draft.objective,
            optional(&draft.acceptance)
        );
    }
    if let Some(planned) = task.record.as_ref().and_then(|r| r.planned.as_ref()) {
        text.push_str(&format!("Planned effort: Lead {:?}, implementation {:?}, review {:?} (None means provider default)\n",planned.lead.agent.effort,planned.implementation.agent.effort,planned.review.agent.effort));
    }
    for (index, step) in STEPS.iter().enumerate() {
        let marker = match task.step {
            _ if task.status == Status::Completed => "[done]",
            Some(current) if index < current => "[done]",
            Some(current) if index == current => "[current]",
            _ => "[pending]",
        };
        text.push_str(&format!("{marker} {step}\n"));
    }
    text.push_str(if demo {
        "\nExecution history (static fixtures; no processes)\n"
    } else {
        "\nExecution history\n"
    });
    if task.history.is_empty() {
        text.push_str("No executions. Saved Todo only.\n");
    }
    for entry in &task.history {
        text.push_str(&format!("{entry}\n"));
    }
    text.push_str("\nLogs / structured outputs / changes\n");
    if task.status == Status::NeedsReview {
        text.push_str("Review 1: fixture snapshot demo-review-1. Press r to inspect.\n");
    } else {
        text.push_str(if demo {
            "No captured logs or real artifacts. Displayed activity is static demo data.\n"
        } else {
            "No executions, logs, or changes. Todo preparation only.\n"
        });
    }
    text.push_str(&format!(
        "\nAvailable: {}\n{notice}\ns: confirm managed workspace provisioning. Agent execution, Pause, Resume, Cancel, and approval are deferred.\n",
        if task.status == Status::Todo {
            "e: edit Todo; d/Del: delete task; Esc: board"
        } else if task.status == Status::NeedsReview {
            "r: inspect fixture review; Esc: board"
        } else {
            "Esc: board"
        }
    ));
    text
}

fn optional(value: &str) -> &str {
    if value.is_empty() {
        "Not specified"
    } else {
        value
    }
}

fn review(task: &Task) -> String {
    format!(
        "{}\n\nOriginal requirements\n{}\nAcceptance: {}\n\nImplementation summary (fixture)\nAdded greeting() and a unit test.\n\nSnapshot: demo-review-1 (illustrative; no retained artifact)\nCombined diff / new file src/greeting.rs (fixture)\n+pub fn greeting() -> &'static str {{\n+    \"Hello\"\n+}}\n+#[test]\n+fn greets() {{ assert_eq!(greeting(), \"Hello\"); }}\n\nAutomated review findings (fixture)\nNo blocking findings.\nAccepted: keep the greeting API small.\nDisputed: none.\n\nVerification (agent-reported fixture; commands were NOT run)\ncargo test: reported pass\nSupporting log: fixture only; no log file\nFailed checks: none reported\nSkipped: integration test; no service in demo\nUnavailable: provider checks; no provider connected\nUnknown: platform coverage\nVerification gap: this screen provides no real execution evidence.\n\nTask Lead readiness rationale (fixture)\nThe illustrative change meets the fixture acceptance criterion.\n\nReview actions are unavailable in task 01.\nApproval, feedback, and cancellation require later workflow and snapshot tasks.\nEsc: board\n",
        task.draft.title,
        task.draft.objective,
        optional(&task.draft.acceptance)
    )
}
